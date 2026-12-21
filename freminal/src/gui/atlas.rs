// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Glyph atlas and rasterisation.
//!
//! Manages a single RGBA texture atlas that stores rasterised glyphs for the
//! terminal renderer. Monochrome glyphs are stored as white+alpha (tinted by
//! the foreground color in the shader). Color emoji are stored as full RGBA.
//! Uses shelf-based bin packing with LRU eviction.

use conv2::{ApproxFrom, ValueFrom};
use rustc_hash::FxHashMap;

use swash::scale::image::Content;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::Format;

use super::font_manager::{FaceId, FontManager};

/// Convert a `u32` to `usize` for pixel-buffer indexing.
///
/// Lossless on all 64-bit targets.  On hypothetical 32-bit hosts where an
/// atlas coordinate exceeds `usize::MAX`, this returns `0`, which will cause
/// the bounds-checked slice access in each call site to no-op silently — the
/// atlas simply declines to blit that pixel.  A panic is never appropriate
/// here: per the workspace policy, rendering must degrade gracefully.
#[inline]
fn usize_from_u32(v: u32) -> usize {
    usize::value_from(v).unwrap_or(0)
}

// ---------------------------------------------------------------------------
//  Public types
// ---------------------------------------------------------------------------

/// Uniquely identifies a rasterised glyph in the atlas.
///
/// The key includes the glyph ID, the face it belongs to, and the pixel size
/// so that different sizes of the same glyph are stored separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    /// Glyph ID in the font.
    pub glyph_id: u16,
    /// Which font face this glyph comes from.
    pub face_id: FaceId,
    /// Font size in pixels (rounded to nearest integer for cache key).
    pub size_px: u16,
}

/// A rasterised glyph's location and metadata within the atlas texture.
#[derive(Debug, Clone)]
pub struct AtlasEntry {
    /// UV coordinates in the atlas texture: `(u_min, v_min, u_max, v_max)`.
    pub uv_rect: [f32; 4],
    /// Horizontal bearing offset from the pen position (pixels).
    pub bearing_x: i16,
    /// Vertical bearing offset from the baseline (pixels, positive = up).
    pub bearing_y: i16,
    /// Width of the rasterised glyph image in pixels.
    pub width: u16,
    /// Height of the rasterised glyph image in pixels.
    pub height: u16,
    /// Whether this glyph is a color emoji (RGBA) vs monochrome (alpha-only).
    pub is_color: bool,
    /// Which shelf this entry lives in (for LRU tracking).
    shelf_idx: usize,
}

/// CPU-side rasterised glyph image before atlas insertion.
struct RasterizedGlyph {
    /// RGBA pixel data (always 4 bytes per pixel).
    data: Vec<u8>,
    /// Width in pixels.
    width: u32,
    /// Height in pixels.
    height: u32,
    /// Horizontal bearing from pen position.
    bearing_x: i32,
    /// Vertical bearing from baseline (positive = up).
    bearing_y: i32,
    /// Whether this is a color glyph (emoji).
    is_color: bool,
}

/// Premultiply straight (non-premultiplied) RGBA pixel data in place.
///
/// Each pixel's R, G, B channels are multiplied by its alpha (with rounding),
/// converting straight alpha to premultiplied alpha. swash returns straight
/// RGBA for color bitmap/outline emoji, but the foreground shader and the egui
/// GL blend state both expect premultiplied alpha; this reconciles them so
/// semi-transparent edges do not leave a white/colored fringe.
///
/// `data` must be a flat RGBA8 buffer (length a multiple of 4); any trailing
/// partial pixel is ignored.
fn premultiply_rgba_in_place(data: &mut [u8]) {
    for px in data.as_chunks_mut::<4>().0 {
        let a = u16::from(px[3]);
        // (channel * alpha + 127) / 255, rounded to nearest. Always <= 255.
        px[0] = u8::try_from((u16::from(px[0]) * a + 127) / 255).unwrap_or(px[0]);
        px[1] = u8::try_from((u16::from(px[1]) * a + 127) / 255).unwrap_or(px[1]);
        px[2] = u8::try_from((u16::from(px[2]) * a + 127) / 255).unwrap_or(px[2]);
    }
}

// ---------------------------------------------------------------------------
//  Shelf-based bin packing
// ---------------------------------------------------------------------------

/// A horizontal shelf (row) in the atlas for packing glyphs.
struct Shelf {
    /// Y coordinate of the top of this shelf in the atlas.
    y_origin: u32,
    /// Height of this shelf (tallest glyph placed so far).
    height: u32,
    /// Next available X position for placing a glyph.
    next_x: u32,
    /// LRU generation counter — updated on every access.
    last_used: u64,
    /// Number of glyphs stored in this shelf.
    glyph_count: u32,
}

/// Whether making room in the atlas may disturb glyphs a build has already
/// used; see [`GlyphAtlas::pin_layout`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LayoutPin {
    /// Any shelf may be evicted, and the atlas may grow or be cleared.
    Free,
    /// Shelves used at or after this generation stay where they are, and the
    /// atlas neither grows nor clears.
    HeldSince(u64),
}

/// Which shelves count as in use by the build currently running; see
/// [`GlyphAtlas::begin_build_pass`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuildPass {
    /// No build is running: no shelf is spared eviction on that account.
    Idle,
    /// Shelves used at or after this generation belong to the running build.
    Since(u64),
}

/// Tracks a rectangular region that was modified and needs GPU upload.
#[derive(Debug, Clone, Copy)]
pub struct DirtyRect {
    /// X offset in the atlas texture.
    pub x: u32,
    /// Y offset in the atlas texture.
    pub y: u32,
    /// Width of the dirty region.
    pub width: u32,
    /// Height of the dirty region.
    pub height: u32,
}

// ---------------------------------------------------------------------------
//  GlyphAtlas
// ---------------------------------------------------------------------------

/// The glyph atlas texture and its lookup table.
///
/// Manages CPU-side RGBA pixel data, shelf-based bin packing, LRU eviction,
/// and delta-upload tracking.  GPU texture operations are handled externally
/// by the renderer using the dirty rects reported by [`Self::take_dirty_rects`].
pub struct GlyphAtlas {
    /// Atlas texture width and height in pixels (always square).
    size: u32,
    /// Maximum atlas size in pixels before refusing to grow further.
    max_size: u32,
    /// CPU-side RGBA pixel buffer (`size * size * 4` bytes).
    pixels: Vec<u8>,
    /// Glyph key → atlas entry lookup (`FxHash` for speed — keys are small,
    /// non-adversarial glyph IDs).
    entries: FxHashMap<GlyphKey, AtlasEntry>,
    /// Procedural box-drawing / block-element glyphs, keyed by the
    /// source char alone. Cell dimensions are constant for the atlas's
    /// lifetime (a font-size or DPI change clears the whole atlas), so the
    /// char is a sufficient key. Stored separately from `entries` so it never
    /// collides with font `GlyphKey`s.
    procedural_entries: FxHashMap<char, AtlasEntry>,
    /// Shelf list, ordered by Y position.
    shelves: Vec<Shelf>,
    /// Global LRU generation counter, incremented on each lookup/insert.
    generation: u64,
    /// Bumped whenever a glyph already in the atlas may no longer be where
    /// its entry said it was: a clear, a shelf eviction, or growth (which
    /// rescales every UV). An instance built from an entry before such a
    /// change samples the wrong pixels afterwards.
    layout_epoch: u64,
    /// Whether making room may disturb glyphs a build has already used.
    layout_pin: LayoutPin,
    /// The build whose glyphs an unpinned eviction should avoid disturbing.
    build_pass: BuildPass,
    /// How many glyphs the hold refused to place; see [`Self::pin_refusals`].
    pin_refusals: u64,
    /// Swash scale context for rasterisation (one per atlas instance).
    scale_ctx: ScaleContext,
    /// Regions modified since the last call to [`Self::take_dirty_rects`].
    dirty_rects: Vec<DirtyRect>,
    /// Whether the entire atlas was reallocated (grow) and needs a full upload.
    full_reupload: bool,
}

impl Default for GlyphAtlas {
    fn default() -> Self {
        Self::new(1024, 4096)
    }
}

impl GlyphAtlas {
    /// Create a new empty atlas with the given initial and maximum sizes.
    ///
    /// Both sizes should be powers of 2.
    #[must_use]
    pub fn new(initial_size: u32, max_size: u32) -> Self {
        let pixel_count = usize_from_u32(initial_size)
            .saturating_mul(usize_from_u32(initial_size))
            .saturating_mul(4);
        Self {
            size: initial_size,
            max_size,
            pixels: vec![0u8; pixel_count],
            entries: FxHashMap::default(),
            procedural_entries: FxHashMap::default(),
            shelves: Vec::new(),
            generation: 0,
            layout_epoch: 0,
            layout_pin: LayoutPin::Free,
            build_pass: BuildPass::Idle,
            pin_refusals: 0,
            scale_ctx: ScaleContext::new(),
            dirty_rects: Vec::new(),
            full_reupload: true, // First frame needs a full upload.
        }
    }

    /// A counter that changes whenever glyphs already placed may have moved,
    /// been overwritten or been rescaled (clear, shelf eviction, growth).
    /// Instances built from entries read before a change are stale.
    #[must_use]
    pub const fn layout_epoch(&self) -> u64 {
        self.layout_epoch
    }

    /// Start holding every glyph looked up or placed from now on where it is,
    /// until [`Self::unpin_layout`]. While held, making room only evicts a
    /// shelf nothing has touched since this call, and never grows or clears
    /// the atlas; a glyph that cannot be placed that way is refused. The
    /// instances of a build made under the hold therefore sample the glyphs
    /// they were built from, however large the working set.
    pub const fn pin_layout(&mut self) {
        self.generation += 1;
        self.layout_pin = LayoutPin::HeldSince(self.generation);
    }

    /// Start a build: until [`Self::end_build_pass`], a shelf looked up or
    /// filled from now on is one the build has used. Making room for a glyph
    /// then grows the atlas before it evicts such a shelf, because evicting it
    /// moves glyphs the build already placed and forces the whole build to
    /// start again, which can evict them in turn. A shelf the build has not
    /// used is still evicted in least-recently-used order.
    pub const fn begin_build_pass(&mut self) {
        self.generation += 1;
        self.build_pass = BuildPass::Since(self.generation);
    }

    /// End the build started by [`Self::begin_build_pass`].
    pub const fn end_build_pass(&mut self) {
        self.build_pass = BuildPass::Idle;
    }

    /// How many glyphs were refused placement because the hold of
    /// [`Self::pin_layout`] forbids the growth or clear that would make room.
    /// A caller that sees it change during a build knows that build left
    /// glyphs out.
    #[must_use]
    pub const fn pin_refusals(&self) -> u64 {
        self.pin_refusals
    }

    /// End the hold started by [`Self::pin_layout`].
    pub const fn unpin_layout(&mut self) {
        self.layout_pin = LayoutPin::Free;
    }

    /// Return the current atlas texture size in pixels (square).
    #[must_use]
    pub const fn size(&self) -> u32 {
        self.size
    }

    /// Return the CPU-side RGBA pixel buffer.
    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Return the number of cached glyph entries.
    #[must_use]
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// The UV rectangle of every glyph the atlas holds, for tests that check
    /// where drawn instances point.
    #[cfg(test)]
    pub(crate) fn entry_uv_rects(&self) -> Vec<[f32; 4]> {
        self.entries
            .values()
            .chain(self.procedural_entries.values())
            .map(|entry| entry.uv_rect)
            .collect()
    }

    /// Look up a glyph in the cache.  Returns `None` on cache miss.
    ///
    /// Updates the LRU generation on cache hit.
    ///
    /// Note: this requires two `FxHashMap` lookups because reading
    /// `shelf_idx` from the entry borrows `self.entries`, and then
    /// `self.shelves.get_mut()` needs `&mut self` which invalidates that
    /// borrow.  The second lookup is required for the return reference.
    /// `FxHash` makes each lookup cheap enough that this is acceptable.
    pub fn get(&mut self, key: &GlyphKey) -> Option<&AtlasEntry> {
        // Lookup 1: read shelf_idx (borrow released before shelves mutation).
        let shelf_idx = self.entries.get(key)?.shelf_idx;

        // Only bump generation on actual hits.
        self.generation += 1;
        let current_gen = self.generation;
        if let Some(shelf) = self.shelves.get_mut(shelf_idx) {
            shelf.last_used = current_gen;
        }
        // Lookup 2: return the entry reference.
        self.entries.get(key)
    }

    /// Rasterise a glyph and insert it into the atlas.
    ///
    /// Returns the `AtlasEntry` for the newly inserted glyph, or `None` if
    /// rasterisation failed (missing glyph, unsupported format, etc.).
    ///
    /// If the atlas is full, LRU eviction is attempted.  If the atlas is at
    /// max size and eviction cannot free enough space, returns `None`.
    ///
    /// Callers must check the cache first via [`Self::get`] or
    /// [`Self::get_or_insert`] — this method assumes a cache miss.
    pub fn rasterize_and_insert(
        &mut self,
        key: GlyphKey,
        font_manager: &FontManager,
    ) -> Option<&AtlasEntry> {
        // Rasterise the glyph.
        let rasterized = self.rasterize_glyph(key, font_manager)?;

        // Find or create space in the atlas.
        self.insert_rasterized(key, &rasterized)
    }

    /// Get or insert a glyph: returns the cached entry on hit, rasterises on
    /// miss.
    ///
    /// This is the primary entry point for the renderer.  On cache hit this
    /// performs two `FxHashMap` lookups plus an LRU shelf bump (three lookups
    /// total — same as [`Self::get`]).  On miss it rasterises and inserts the
    /// glyph.
    pub fn get_or_insert(
        &mut self,
        key: GlyphKey,
        font_manager: &FontManager,
    ) -> Option<&AtlasEntry> {
        // Fast path: entry exists → update LRU and return.
        // We cannot use `if let Some(e) = self.get(&key)` because the
        // returned borrow would prevent the fallthrough to
        // `rasterize_and_insert`.  `contains_key` releases the borrow.
        if self.entries.contains_key(&key) {
            return self.get(&key);
        }
        // Cache miss — rasterise and insert.
        self.rasterize_and_insert(key, font_manager)
    }

    /// Take the list of dirty rects accumulated since the last call.
    ///
    /// The renderer calls this once per frame to determine which atlas regions
    /// need GPU upload via `gl.tex_sub_image_2d()`.
    pub fn take_dirty_rects(&mut self) -> Vec<DirtyRect> {
        std::mem::take(&mut self.dirty_rects)
    }

    /// Whether the entire atlas texture needs to be re-uploaded (after a grow).
    pub fn needs_full_reupload(&mut self) -> bool {
        std::mem::take(&mut self.full_reupload)
    }

    /// Invalidate the entire atlas (e.g. on font change).
    pub fn clear(&mut self) {
        self.layout_epoch += 1;
        self.entries.clear();
        self.procedural_entries.clear();
        self.shelves.clear();
        self.pixels.fill(0);
        self.dirty_rects.clear();
        self.full_reupload = true;
    }

    /// Get or insert a procedural box-drawing / block-element glyph.
    ///
    /// Unlike font glyphs, the bitmap is generated by
    /// [`crate::gui::box_drawing::generate_alpha`] at the exact cell pixel size
    /// (`w` × `h`) so it fills the cell edge-to-edge and tiles seamlessly.
    /// `bearing_y` positions the (full-cell) bitmap so the existing emit path
    /// places it at the cell top; the caller passes the baseline-to-cell-top
    /// distance.
    ///
    /// Returns `None` only if the glyph cannot be packed into the atlas.
    pub fn get_or_insert_procedural(
        &mut self,
        ch: char,
        w: u32,
        h: u32,
        bearing_y: i16,
    ) -> Option<&AtlasEntry> {
        if self.procedural_entries.contains_key(&ch) {
            // Cache hit — bump the LRU generation of the owning shelf, exactly
            // as [`Self::get`] does for font glyphs. Procedural box-drawing
            // glyphs are typically redrawn every frame a TUI border/table is on
            // screen, so their shelves must not look stale to the LRU evictor.
            let shelf_idx = self.procedural_entries.get(&ch).map(|e| e.shelf_idx);
            if let Some(shelf_idx) = shelf_idx {
                self.generation += 1;
                let current_gen = self.generation;
                if let Some(shelf) = self.shelves.get_mut(shelf_idx) {
                    shelf.last_used = current_gen;
                }
            }
            return self.procedural_entries.get(&ch);
        }

        let w_usize = usize_from_u32(w);
        let h_usize = usize_from_u32(h);
        let data = crate::gui::box_drawing::generate_alpha(ch, w_usize, h_usize);

        let rasterized = RasterizedGlyph {
            data,
            width: w,
            height: h,
            bearing_x: 0,
            bearing_y: i32::from(bearing_y),
            is_color: false,
        };

        // Reuse the shared shelf packer / UV computation / dirty-rect upload
        // machinery, then move the entry into the procedural map so it never
        // collides with a font `GlyphKey`.
        let entry = self.insert_rasterized_raw(&rasterized)?;
        self.procedural_entries.entry(ch).or_insert(entry);
        self.procedural_entries.get(&ch)
    }

    // -----------------------------------------------------------------------
    //  Rasterisation
    // -----------------------------------------------------------------------

    /// Rasterise a single glyph using swash.
    fn rasterize_glyph(
        &mut self,
        key: GlyphKey,
        font_manager: &FontManager,
    ) -> Option<RasterizedGlyph> {
        let font_ref = font_manager.swash_font_ref(key.face_id)?;

        let mut scaler = self
            .scale_ctx
            .builder(font_ref)
            .size(f32::from(key.size_px))
            .hint(true)
            .build();

        // Try color sources first, then fall back to outline.
        let sources = [
            Source::ColorOutline(0),
            Source::ColorBitmap(StrikeWith::BestFit),
            Source::Outline,
        ];

        let image = Render::new(&sources)
            .format(Format::Alpha)
            .render(&mut scaler, key.glyph_id)?;

        let is_color = image.content == Content::Color;
        let placement = image.placement;

        // Convert to RGBA.
        let rgba_data = match image.content {
            Content::Mask => {
                // Alpha-only → white + alpha for shader tinting.
                let mut rgba = Vec::with_capacity(image.data.len() * 4);
                for &alpha in &image.data {
                    rgba.extend_from_slice(&[255, 255, 255, alpha]);
                }
                rgba
            }
            Content::Color => {
                // swash returns *straight* (non-premultiplied) RGBA for color
                // bitmap/outline emoji. The foreground shader and the egui GL
                // blend state both expect premultiplied alpha, so premultiply
                // here. Without this, semi-transparent edge pixels composite at
                // full colour intensity and leave a white/colored fringe around
                // the emoji.
                let mut data = image.data;
                premultiply_rgba_in_place(&mut data);
                data
            }
            Content::SubpixelMask => {
                // Subpixel → treat as RGBA (per-channel coverage).
                // For terminal use we just use it as-is.
                image.data
            }
        };

        Some(RasterizedGlyph {
            data: rgba_data,
            width: placement.width,
            height: placement.height,
            bearing_x: placement.left,
            bearing_y: placement.top,
            is_color,
        })
    }

    // -----------------------------------------------------------------------
    //  Bin packing and insertion
    // -----------------------------------------------------------------------

    /// Insert a rasterised glyph into the atlas.
    fn insert_rasterized(&mut self, key: GlyphKey, glyph: &RasterizedGlyph) -> Option<&AtlasEntry> {
        let gw = glyph.width;
        let gh = glyph.height;

        // Zero-size glyphs (e.g. space) get a degenerate entry.
        if gw == 0 || gh == 0 {
            return Some(self.insert_zero_size_entry(key, glyph));
        }

        // 1-pixel padding between glyphs to avoid texture filtering bleed.
        let padded_w = gw + 1;
        let padded_h = gh + 1;

        let shelf_idx = self.shelf_for(padded_w, padded_h)?;

        // Place the glyph in the shelf.
        Some(self.place_in_shelf(shelf_idx, key, glyph))
    }

    /// A shelf that can take a glyph of the given padded size, making room
    /// for it when there is none.
    ///
    /// Returns `None` only when the glyph is larger than the biggest atlas
    /// allowed (`max_size` in either dimension); a glyph that fits that
    /// texture is always placed.
    ///
    /// Room is made in this order, stopping at the first step that works:
    ///
    /// 1. A shelf with room, or a new shelf below the last one.
    /// 2. Eviction of the least recently used shelf that is tall enough, unless
    ///    the running build has used it (see [`Self::begin_build_pass`]); then
    ///    step 3 comes first and this one resumes once growth is spent. A
    ///    shelf keeps its height when evicted, so evicting one shorter than the
    ///    glyph frees nothing for it. This is what a full atlas does for an
    ///    ordinary glyph: it recycles a shelf and never grows.
    /// 3. With no shelf tall enough (or the glyph wider than the atlas):
    ///    growth, one doubling at a time up to `max_size`, which keeps every
    ///    cached glyph.
    /// 4. At the maximum size with no shelf tall enough: [`Self::clear`] the
    ///    atlas and start over, because the vertical space is spent on shelves
    ///    that are all too short. Glyphs already handed out then sample
    ///    cleared pixels, which is what [`Self::layout_epoch`] reports so a
    ///    caller can build again.
    fn shelf_for(&mut self, padded_w: u32, padded_h: u32) -> Option<usize> {
        if let Some(idx) = self.fit_shelf(padded_w, padded_h) {
            return Some(idx);
        }
        if padded_w > self.max_size || padded_h > self.max_size {
            return None;
        }
        if padded_w <= self.size
            && let Some(idx) = self.lru_shelf_at_least(padded_h)
            && !self.used_by_build(idx)
        {
            self.evict_shelf(idx);
            return self.fit_shelf(padded_w, padded_h);
        }
        // Growth rescales and a clear erases glyphs the hold keeps in place.
        if matches!(self.layout_pin, LayoutPin::HeldSince(_)) {
            self.pin_refusals += 1;
            return None;
        }
        while self.try_grow() {
            if let Some(idx) = self.fit_shelf(padded_w, padded_h) {
                return Some(idx);
            }
        }
        if let Some(idx) = self.lru_shelf_at_least(padded_h) {
            self.evict_shelf(idx);
            return self.fit_shelf(padded_w, padded_h);
        }
        self.clear();
        self.fit_shelf(padded_w, padded_h)
    }

    /// An existing shelf with room for a glyph of the padded size, or a new
    /// shelf below the last one. `None` when the glyph is wider than the
    /// atlas: no shelf, new or old, can hold it.
    fn fit_shelf(&mut self, padded_w: u32, padded_h: u32) -> Option<usize> {
        if padded_w > self.size {
            return None;
        }
        self.find_shelf(padded_w, padded_h)
            .or_else(|| self.create_shelf(padded_h))
    }

    /// Insert a zero-size entry (for space characters, etc.).
    fn insert_zero_size_entry(&mut self, key: GlyphKey, glyph: &RasterizedGlyph) -> &AtlasEntry {
        let entry = AtlasEntry {
            uv_rect: [0.0, 0.0, 0.0, 0.0],
            bearing_x: i16::value_from(glyph.bearing_x).unwrap_or(0),
            bearing_y: i16::value_from(glyph.bearing_y).unwrap_or(0),
            width: 0,
            height: 0,
            is_color: glyph.is_color,
            shelf_idx: 0,
        };
        // Use entry API to insert and return a reference in one lookup.
        self.entries.entry(key).or_insert(entry)
    }

    /// Find an existing shelf that can fit a glyph of the given padded size.
    ///
    /// Prefers shelves whose height closely matches the glyph height to
    /// minimise wasted space.
    fn find_shelf(&self, padded_w: u32, padded_h: u32) -> Option<usize> {
        let mut best: Option<(usize, u32)> = None; // (index, waste)

        for (idx, shelf) in self.shelves.iter().enumerate() {
            // Check width: enough horizontal room?
            if shelf.next_x + padded_w > self.size {
                continue;
            }
            // Check height: glyph must fit in the shelf's allocated height.
            if padded_h > shelf.height {
                continue;
            }
            let waste = shelf.height - padded_h;
            if best.as_ref().is_none_or(|&(_, bw)| waste < bw) {
                best = Some((idx, waste));
            }
        }

        best.map(|(idx, _)| idx)
    }

    /// Create a new shelf below the existing ones.
    ///
    /// Returns `None` if there isn't enough vertical space.
    fn create_shelf(&mut self, padded_h: u32) -> Option<usize> {
        let y_after_last = self.shelves.last().map_or(0, |s| s.y_origin + s.height);

        if y_after_last + padded_h > self.size {
            return None; // Not enough vertical space.
        }

        let idx = self.shelves.len();
        self.shelves.push(Shelf {
            y_origin: y_after_last,
            height: padded_h,
            next_x: 0,
            last_used: self.generation,
            glyph_count: 0,
        });
        Some(idx)
    }

    /// Place a glyph into a specific shelf and blit its pixels.
    fn place_in_shelf(
        &mut self,
        shelf_idx: usize,
        key: GlyphKey,
        glyph: &RasterizedGlyph,
    ) -> &AtlasEntry {
        let entry = self.pack_glyph(shelf_idx, glyph);
        // Use entry API to insert and return a reference in one lookup.
        self.entries.entry(key).or_insert(entry)
    }

    /// Pack a rasterised glyph into `shelf_idx`: blit its pixels, record the
    /// dirty rect, compute the UV rect, and return the owned [`AtlasEntry`]
    /// (without inserting it into any lookup map — the caller decides which).
    fn pack_glyph(&mut self, shelf_idx: usize, glyph: &RasterizedGlyph) -> AtlasEntry {
        let gw = glyph.width;
        let gh = glyph.height;

        let current_shelf = &mut self.shelves[shelf_idx];
        let place_x = current_shelf.next_x;
        let place_y = current_shelf.y_origin;
        current_shelf.next_x += gw + 1; // +1 for padding
        current_shelf.last_used = self.generation;
        current_shelf.glyph_count += 1;

        // Blit glyph pixels into the atlas pixel buffer.
        self.blit_glyph(place_x, place_y, gw, gh, &glyph.data);

        // Record dirty rect for delta upload.
        self.dirty_rects.push(DirtyRect {
            x: place_x,
            y: place_y,
            width: gw,
            height: gh,
        });

        // Compute UV coordinates.
        let atlas_size_f = f32::approx_from(self.size).unwrap_or(1.0);
        let u_min = f32::approx_from(place_x).unwrap_or(0.0) / atlas_size_f;
        let v_min = f32::approx_from(place_y).unwrap_or(0.0) / atlas_size_f;
        let u_max = f32::approx_from(place_x + gw).unwrap_or(0.0) / atlas_size_f;
        let v_max = f32::approx_from(place_y + gh).unwrap_or(0.0) / atlas_size_f;

        AtlasEntry {
            uv_rect: [u_min, v_min, u_max, v_max],
            bearing_x: i16::value_from(glyph.bearing_x).unwrap_or(0),
            bearing_y: i16::value_from(glyph.bearing_y).unwrap_or(0),
            width: u16::value_from(gw).unwrap_or(0),
            height: u16::value_from(gh).unwrap_or(0),
            is_color: glyph.is_color,
            shelf_idx,
        }
    }

    /// Pack a rasterised glyph into the atlas and return the owned entry,
    /// running the same shelf-find / evict / grow logic as
    /// [`Self::insert_rasterized`] but without keying it into `entries`. Used
    /// for procedural glyphs, which live in their own map.
    fn insert_rasterized_raw(&mut self, glyph: &RasterizedGlyph) -> Option<AtlasEntry> {
        let gw = glyph.width;
        let gh = glyph.height;

        if gw == 0 || gh == 0 {
            return Some(AtlasEntry {
                uv_rect: [0.0, 0.0, 0.0, 0.0],
                bearing_x: i16::value_from(glyph.bearing_x).unwrap_or(0),
                bearing_y: i16::value_from(glyph.bearing_y).unwrap_or(0),
                width: 0,
                height: 0,
                is_color: glyph.is_color,
                shelf_idx: 0,
            });
        }

        let padded_w = gw + 1;
        let padded_h = gh + 1;

        let shelf_idx = self.shelf_for(padded_w, padded_h)?;

        Some(self.pack_glyph(shelf_idx, glyph))
    }

    /// Blit glyph RGBA data into the atlas pixel buffer.
    fn blit_glyph(&mut self, dst_x: u32, dst_y: u32, width: u32, height: u32, data: &[u8]) {
        let atlas_stride = usize_from_u32(self.size).saturating_mul(4);

        for row in 0..height {
            let src_offset = usize_from_u32(row).saturating_mul(usize_from_u32(width)) * 4;
            let dst_offset = usize_from_u32(dst_y.saturating_add(row)) * atlas_stride
                + usize_from_u32(dst_x) * 4;
            let row_bytes = usize_from_u32(width).saturating_mul(4);

            if src_offset + row_bytes <= data.len() && dst_offset + row_bytes <= self.pixels.len() {
                self.pixels[dst_offset..dst_offset + row_bytes]
                    .copy_from_slice(&data[src_offset..src_offset + row_bytes]);
            }
        }
    }

    // -----------------------------------------------------------------------
    //  LRU eviction
    // -----------------------------------------------------------------------

    /// The least recently used shelf whose height is at least `padded_h`, or
    /// `None` when every shelf is shorter.
    fn lru_shelf_at_least(&self, padded_h: u32) -> Option<usize> {
        let held_since = match self.layout_pin {
            LayoutPin::Free => u64::MAX,
            LayoutPin::HeldSince(generation) => generation,
        };
        self.shelves
            .iter()
            .enumerate()
            .filter(|(_, shelf)| shelf.height >= padded_h && shelf.last_used < held_since)
            .min_by_key(|(_, shelf)| shelf.last_used)
            .map(|(idx, _)| idx)
    }

    /// Whether the running build has used the shelf.
    fn used_by_build(&self, shelf_idx: usize) -> bool {
        match (self.build_pass, self.shelves.get(shelf_idx)) {
            (BuildPass::Since(first), Some(owner)) => owner.last_used >= first,
            _ => false,
        }
    }

    /// Evict all glyphs from a shelf, freeing its horizontal space.
    fn evict_shelf(&mut self, shelf_idx: usize) {
        self.layout_epoch += 1;
        // Remove all entries that belong to this shelf. Both the font-glyph map
        // and the procedural-glyph map pack into the shared shelf
        // pool, so both must be purged or a stale procedural entry would later
        // sample whatever glyph overwrote that region.
        self.entries.retain(|_, entry| entry.shelf_idx != shelf_idx);
        self.procedural_entries
            .retain(|_, entry| entry.shelf_idx != shelf_idx);

        // Reset the shelf's horizontal cursor so it can be reused.
        if let Some(shelf) = self.shelves.get_mut(shelf_idx) {
            shelf.next_x = 0;
            shelf.glyph_count = 0;
            shelf.last_used = self.generation;

            // Zero out the shelf's pixel region.
            let atlas_stride = usize_from_u32(self.size).saturating_mul(4);
            for row in 0..shelf.height {
                let y = usize_from_u32(shelf.y_origin.saturating_add(row));
                let offset = y * atlas_stride;
                let end = offset + atlas_stride;
                if end <= self.pixels.len() {
                    self.pixels[offset..end].fill(0);
                }
            }

            // Mark the entire shelf region as dirty.
            self.dirty_rects.push(DirtyRect {
                x: 0,
                y: shelf.y_origin,
                width: self.size,
                height: shelf.height,
            });
        }
    }

    // -----------------------------------------------------------------------
    //  Atlas growth
    // -----------------------------------------------------------------------

    /// Try to double the atlas size.  Returns `true` if growth succeeded.
    fn try_grow(&mut self) -> bool {
        let new_size = self.size * 2;
        if new_size > self.max_size {
            return false;
        }

        let new_pixel_count = usize_from_u32(new_size)
            .saturating_mul(usize_from_u32(new_size))
            .saturating_mul(4);
        let mut new_pixels = vec![0u8; new_pixel_count];

        // Copy existing pixel data row by row.
        let old_stride = usize_from_u32(self.size).saturating_mul(4);
        let new_stride = usize_from_u32(new_size).saturating_mul(4);
        for row in 0..self.size {
            let old_offset = usize_from_u32(row) * old_stride;
            let new_offset = usize_from_u32(row) * new_stride;
            new_pixels[new_offset..new_offset + old_stride]
                .copy_from_slice(&self.pixels[old_offset..old_offset + old_stride]);
        }

        self.pixels = new_pixels;

        // Recompute UV rects for all existing entries.
        let new_size_f = f32::approx_from(new_size).unwrap_or(1.0);
        let old_size_f = f32::approx_from(self.size).unwrap_or(1.0);
        let scale = old_size_f / new_size_f;

        for entry in self.entries.values_mut() {
            entry.uv_rect[0] *= scale;
            entry.uv_rect[1] *= scale;
            entry.uv_rect[2] *= scale;
            entry.uv_rect[3] *= scale;
        }
        // Procedural box-drawing / block-element entries live in a
        // separate map but reference the same texture, so their UVs must be
        // rescaled identically or cached box/block glyphs would sample the
        // wrong region after a grow.
        for entry in self.procedural_entries.values_mut() {
            entry.uv_rect[0] *= scale;
            entry.uv_rect[1] *= scale;
            entry.uv_rect[2] *= scale;
            entry.uv_rect[3] *= scale;
        }

        self.size = new_size;
        self.layout_epoch += 1;
        self.full_reupload = true;
        true
    }
}

// ---------------------------------------------------------------------------
//  Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::config::Config;

    /// Helper to get a `FontManager` for tests.
    fn test_font_manager() -> FontManager {
        FontManager::new_for_tests(&Config::default(), 1.0).unwrap()
    }

    /// Helper to create a standard glyph key.
    const fn test_key(glyph_id: u16) -> GlyphKey {
        GlyphKey {
            glyph_id,
            face_id: FaceId::PrimaryRegular,
            size_px: 16,
        }
    }

    #[test]
    fn premultiply_opaque_pixel_unchanged() {
        // Alpha 255 → channels unchanged.
        let mut px = [200, 100, 50, 255];
        premultiply_rgba_in_place(&mut px);
        assert_eq!(px, [200, 100, 50, 255]);
    }

    #[test]
    fn premultiply_transparent_pixel_zeroed() {
        // Alpha 0 → all colour channels zeroed (this is what kills the white
        // fringe: fully transparent pixels contribute no colour).
        let mut px = [255, 255, 255, 0];
        premultiply_rgba_in_place(&mut px);
        assert_eq!(px, [0, 0, 0, 0]);
    }

    #[test]
    fn premultiply_half_alpha_halves_channels() {
        // Alpha 128 (~0.502) → channels roughly halved with rounding.
        let mut px = [255, 200, 100, 128];
        premultiply_rgba_in_place(&mut px);
        // 255*128+127 = 32767; /255 = 128. 200*128+127=25727;/255=100. 100*128+127=12927;/255=50.
        assert_eq!(px, [128, 100, 50, 128]);
    }

    #[test]
    fn premultiply_handles_multiple_pixels() {
        let mut data = [255, 255, 255, 0, 100, 100, 100, 255];
        premultiply_rgba_in_place(&mut data);
        assert_eq!(data, [0, 0, 0, 0, 100, 100, 100, 255]);
    }

    #[test]
    fn atlas_default_size() {
        let atlas = GlyphAtlas::default();
        assert_eq!(atlas.size(), 1024);
        assert_eq!(atlas.pixels().len(), 1024 * 1024 * 4);
    }

    #[test]
    fn atlas_custom_size() {
        let atlas = GlyphAtlas::new(512, 2048);
        assert_eq!(atlas.size(), 512);
        assert_eq!(atlas.pixels().len(), 512 * 512 * 4);
    }

    #[test]
    fn atlas_entry_fields() {
        let entry = AtlasEntry {
            uv_rect: [0.0, 0.0, 0.1, 0.1],
            bearing_x: 0,
            bearing_y: 10,
            width: 8,
            height: 16,
            is_color: false,
            shelf_idx: 0,
        };
        assert!(!entry.is_color);
        assert_eq!(entry.width, 8);
    }

    #[test]
    fn rasterize_ascii_glyph() {
        let fm = test_font_manager();
        let mut atlas = GlyphAtlas::new(256, 1024);

        // Resolve glyph ID for 'A'.
        let mut fm_mut = fm;
        let style = super::super::font_manager::GlyphStyle::new(false, false);
        let (face_id, glyph_id) = fm_mut.resolve_glyph('A', style);

        let key = GlyphKey {
            glyph_id,
            face_id,
            size_px: 16,
        };

        let entry = atlas.rasterize_and_insert(key, &fm_mut);
        assert!(entry.is_some(), "should rasterise 'A' successfully");

        let entry = entry.unwrap();
        assert!(!entry.is_color, "'A' should be monochrome");
        assert!(entry.width > 0, "glyph width should be non-zero");
        assert!(entry.height > 0, "glyph height should be non-zero");
    }

    #[test]
    fn rasterize_produces_non_zero_alpha() {
        let fm = test_font_manager();
        let mut atlas = GlyphAtlas::new(256, 1024);

        let mut fm_mut = fm;
        let style = super::super::font_manager::GlyphStyle::new(false, false);
        let (face_id, glyph_id) = fm_mut.resolve_glyph('A', style);

        let key = GlyphKey {
            glyph_id,
            face_id,
            size_px: 16,
        };

        atlas.rasterize_and_insert(key, &fm_mut);

        // Check that the atlas pixels contain non-zero alpha in the glyph region.
        let has_nonzero_alpha = atlas.pixels().as_chunks::<4>().0.iter().any(|px| px[3] > 0);
        assert!(
            has_nonzero_alpha,
            "atlas should contain non-zero alpha pixels"
        );
    }

    #[test]
    fn cache_hit_returns_same_entry() {
        let fm = test_font_manager();
        let mut atlas = GlyphAtlas::new(256, 1024);

        let mut fm_mut = fm;
        let style = super::super::font_manager::GlyphStyle::new(false, false);
        let (face_id, glyph_id) = fm_mut.resolve_glyph('B', style);

        let key = GlyphKey {
            glyph_id,
            face_id,
            size_px: 16,
        };

        // First insertion.
        let entry1 = atlas.rasterize_and_insert(key, &fm_mut).unwrap().clone();

        // Second lookup should be a cache hit with the same UV rect.
        let entry2 = atlas.get(&key).unwrap();

        assert!(
            entry1
                .uv_rect
                .iter()
                .zip(entry2.uv_rect.iter())
                .all(|(a, b)| (a - b).abs() < f32::EPSILON),
            "UV rects should match between insert and cache hit"
        );
        assert_eq!(entry1.width, entry2.width);
        assert_eq!(entry1.height, entry2.height);
    }

    #[test]
    fn glyphs_do_not_overlap() {
        let fm = test_font_manager();
        let mut atlas = GlyphAtlas::new(256, 1024);

        let mut fm_mut = fm;
        let style = super::super::font_manager::GlyphStyle::new(false, false);

        // Insert several different glyphs.
        let mut entries = Vec::new();
        for ch in ['A', 'B', 'C', 'D', 'E'] {
            let (face_id, glyph_id) = fm_mut.resolve_glyph(ch, style);
            let key = GlyphKey {
                glyph_id,
                face_id,
                size_px: 16,
            };
            let entry = atlas.rasterize_and_insert(key, &fm_mut).unwrap().clone();
            entries.push(entry);
        }

        // Verify no overlapping UV rects.
        for (idx, entry_a) in entries.iter().enumerate() {
            if entry_a.width == 0 || entry_a.height == 0 {
                continue;
            }
            for entry_b in entries.iter().skip(idx + 1) {
                if entry_b.width == 0 || entry_b.height == 0 {
                    continue;
                }
                // Check AABB overlap.
                let overlap_x = entry_a.uv_rect[0] < entry_b.uv_rect[2]
                    && entry_a.uv_rect[2] > entry_b.uv_rect[0];
                let overlap_y = entry_a.uv_rect[1] < entry_b.uv_rect[3]
                    && entry_a.uv_rect[3] > entry_b.uv_rect[1];
                assert!(
                    !(overlap_x && overlap_y),
                    "glyphs should not overlap in the atlas"
                );
            }
        }
    }

    #[test]
    fn atlas_growth_preserves_entries() {
        // Use a tiny atlas that will need to grow.
        let fm = test_font_manager();
        let mut atlas = GlyphAtlas::new(32, 256);

        let mut fm_mut = fm;
        let style = super::super::font_manager::GlyphStyle::new(false, false);

        // Insert glyphs until the atlas grows.
        let mut inserted = Vec::new();

        for ch in 'A'..='Z' {
            let (face_id, glyph_id) = fm_mut.resolve_glyph(ch, style);
            let key = GlyphKey {
                glyph_id,
                face_id,
                size_px: 16,
            };
            if atlas.rasterize_and_insert(key, &fm_mut).is_some() {
                inserted.push(key);
            }
        }

        // Keep only the keys that survived the shelf recycling above.
        inserted.retain(|key| atlas.get(key).is_some());
        assert_ne!(inserted, Vec::new(), "some glyphs survived the recycling");

        // A glyph taller than the whole atlas forces growth.
        let before = atlas.size();
        let tall = test_key(5000);
        assert!(
            atlas
                .insert_rasterized(tall, &mask_glyph(8, before))
                .is_some()
        );
        assert!(atlas.size() > before, "the atlas grew");

        for key in &inserted {
            let entry = atlas
                .get(key)
                .expect("entry should still exist after growth");
            // UV values should be within [0, 1].
            assert!(entry.uv_rect.iter().all(|&c| (0.0..=1.0).contains(&c)));
        }
    }

    #[test]
    fn eviction_frees_space() {
        // Use a very small atlas to force eviction.
        let fm = test_font_manager();
        let mut atlas = GlyphAtlas::new(32, 32); // Cannot grow.

        let mut fm_mut = fm;
        let style = super::super::font_manager::GlyphStyle::new(false, false);

        // Fill the atlas.
        let mut last_success = None;
        for ch in 'A'..='Z' {
            let (face_id, glyph_id) = fm_mut.resolve_glyph(ch, style);
            let key = GlyphKey {
                glyph_id,
                face_id,
                size_px: 16,
            };
            if atlas.rasterize_and_insert(key, &fm_mut).is_some() {
                last_success = Some(ch);
            }
        }

        // At least some glyphs should have been inserted (the atlas is tiny,
        // so we can't fit all 26, but eviction should allow progress).
        assert!(last_success.is_some(), "should insert at least one glyph");
    }

    #[test]
    fn dirty_rects_track_insertions() {
        let fm = test_font_manager();
        let mut atlas = GlyphAtlas::new(256, 1024);

        // Consume the initial full-reupload flag.
        let _ = atlas.needs_full_reupload();

        let mut fm_mut = fm;
        let style = super::super::font_manager::GlyphStyle::new(false, false);
        let (face_id, glyph_id) = fm_mut.resolve_glyph('X', style);
        let key = GlyphKey {
            glyph_id,
            face_id,
            size_px: 16,
        };

        atlas.rasterize_and_insert(key, &fm_mut);

        let rects = atlas.take_dirty_rects();
        assert!(!rects.is_empty(), "should have dirty rects after insertion");

        // Subsequent call should be empty (consumed).
        let rects2 = atlas.take_dirty_rects();
        assert!(rects2.is_empty(), "dirty rects should be consumed");
    }

    #[test]
    fn clear_resets_atlas() {
        let fm = test_font_manager();
        let mut atlas = GlyphAtlas::new(256, 1024);

        let mut fm_mut = fm;
        let style = super::super::font_manager::GlyphStyle::new(false, false);
        let (face_id, glyph_id) = fm_mut.resolve_glyph('A', style);
        let key = GlyphKey {
            glyph_id,
            face_id,
            size_px: 16,
        };

        atlas.rasterize_and_insert(key, &fm_mut);
        assert_eq!(atlas.entry_count(), 1);

        atlas.clear();
        assert_eq!(atlas.entry_count(), 0);
        assert!(atlas.get(&key).is_none());
    }

    #[test]
    fn get_or_insert_works() {
        let fm = test_font_manager();
        let mut atlas = GlyphAtlas::new(256, 1024);

        let mut fm_mut = fm;
        let style = super::super::font_manager::GlyphStyle::new(false, false);
        let (face_id, glyph_id) = fm_mut.resolve_glyph('Z', style);
        let key = GlyphKey {
            glyph_id,
            face_id,
            size_px: 16,
        };

        // First call — miss, rasterises.
        let entry1 = atlas.get_or_insert(key, &fm_mut).unwrap().clone();

        // Second call — hit, cached.
        let entry2 = atlas.get_or_insert(key, &fm_mut).unwrap();

        assert!(
            entry1
                .uv_rect
                .iter()
                .zip(entry2.uv_rect.iter())
                .all(|(a, b)| (a - b).abs() < f32::EPSILON),
            "UV rects should match between first and second get_or_insert"
        );
    }

    #[test]
    fn zero_glyph_key_is_usable() {
        // glyph_id 0 is the .notdef glyph — should still work.
        let fm = test_font_manager();
        let mut atlas = GlyphAtlas::new(256, 1024);

        let key = test_key(0);
        // May or may not rasterise (depends on font), but shouldn't panic.
        let _ = atlas.rasterize_and_insert(key, &fm);
    }

    #[test]
    fn shelf_based_packing_fills_horizontally() {
        let fm = test_font_manager();
        let mut atlas = GlyphAtlas::new(256, 1024);

        let mut fm_mut = fm;
        let style = super::super::font_manager::GlyphStyle::new(false, false);

        // Insert two glyphs; they should land in the same shelf.
        let (face1, gid1) = fm_mut.resolve_glyph('A', style);
        let (face2, gid2) = fm_mut.resolve_glyph('B', style);

        let key1 = GlyphKey {
            glyph_id: gid1,
            face_id: face1,
            size_px: 16,
        };
        let key2 = GlyphKey {
            glyph_id: gid2,
            face_id: face2,
            size_px: 16,
        };

        atlas.rasterize_and_insert(key1, &fm_mut);
        atlas.rasterize_and_insert(key2, &fm_mut);

        // Both should be in the same shelf (same shelf_idx).
        let e1 = atlas.entries.get(&key1).unwrap();
        let e2 = atlas.entries.get(&key2).unwrap();
        assert_eq!(
            e1.shelf_idx, e2.shelf_idx,
            "same-height glyphs should share a shelf"
        );

        // Second glyph should be to the right of the first.
        assert!(
            e2.uv_rect[0] > e1.uv_rect[0],
            "second glyph should be to the right"
        );
    }

    #[test]
    fn growth_doubles_size() {
        let mut atlas = GlyphAtlas::new(64, 256);
        assert_eq!(atlas.size(), 64);

        let grew = atlas.try_grow();
        assert!(grew, "should be able to grow");
        assert_eq!(atlas.size(), 128);

        let grew = atlas.try_grow();
        assert!(grew);
        assert_eq!(atlas.size(), 256);

        // At max size, should not grow further.
        let grew = atlas.try_grow();
        assert!(!grew, "should not grow beyond max");
        assert_eq!(atlas.size(), 256);
    }

    #[test]
    fn full_reupload_flag_after_growth() {
        let mut atlas = GlyphAtlas::new(64, 256);

        // Initial state: full reupload needed.
        assert!(atlas.needs_full_reupload());

        // After consuming, should be false.
        assert!(!atlas.needs_full_reupload());

        // After growth, should be true again.
        atlas.try_grow();
        assert!(atlas.needs_full_reupload());
    }

    #[test]
    fn procedural_uv_rescaled_on_growth() {
        // A cached procedural (box-drawing) glyph must have its UV rescaled when
        // the atlas grows, exactly like font-glyph entries — otherwise it would
        // sample the wrong texture region after the grow.
        let mut atlas = GlyphAtlas::new(64, 256);

        let before = atlas
            .get_or_insert_procedural('\u{2588}', 10, 19, 15)
            .expect("full block should pack")
            .clone();

        let grew = atlas.try_grow();
        assert!(grew, "64 -> 128 should grow");

        let after = atlas
            .get_or_insert_procedural('\u{2588}', 10, 19, 15)
            .expect("cached procedural entry should still resolve")
            .clone();

        // UVs halved (64/128) and still address the same absolute pixel region.
        assert!((after.uv_rect[0] - before.uv_rect[0] / 2.0).abs() < f32::EPSILON);
        assert!((after.uv_rect[1] - before.uv_rect[1] / 2.0).abs() < f32::EPSILON);
        assert!((after.uv_rect[2] - before.uv_rect[2] / 2.0).abs() < f32::EPSILON);
        assert!((after.uv_rect[3] - before.uv_rect[3] / 2.0).abs() < f32::EPSILON);
        // All within the unit square.
        assert!(after.uv_rect.iter().all(|&c| (0.0..=1.0).contains(&c)));
    }

    #[test]
    fn procedural_entry_purged_when_its_shelf_is_evicted() {
        // A procedural glyph packed into a shelf must be dropped from
        // `procedural_entries` when that shelf is evicted, so a later cache
        // lookup doesn't return a stale entry pointing at an overwritten region.
        let mut atlas = GlyphAtlas::new(32, 32); // cannot grow

        let entry = atlas
            .get_or_insert_procedural('\u{2588}', 8, 8, 6)
            .expect("full block should pack")
            .clone();

        atlas.evict_shelf(entry.shelf_idx);

        assert!(
            !atlas.procedural_entries.contains_key(&'\u{2588}'),
            "evicted shelf must purge its procedural entries"
        );
    }

    /// A synthetic mask glyph of the given size, for tests that exercise
    /// packing without a font.
    fn mask_glyph(width: u32, height: u32) -> RasterizedGlyph {
        let pixels = usize_from_u32(width) * usize_from_u32(height) * 4;
        RasterizedGlyph {
            data: vec![255; pixels],
            width,
            height,
            bearing_x: 0,
            bearing_y: i32::try_from(height).unwrap_or(0),
            is_color: false,
        }
    }

    /// Fill a 64-pixel atlas with seven 9-pixel shelves (63 of its 64 rows),
    /// one 40-pixel-wide glyph each, so no shelf has room for another glyph of
    /// that width and no vertical space is left for a tall one.
    fn atlas_full_of_short_shelves(initial: u32, max: u32) -> GlyphAtlas {
        let mut atlas = GlyphAtlas::new(initial, max);
        for glyph_id in 0..7 {
            atlas
                .insert_rasterized(test_key(glyph_id), &mask_glyph(40, 8))
                .expect("a short glyph packs while there is room");
        }
        assert_eq!(atlas.shelves.len(), 7);
        atlas
    }

    #[test]
    fn glyph_taller_than_every_shelf_is_placed_at_maximum_size() {
        let mut atlas = atlas_full_of_short_shelves(64, 64);

        let tall = test_key(100);
        let entry = atlas
            .insert_rasterized(tall, &mask_glyph(10, 20))
            .expect("a glyph that fits the maximum atlas is always placed")
            .clone();

        assert_eq!(entry.height, 20);
        assert!(atlas.get(&tall).is_some(), "the placement is cached");
    }

    #[test]
    fn procedural_glyph_taller_than_every_shelf_is_placed_at_maximum_size() {
        let mut atlas = atlas_full_of_short_shelves(64, 64);

        let entry = atlas
            .get_or_insert_procedural('\u{2588}', 10, 20, 15)
            .expect("a glyph that fits the maximum atlas is always placed");

        assert_eq!(entry.height, 20);
    }

    #[test]
    fn glyph_taller_than_every_shelf_grows_the_atlas_when_no_shelf_is_tall_enough() {
        let mut atlas = atlas_full_of_short_shelves(64, 256);

        let tall = test_key(100);
        assert!(atlas.insert_rasterized(tall, &mask_glyph(10, 20)).is_some());

        assert!(atlas.size() > 64, "growth made the room");
        for glyph_id in 0..7 {
            assert!(
                atlas.get(&test_key(glyph_id)).is_some(),
                "growth keeps every cached glyph"
            );
        }
    }

    #[test]
    fn full_atlas_of_ordinary_shelves_evicts_and_does_not_grow() {
        let mut atlas = atlas_full_of_short_shelves(64, 256);

        assert!(
            atlas
                .insert_rasterized(test_key(100), &mask_glyph(40, 8))
                .is_some()
        );

        assert_eq!(atlas.size(), 64, "an ordinary glyph recycles a shelf");
        assert_eq!(atlas.shelves.len(), 7);
        assert_eq!(
            (0..7)
                .filter(|&id| atlas.entries.contains_key(&test_key(id)))
                .count(),
            6,
            "exactly one shelf was evicted"
        );
    }

    #[test]
    fn glyph_larger_than_the_maximum_atlas_is_refused() {
        let mut atlas = GlyphAtlas::new(32, 64);

        assert!(
            atlas
                .insert_rasterized(test_key(1), &mask_glyph(10, 64))
                .is_none(),
            "64 rows plus the padding row exceed a 64-pixel atlas"
        );
        assert!(
            atlas
                .insert_rasterized(test_key(2), &mask_glyph(64, 10))
                .is_none()
        );
        assert_eq!(atlas.size(), 32, "a hopeless glyph does not grow the atlas");
    }

    #[test]
    fn glyph_wider_than_the_atlas_grows_it() {
        let mut atlas = GlyphAtlas::new(32, 256);

        assert!(
            atlas
                .insert_rasterized(test_key(1), &mask_glyph(100, 10))
                .is_some()
        );
        assert!(atlas.size() >= 128);
    }

    #[test]
    fn eviction_still_serves_a_glyph_that_fits_the_oldest_shelf() {
        let mut atlas = atlas_full_of_short_shelves(64, 64);

        // Touch every shelf but the first, so shelf 0 is the least recently
        // used and evicting it is enough for a glyph of its height.
        for glyph_id in 1..7 {
            assert!(atlas.get(&test_key(glyph_id)).is_some());
        }
        assert!(
            atlas
                .insert_rasterized(test_key(100), &mask_glyph(40, 8))
                .is_some()
        );

        assert!(atlas.get(&test_key(0)).is_none(), "the oldest shelf went");
        for glyph_id in 1..7 {
            assert!(
                atlas.get(&test_key(glyph_id)).is_some(),
                "no other shelf is evicted for a glyph that fits one"
            );
        }
    }

    #[test]
    fn a_seven_times_glyph_fits_the_default_atlas() {
        let mut fm = test_font_manager();
        let mut atlas = GlyphAtlas::default();
        let style = super::super::font_manager::GlyphStyle::new(false, false);
        let (face_id, glyph_id) = fm.resolve_glyph('W', style);

        // Seven times a 32-pixel base size.
        let key = GlyphKey {
            glyph_id,
            face_id,
            size_px: 224,
        };
        let entry = atlas
            .rasterize_and_insert(key, &fm)
            .expect("a 7x glyph fits the default atlas")
            .clone();

        assert!(entry.height > 100, "the glyph really is large");
    }

    #[test]
    fn procedural_cache_hit_bumps_lru() {
        // Repeatedly drawing a procedural glyph must keep its shelf fresh, so it
        // is not the eviction target under atlas pressure.
        let mut atlas = GlyphAtlas::new(64, 64); // cannot grow

        let shelf_idx = atlas
            .get_or_insert_procedural('\u{2588}', 8, 8, 6)
            .expect("full block should pack")
            .shelf_idx;

        let gen_before = atlas.shelves[shelf_idx].last_used;
        // A cache hit should advance the shelf's last_used generation.
        let _ = atlas.get_or_insert_procedural('\u{2588}', 8, 8, 6);
        let gen_after = atlas.shelves[shelf_idx].last_used;

        assert!(
            gen_after > gen_before,
            "procedural cache hit must bump the shelf LRU generation"
        );
    }
}
