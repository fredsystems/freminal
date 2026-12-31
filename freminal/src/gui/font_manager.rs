// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Font loading, face management, and fallback chain.
//!
//! [`FontManager`] is the single authoritative source of font metrics and cell size
//! for the terminal renderer. It loads fonts via `swash`, caches per-face
//! `harfrust` shaping data for the shaping pipeline, and resolves glyphs
//! through a tiered fallback chain: primary face -> bundled fallback -> emoji
//! -> system -> tofu.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use conv2::{ConvUtil, ValueFrom};
use foldhash::fast::RandomState as GlyphHashState;
use fontdb::Database;
use freminal_common::buffer_states::fonts::{FontDecorationFlags, FontDecorations, FontWeight};
use freminal_common::config::Config;
use rustc_hash::FxHashMap;

use super::font_fallback_index::{FaceLocator, FallbackIndexHandle};
#[cfg(test)]
use super::fonts::FontSource;
use super::ligature_shaping::LigatureShaping;

// ---------------------------------------------------------------------------
//  Bundled font data (compiled into the binary via include_bytes!)
// ---------------------------------------------------------------------------

/// The family name of the bundled default font.
///
/// Single source of truth for the bundled-font family string: the settings
/// font picker, default-label construction, and the "is this installed font the
/// same as our bundled one?" check all reference this constant rather than
/// duplicating the literal.
pub const BUNDLED_FONT_FAMILY: &str = "CaskaydiaCove Nerd Font";

static CASKAYDIA_REGULAR: &[u8] = include_bytes!("../../../res/CaskaydiaCoveNerdFont-Regular.ttf");
static CASKAYDIA_BOLD: &[u8] = include_bytes!("../../../res/CaskaydiaCoveNerdFont-Bold.ttf");
static CASKAYDIA_ITALIC: &[u8] = include_bytes!("../../../res/CaskaydiaCoveNerdFont-Italic.ttf");
static CASKAYDIA_BOLD_ITALIC: &[u8] =
    include_bytes!("../../../res/CaskaydiaCoveNerdFont-BoldItalic.ttf");

/// Bundled color emoji font (Noto Color Emoji, OFL-1.1). Guarantees emoji
/// rendering even on a system with no emoji font installed.
static NOTO_COLOR_EMOJI: &[u8] = include_bytes!("../../../res/NotoColorEmoji.ttf");

/// The Unicode blocks that make up the emoji repertoire, as inclusive
/// `(start, end)` codepoint ranges.
///
/// Test-only: used by [`LoadedFace::emoji_coverage`] to assert the bundled
/// Noto Color Emoji face carries broad emoji coverage. Production code no
/// longer ranks candidate faces by coverage — the bundled face
/// is always used — so this table only backs regression tests. Ranges are
/// the emoji-bearing blocks per the Unicode Standard (the pictographic/emoji
/// blocks; not every codepoint in these blocks is an emoji, but the count is
/// a faithful relative measure of how much of the repertoire a font
/// carries).
#[cfg(test)]
const EMOJI_BLOCKS: &[(u32, u32)] = &[
    (0x2600, 0x26FF),   // Miscellaneous Symbols
    (0x2700, 0x27BF),   // Dingbats
    (0x1F300, 0x1F5FF), // Miscellaneous Symbols and Pictographs
    (0x1F600, 0x1F64F), // Emoticons
    (0x1F680, 0x1F6FF), // Transport and Map Symbols
    (0x1F900, 0x1F9FF), // Supplemental Symbols and Pictographs
    (0x1FA70, 0x1FAFF), // Symbols and Pictographs Extended-A
];

/// Raw bytes of the bundled default font (`CaskaydiaCove` Nerd Font, Regular).
///
/// Exposed for callers that need to inspect the bundled face directly rather
/// than going through the egui font registry — notably the chrome-icon
/// regression test, which verifies every [`crate::gui::icons::ChromeIcon`]
/// codepoint resolves to a glyph in this exact face, and the desktop
/// notification assets (`app_icon::notify_assets`), which hand it to the OSC 99
/// icon rasteriser for the macOS and Windows system notification leg.
#[must_use]
pub(crate) const fn bundled_regular_font_bytes() -> &'static [u8] {
    CASKAYDIA_REGULAR
}

/// Bundled font bytes backing `face`, for tests asserting a face is the
/// bundled one. `None` for faces that are not bundled-backed by default
/// (the `Bundled*` fallbacks and `System`).
#[cfg(test)]
#[must_use]
pub(crate) fn bundled_face_bytes(face: FaceId) -> Option<&'static [u8]> {
    match face {
        FaceId::PrimaryRegular => Some(CASKAYDIA_REGULAR),
        FaceId::PrimaryBold => Some(CASKAYDIA_BOLD),
        FaceId::PrimaryItalic => Some(CASKAYDIA_ITALIC),
        FaceId::PrimaryBoldItalic => Some(CASKAYDIA_BOLD_ITALIC),
        FaceId::Emoji => Some(NOTO_COLOR_EMOJI),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
//  Supporting types
// ---------------------------------------------------------------------------

/// Identifies which face in the manager a glyph was resolved from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FaceId {
    /// Primary face (user font if configured, else bundled `CaskaydiaCove`).
    PrimaryRegular,
    /// Primary bold face.
    PrimaryBold,
    /// Primary italic face.
    PrimaryItalic,
    /// Primary bold-italic face.
    PrimaryBoldItalic,
    /// Bundled `CaskaydiaCove` — only present as fallback when a user font is primary.
    BundledRegular,
    /// Bundled bold face (fallback only).
    BundledBold,
    /// Bundled italic face (fallback only).
    BundledItalic,
    /// Bundled bold-italic face (fallback only).
    BundledBoldItalic,
    /// System emoji face.
    Emoji,
    /// Lazily-discovered system fallback face (index into `system_faces`).
    System(usize),
}

/// Resolved-glyph cache: `(codepoint, style)` -> `(face, glyph id)`.
///
/// Hashed with `foldhash`'s per-process random state rather than the std
/// `SipHash` default (about a fifth of a partial-dirty shaping pass) and
/// rather than an unkeyed hasher: the keys come from terminal output, so the
/// seed must not be predictable to a program choosing them. `foldhash` does
/// not claim full `HashDoS` resistance, which is why [`GLYPH_CACHE_CAP`] bounds
/// the map regardless.
type GlyphCache = HashMap<(char, GlyphStyle), (FaceId, u16), GlyphHashState>;

/// Largest number of entries the glyph cache holds before it is cleared.
///
/// The keys are controlled by the program printing to the terminal: it can
/// print every codepoint in every style, so without a bound the map grows to
/// Unicode times four styles. An entry is 32 bytes (an 8-byte key and a
/// 24-byte value, the `FaceId::System(usize)` payload setting the alignment)
/// plus one control byte. The table keeps its load at or below 7/8 and its
/// bucket count a power of two, so holding 65 536 entries takes 131 072
/// buckets: 131 072 times 33 bytes, about 4.1 MiB. A real session resolves a
/// few hundred distinct glyphs, and even a CJK-heavy one stays near 20 000
/// codepoints times the one or two styles it uses, so it never reaches the
/// cap. Reaching it means output that is enumerating glyphs, and clearing then
/// costs only re-resolution.
const GLYPH_CACHE_CAP: usize = 65_536;

/// Largest number of entries the system-fallback cache holds before it is
/// cleared.
///
/// Terminal output can stream an unbounded number of distinct codepoints that
/// no installed font covers, and each one adds a cached miss, so the map is
/// bounded. Clearing it costs only a repeated lookup for the codepoints still
/// in use; it never touches `system_faces`, so every `FaceId::System(idx)`
/// already handed out stays valid.
const SYSTEM_FALLBACK_CACHE_CAP: usize = 4096;

/// A system fallback face together with where it was loaded from.
#[derive(Debug)]
struct SystemFace {
    face: LoadedFace,
    /// The file and collection index the face was read from. `None` for a
    /// face registered directly from bytes (tests), which has no file.
    locator: Option<FaceLocator>,
}

/// Errors that can occur when constructing or rebuilding a [`FontManager`].
///
/// All variants represent build-time or environment invariant violations that
/// would have previously triggered a panic.  They are surfaced as typed errors
/// so the binary can log a diagnostic and exit cleanly rather than aborting.
#[derive(Debug, thiserror::Error)]
pub enum FontManagerError {
    /// A bundled font embedded via `include_bytes!` failed to parse with swash.
    /// This indicates a packaging or build-time corruption error.
    #[error("bundled font '{face}' is corrupt and cannot be parsed by swash")]
    BundledFontCorrupt {
        /// Human-readable name of the bundled face that failed.
        face: &'static str,
    },

    /// Re-parsing font data that was just successfully parsed failed.  This
    /// should only occur if the backing `Vec<u8>` was mutated between the
    /// successful parse and the re-parse, which is not possible in the current
    /// code paths.
    #[error("failed to re-parse previously-validated font data for {variant} variant")]
    ReparseFailed {
        /// Style variant being re-parsed (e.g., "bold", "italic").
        variant: &'static str,
    },

    /// Obtaining a `swash::FontRef` from a previously-loaded face failed.  The
    /// face was successfully parsed on load, so this indicates memory corruption
    /// or a bug in swash.
    #[error("swash FontRef unavailable for primary regular face")]
    FontRefUnavailable,
}

/// Style selector for glyph resolution, derived from format tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlyphStyle {
    /// Whether the glyph should use the bold face.
    pub bold: bool,
    /// Whether the glyph should use the italic face.
    pub italic: bool,
}

impl GlyphStyle {
    /// Create a new `GlyphStyle` from explicit bold and italic flags.
    #[must_use]
    pub const fn new(bold: bool, italic: bool) -> Self {
        Self { bold, italic }
    }

    /// Construct from the buffer-layer font types.
    #[must_use]
    pub fn from_format(weight: &FontWeight, decorations: FontDecorationFlags) -> Self {
        Self {
            bold: *weight == FontWeight::Bold,
            italic: decorations.contains(FontDecorations::Italic),
        }
    }
}

/// A loaded font face: owns the raw font data and caches the swash `CacheKey`.
///
/// The font data is stored as an enum to avoid copying bundled (`&'static`) data.
#[derive(Debug)]
struct LoadedFace {
    /// Raw font file bytes (owned or static).
    data: FontData,
    /// Index within the font collection (usually 0 for single-font files).
    index: usize,
    /// Swash cache key for this face.
    cache_key: swash::CacheKey,
}

/// Font data source.
///
/// The bytes are always held behind a single `Arc<[u8]>` — bundled
/// (`&'static`) fonts are copied into an `Arc` exactly once at load time
/// (`from_static`), heap-loaded fonts move their `Vec<u8>` into the `Arc`
/// (`from_owned`). Holding a single owner type means [`LoadedFace::arc_bytes`]
/// is *always* a cheap `Arc::clone` (refcount bump), so constructing a
/// [`CachedShaper`] on a cache miss never copies the font bytes — not even for
/// bundled fonts.
#[derive(Debug)]
struct FontData(Arc<[u8]>);

impl FontData {
    fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl LoadedFace {
    /// Load from static (bundled) font data.
    ///
    /// The `&'static` bytes are copied into an `Arc<[u8]>` exactly once here,
    /// at load time, so that later shaper-cache misses reuse the same allocation
    /// via a cheap `Arc::clone` rather than re-copying the (multi-MB) bundled
    /// font on every miss.
    fn from_static(data: &'static [u8]) -> Option<Self> {
        let data: Arc<[u8]> = Arc::from(data);
        let font_ref = swash::FontRef::from_index(&data, 0)?;
        let key = font_ref.key;
        Some(Self {
            data: FontData(data),
            index: 0,
            cache_key: key,
        })
    }

    /// Load from owned font data.
    fn from_owned(data: Vec<u8>, index: usize) -> Option<Self> {
        let data: Arc<[u8]> = Arc::from(data);
        let font_ref = swash::FontRef::from_index(&data, index)?;
        let key = font_ref.key;
        Some(Self {
            data: FontData(data),
            index,
            cache_key: key,
        })
    }

    /// The swash cache key for this face.
    const fn cache_key(&self) -> swash::CacheKey {
        self.cache_key
    }

    /// Create a `swash::FontRef` that borrows this face's data.
    fn as_font_ref(&self) -> Option<swash::FontRef<'_>> {
        swash::FontRef::from_index(self.as_bytes(), self.index)
    }

    fn as_bytes(&self) -> &[u8] {
        self.data.as_bytes()
    }

    /// Return this face's bytes as a stable, cheaply-cloneable `Arc<[u8]>`
    /// owner, suitable for constructing a [`CachedShaper`].
    ///
    /// Always a cheap `Arc::clone` (refcount bump) — the one-time copy of any
    /// `&'static` bundled bytes into the `Arc` happened at load time in
    /// [`Self::from_static`], so no font-byte copy occurs here on a cache miss.
    fn arc_bytes(&self) -> Arc<[u8]> {
        Arc::clone(&self.data.0)
    }

    /// Check if this face's charmap contains the given codepoint.
    fn has_glyph(&self, c: char) -> bool {
        self.as_font_ref().is_some_and(|f| f.charmap().map(c) != 0)
    }

    /// Map a codepoint to a glyph ID, returning 0 (`.notdef`) if unmapped.
    fn map_char(&self, c: char) -> u16 {
        self.as_font_ref().map_or(0, |f| f.charmap().map(c))
    }

    /// Whether this face carries color glyph tables (`COLR`/`CPAL` vector
    /// palettes or `CBDT`/`CBLC`/`sbix` bitmap strikes) — i.e. is a genuine
    /// color emoji font rather than a text font that happens to map an emoji
    /// codepoint to a monochrome outline.
    ///
    /// Test-only: production code no longer gates candidate emoji faces on
    /// this (the bundled face is always used); it remains as a
    /// regression check that the bundled face really is a color font and
    /// that a plain text font is not mistaken for one.
    #[cfg(test)]
    fn has_color_glyphs(&self) -> bool {
        self.as_font_ref().is_some_and(|f| {
            f.color_palettes().next().is_some() || f.color_strikes().next().is_some()
        })
    }

    /// Count how many codepoints across the [`EMOJI_BLOCKS`] this face's `cmap`
    /// actually maps to a glyph — a real coverage measurement over the font's
    /// character map.
    ///
    /// Test-only: production code no longer ranks candidate emoji faces by
    /// coverage; it remains as a regression check that the
    /// bundled face carries broad emoji coverage.
    #[cfg(test)]
    fn emoji_coverage(&self) -> u32 {
        self.as_font_ref().map_or(0, |f| {
            let charmap = f.charmap();
            let mut count = 0u32;
            for &(start, end) in EMOJI_BLOCKS {
                for cp in start..=end {
                    if let Some(c) = char::from_u32(cp)
                        && charmap.map(c) != 0
                    {
                        count += 1;
                    }
                }
            }
            count
        })
    }
}

/// Per-face shaping state cached across shape calls.
///
/// Holds the owned `harfrust::Font` parsed from the face's bytes. It is the
/// expensive, reusable part: it carries the parsed font tables and the
/// per-font OpenType layout caches, and cloning it is cheap (clones share one
/// instance). The cheap borrowing view, `harfrust::ShaperFont`, is rebuilt from
/// it on every shape call ([`FontManager::shape_cached`]); building it reuses
/// the font's cached layout data and allocates nothing of consequence. `Font`
/// holds a shared owner of the face's bytes (see [`harfrust_font`]) and has no
/// lifetime, so no self-referential storage is needed to cache it.
struct CachedShaper {
    /// The expensive, reusable per-face font and shaping data.
    font: harfrust::Font,
}

/// Cache key for a compiled `harfrust::ShapePlan`.
///
/// Distinguishes plans by face, ligature mode (which fully determines the
/// feature list, see [`LigatureShaping::features`]), and the buffer's guessed
/// script/direction. `harfrust::Script` and `harfrust::Direction` already
/// implement `Copy + Eq + Hash`, so no synthetic hashable representation is
/// needed. The script is the buffer's own `Option<Script>`: a run whose every
/// character is Common/Inherited/Unknown has no script, and that is the exact
/// value a one-shot shape call would plan for.
type PlanKey = (
    FaceId,
    LigatureShaping,
    Option<harfrust::Script>,
    harfrust::Direction,
);

/// The four style variants of a single font family.
struct PrimaryFaces {
    regular: LoadedFace,
    bold: LoadedFace,
    italic: LoadedFace,
    bold_italic: LoadedFace,
}

impl PrimaryFaces {
    /// Get the face matching the requested style.
    const fn get(&self, style: GlyphStyle) -> &LoadedFace {
        match (style.bold, style.italic) {
            (false, false) => &self.regular,
            (true, false) => &self.bold,
            (false, true) => &self.italic,
            (true, true) => &self.bold_italic,
        }
    }

    /// Get the face ID matching the requested style.
    const fn face_id(style: GlyphStyle, is_bundled_tier: bool) -> FaceId {
        if is_bundled_tier {
            match (style.bold, style.italic) {
                (false, false) => FaceId::BundledRegular,
                (true, false) => FaceId::BundledBold,
                (false, true) => FaceId::BundledItalic,
                (true, true) => FaceId::BundledBoldItalic,
            }
        } else {
            match (style.bold, style.italic) {
                (false, false) => FaceId::PrimaryRegular,
                (true, false) => FaceId::PrimaryBold,
                (false, true) => FaceId::PrimaryItalic,
                (true, true) => FaceId::PrimaryBoldItalic,
            }
        }
    }
}

/// A fallback face's own cell metrics, used to normalise its glyphs into the
/// primary cell.
///
/// All three are measured at the current rasterisation ppem. Cached per
/// [`FaceId`] because recomputing them (`compute_cell_metrics`, which parses the
/// OS/2 table and probes for Powerline glyphs) for every fallback glyph on every
/// frame is expensive.
#[derive(Debug, Clone, Copy)]
struct FallbackCellMetrics {
    /// The fallback face's own cell height in pixels.
    cell_h: f32,
    /// The fallback face's own baseline (cell-top to baseline) in pixels.
    baseline: f32,
    /// The fallback face's own cell width in pixels.
    cell_w: f32,
}

/// Most distinct font sizes [`FontManager::cell_size_at`] remembers. Zoom
/// steps are few; the bound keeps a long session of arbitrary sizes from
/// growing the map.
const CELL_SIZE_CACHE_LIMIT: usize = 32;

/// Result of a [`FontManager::rebuild`] call, indicating what changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebuildResult {
    /// Nothing changed — no work needed.
    NoChange,
    /// Font family changed — faces reloaded, cell size recomputed.
    FamilyChanged,
    /// Only font size changed — cell size recomputed, faces kept.
    SizeChanged,
}

impl RebuildResult {
    /// Returns `true` if any font-related state was invalidated.
    #[must_use]
    pub const fn font_changed(self) -> bool {
        matches!(self, Self::FamilyChanged | Self::SizeChanged)
    }
}

// ---------------------------------------------------------------------------
//  FontManager
// ---------------------------------------------------------------------------

/// Font manager for the terminal renderer.
///
/// Owns the font stack (primary faces, emoji, system fallback), computes cell size
/// from font metrics, and resolves individual glyphs to (face, `glyph_id`) pairs.
pub struct FontManager {
    /// Primary face stack (regular, bold, italic, bold-italic).
    /// If a user font is configured, it becomes primary; bundled `CaskaydiaCove`
    /// becomes the first fallback tier.
    primary: PrimaryFaces,

    /// Bundled `CaskaydiaCove` faces — present as a fallback tier only when a user
    /// font is active as primary. `None` when `CaskaydiaCove` is already primary.
    bundled_fallback: Option<PrimaryFaces>,

    /// System emoji face (Noto Color Emoji, Apple Color Emoji, etc.).
    emoji_face: Option<LoadedFace>,

    /// Lazily-discovered system fallback faces, keyed by codepoint.
    system_fallback_cache: HashMap<char, Option<usize>>,

    /// Heap of system fallback faces discovered so far.
    system_faces: Vec<SystemFace>,

    /// The background-built codepoint coverage index of the installed fonts.
    /// While it is not ready, fallback discovery walks the font database file
    /// by file; once it is, a lookup names the one file to read. Not cleared
    /// by `rebuild`: the set of installed fonts does not depend on the
    /// configured family, size or scale.
    fallback_index: FallbackIndexHandle,

    /// Resolved glyph cache: (codepoint, style) -> (`face_id`, `glyph_id`).
    glyph_cache: GlyphCache,

    /// Per-face cache of fallback cell metrics. Populated lazily by
    /// [`Self::fallback_cell_metrics`] and cleared on rebuild alongside
    /// `glyph_cache`. `None` means the face has no measurable metrics (or is a
    /// primary face). Interior mutability so the renderer can read metrics
    /// through a shared `&FontManager` while still caching.
    fallback_metrics_cache: RefCell<FxHashMap<FaceId, Option<FallbackCellMetrics>>>,

    /// Per-face cache of `harfrust` shaping data.
    /// Populated lazily by [`Self::build_cached_shaper`] (invoked from
    /// [`Self::shape_cached`]). A cached `harfrust::Font` is tied to the exact
    /// bytes and collection index it was built from, so an entry must be
    /// dropped whenever its `FaceId` may start naming different bytes:
    ///
    /// - `rebuild` clears the whole cache (the font family may change, and it
    ///   drops `system_faces`, which `FaceId::System(idx)` indexes into).
    /// - `set_font_size` and `update_pixels_per_point` keep every entry: they
    ///   keep `system_faces`, so every id still names the same bytes, and
    ///   `harfrust::Font` is independent of size (shaping sets no scale, so
    ///   positions are in font units).
    ///
    /// `None` means the face is not loaded, its collection index does not fit
    /// in `u32`, or it failed to parse as a `harfrust::Font`.
    shaper_cache: RefCell<FxHashMap<FaceId, Option<CachedShaper>>>,

    /// Per-`(face, ligatures, script, direction)` cache of compiled
    /// `harfrust::ShapePlan`s. Plan compilation is the
    /// second-most expensive part of cold shaping after font
    /// construction; caching it avoids recompiling an identical plan on every
    /// shape call. Invalidated together with `shaper_cache` and for the same
    /// reason: a plan is compiled against a specific face's bytes, so `rebuild`
    /// clears it and `set_font_size` / `update_pixels_per_point` evict only the
    /// entries whose `FaceId` is `System(_)`. A plan does not depend on size
    /// or DPI, so the remaining entries stay valid.
    plan_cache: RefCell<FxHashMap<PlanKey, Arc<harfrust::ShapePlan>>>,

    /// Per-face cache of the font's units per em, read lazily by
    /// [`Self::units_per_em`]. It depends only on the face's bytes, so it is
    /// invalidated exactly like `shaper_cache`: `rebuild` clears it and
    /// `set_font_size` / `update_pixels_per_point` evict the `FaceId::System(_)`
    /// entries. Only a known, non-zero value is stored: a face that is not
    /// loaded or reports zero is asked again, so a face that appears later
    /// (a system face registered after the first query) is not shadowed.
    units_per_em_cache: RefCell<FxHashMap<FaceId, u16>>,

    /// Cell sizes at font sizes other than the current one, read by
    /// [`Self::cell_size_at`], keyed by the size's bit pattern.
    ///
    /// A cell size depends on the primary regular face, the line height and the
    /// display scale, so `rebuild` and `update_pixels_per_point` clear it;
    /// `set_font_size` does not, because the sizes it caches are measured at
    /// the same face, line height and scale. Bounded by
    /// [`CELL_SIZE_CACHE_LIMIT`].
    cell_size_cache: RefCell<FxHashMap<u32, (u32, u32)>>,

    /// Authoritative cell width in integer pixels.
    cell_width: u32,

    /// Authoritative cell height in integer pixels.
    cell_height: u32,

    /// Baseline offset in pixels (ascent + top padding for headroom).
    ascent: f32,

    /// Scaled descent in pixels (for glyph baseline positioning).
    descent: f32,

    /// Scaled underline offset from baseline, in pixels.
    underline_offset: f32,

    /// Scaled strikethrough offset from baseline, in pixels.
    strikeout_offset: f32,

    /// Scaled stroke thickness in pixels.
    stroke_size: f32,

    /// Font size in points (as specified by the user in config).
    font_size_pt: f32,

    /// Line-height multiplier (`config.font.line_height`) used as the deliberate
    /// row-pitch factor over the font's tight `ascent + descent` ink box. See
    /// [`compute_cell_layout`].
    line_height: f32,

    /// Display scale factor (`egui::Context::pixels_per_point()`).
    ///
    /// Used together with `font_size_pt` to compute the correct ppem value
    /// for swash metric queries: `ppem = font_size_pt × (96/72) × pixels_per_point`.
    pixels_per_point: f32,

    /// The currently-active font family name (or `None` for bundled default).
    current_family: Option<String>,

    /// fontdb database for system font discovery.
    font_db: Database,

    /// [`FontSource::Test`] only when [`Self::new_for_tests`] built this, so
    /// that a test can tell its empty database from a scan of a host that has
    /// no fonts.
    #[cfg(test)]
    font_source: FontSource,
}

impl FontManager {
    /// Create a new `FontManager` with the given configuration.
    ///
    /// Loads the primary faces (user font or bundled `CaskaydiaCove`), resolves the
    /// bundled emoji face, and computes the authoritative cell size.
    ///
    /// `pixels_per_point` is the display scale factor from
    /// `egui::Context::pixels_per_point()`. It is used together with the
    /// configured font size (in typographic points) to compute the correct
    /// ppem value for swash metric queries.
    ///
    /// # Errors
    ///
    /// Returns [`FontManagerError`] if the bundled fonts fail to parse, if
    /// re-parsing validated font data fails, or if a swash `FontRef` cannot be
    /// obtained from a loaded face.  All such errors indicate build-time or
    /// memory-corruption invariant violations and should be treated as fatal
    /// by the binary.
    pub fn new(config: &Config, pixels_per_point: f32) -> Result<Self, FontManagerError> {
        let mut font_db = Database::new();
        font_db.load_system_fonts();
        Self::with_font_database(config, pixels_per_point, font_db)
    }

    /// [`Self::new`] over an empty font database, for tests.
    ///
    /// It skips the system-font scan, which dominates construction and makes
    /// the result depend on the host. It is the right constructor for any
    /// test that does not need the installed fonts (a family given as a file
    /// path, or a missing family, works too); a test that does need them must
    /// go through [`Self::new`].
    ///
    /// # Errors
    ///
    /// The same as [`Self::new`].
    #[cfg(test)]
    pub(crate) fn new_for_tests(
        config: &Config,
        pixels_per_point: f32,
    ) -> Result<Self, FontManagerError> {
        let mut manager = Self::with_font_database(config, pixels_per_point, Database::new())?;
        manager.font_source = FontSource::Test;
        Ok(manager)
    }

    /// Where family names and fallbacks are looked up.
    #[cfg(test)]
    pub(crate) const fn font_source(&self) -> FontSource {
        self.font_source
    }

    /// The user family in effect; `None` is the bundled default.
    #[cfg(test)]
    pub(crate) fn active_family(&self) -> Option<&str> {
        self.current_family.as_deref()
    }

    /// [`Self::new`] over an already-built font database.
    ///
    /// Scanning the installed system fonts dominates construction, and a
    /// config with no `font.family` never consults the database, so a caller
    /// that does not need system fonts can hand in an empty one.
    ///
    /// # Errors
    ///
    /// The same as [`Self::new`].
    fn with_font_database(
        config: &Config,
        pixels_per_point: f32,
        font_db: Database,
    ) -> Result<Self, FontManagerError> {
        let bundled = load_bundled_faces()?;
        let font_size_pt = config.font.size;
        let line_height = config.font.line_height;

        let (primary, bundled_fallback, current_family) =
            if let Some(family) = config.font.family.as_deref() {
                if let Some(user_primary) = load_user_faces(family, &font_db)? {
                    info!("Loaded user font '{}' as primary", family);
                    (user_primary, Some(bundled), Some(family.to_owned()))
                } else {
                    let suggestions = suggest_similar_families(family, &font_db);
                    if suggestions.is_empty() {
                        warn!(
                            "Failed to load user font '{}'; falling back to bundled CaskaydiaCove",
                            family
                        );
                    } else {
                        warn!(
                            "Failed to load user font '{}'; falling back to bundled CaskaydiaCove. \
                             Similar families found: {}",
                            family,
                            suggestions.join(", ")
                        );
                    }
                    (bundled, None, None)
                }
            } else {
                (bundled, None, None)
            };

        // Always resolves to the bundled Noto Color Emoji face.
        let emoji_face = discover_emoji_face();

        let font_size_ppem = pt_to_ppem(font_size_pt, pixels_per_point);
        let CellMetrics {
            cell_width,
            cell_height,
            ascent,
            descent,
            underline_offset,
            strikeout_offset,
            stroke_size,
        } = compute_cell_metrics(&primary.regular, font_size_ppem, line_height)?;

        Ok(Self {
            primary,
            bundled_fallback,
            emoji_face,
            system_fallback_cache: HashMap::new(),
            system_faces: Vec::new(),
            fallback_index: FallbackIndexHandle::empty(),
            glyph_cache: GlyphCache::default(),
            fallback_metrics_cache: RefCell::new(FxHashMap::default()),
            shaper_cache: RefCell::new(FxHashMap::default()),
            plan_cache: RefCell::new(FxHashMap::default()),
            units_per_em_cache: RefCell::new(FxHashMap::default()),
            cell_size_cache: RefCell::new(FxHashMap::default()),
            cell_width,
            cell_height,
            ascent,
            descent,
            underline_offset,
            strikeout_offset,
            stroke_size,
            font_size_pt,
            line_height,
            pixels_per_point,
            current_family,
            font_db,
            #[cfg(test)]
            font_source: FontSource::Host,
        })
    }

    // -----------------------------------------------------------------------
    //  Public accessors
    // -----------------------------------------------------------------------

    /// Authoritative cell width in integer pixels.
    #[must_use]
    pub const fn cell_width(&self) -> u32 {
        self.cell_width
    }

    /// Authoritative cell height in integer pixels.
    #[must_use]
    pub const fn cell_height(&self) -> u32 {
        self.cell_height
    }

    /// Cell size as `(width, height)` in integer pixels.
    #[must_use]
    pub const fn cell_size(&self) -> (u32, u32) {
        (self.cell_width, self.cell_height)
    }

    /// The cell size `size_pt` would give, as `(width, height)` in integer
    /// pixels, without switching to it.
    ///
    /// The same measurement [`Self::set_font_size`] makes, so after
    /// `set_font_size(size_pt)` [`Self::cell_size`] returns exactly this. It
    /// touches no glyph, atlas or shaping cache: the face is only measured, and
    /// the answer is remembered per size. A size within `f32::EPSILON` of the
    /// current one is the current cell size, as `set_font_size` treats it.
    ///
    /// # Errors
    ///
    /// Returns [`FontManagerError::FontRefUnavailable`] if the primary face
    /// cannot be measured; as for [`Self::set_font_size`], that is an invariant
    /// violation.
    pub fn cell_size_at(&self, size_pt: f32) -> Result<(u32, u32), FontManagerError> {
        if (size_pt - self.font_size_pt).abs() <= f32::EPSILON {
            return Ok(self.cell_size());
        }
        let key = size_pt.to_bits();
        if let Some(&size) = self.cell_size_cache.borrow().get(&key) {
            return Ok(size);
        }
        let metrics = compute_cell_metrics(
            &self.primary.regular,
            pt_to_ppem(size_pt, self.pixels_per_point),
            self.line_height,
        )?;
        let size = (metrics.cell_width, metrics.cell_height);
        let mut cache = self.cell_size_cache.borrow_mut();
        if cache.len() >= CELL_SIZE_CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(key, size);
        Ok(size)
    }

    /// Baseline offset in pixels (ascent + top padding).
    ///
    /// The renderer uses this as the Y distance from the top of each cell row
    /// to the text baseline.  Includes a small top pad so glyphs are not flush
    /// against the top edge of the cell.
    #[must_use]
    pub const fn ascent(&self) -> f32 {
        self.ascent
    }

    /// Scaled font descent in pixels (distance from baseline to bottom, positive).
    #[must_use]
    pub const fn descent(&self) -> f32 {
        self.descent
    }

    /// Scaled underline offset from baseline in pixels.
    #[must_use]
    pub const fn underline_offset(&self) -> f32 {
        self.underline_offset
    }

    /// Scaled strikethrough offset from baseline in pixels.
    #[must_use]
    pub const fn strikeout_offset(&self) -> f32 {
        self.strikeout_offset
    }

    /// Scaled stroke thickness in pixels.
    #[must_use]
    pub const fn stroke_size(&self) -> f32 {
        self.stroke_size
    }

    /// Current font size in points.
    #[must_use]
    pub const fn font_size_pt(&self) -> f32 {
        self.font_size_pt
    }

    /// The pixels-per-em size glyphs must be **rasterized** at.
    ///
    /// This is the same ppem the cell metrics (ascent, descent, cell width)
    /// are computed at — `font_size_pt × 96/72 × pixels_per_point`. Glyphs
    /// MUST be rasterized at this size so their ink lines up with the baseline
    /// and cell geometry. Rasterizing at any other size (e.g. the cell
    /// *height*, which for Nerd Fonts is inflated by the OS/2 win-metrics
    /// floor) scales every glyph by the wrong factor, making text too large
    /// and pushing it toward the top of the cell.
    #[must_use]
    pub fn rasterization_ppem(&self) -> f32 {
        pt_to_ppem(self.font_size_pt, self.pixels_per_point)
    }

    // -----------------------------------------------------------------------
    //  Glyph resolution
    // -----------------------------------------------------------------------

    /// Resolve a codepoint + style to a `(FaceId, glyph_id)` pair.
    ///
    /// Tries each fallback tier in order:
    /// 1. Primary face (user font or bundled `CaskaydiaCove`)
    /// 2. Bundled fallback (`CaskaydiaCove`, only when a user font is primary)
    /// 3. Emoji face
    /// 4. System fallback (fontdb discovery, cached per codepoint)
    /// 5. Tofu (`.notdef` glyph from the primary regular face)
    ///
    /// Results are cached per `(codepoint, style)` pair.
    pub fn resolve_glyph(&mut self, codepoint: char, style: GlyphStyle) -> (FaceId, u16) {
        if let Some(&cached) = self.glyph_cache.get(&(codepoint, style)) {
            return cached;
        }

        let result = self.resolve_glyph_uncached(codepoint, style);
        self.cache_resolved_glyph((codepoint, style), result);
        result
    }

    /// Record a resolved glyph, clearing the cache first when it is full.
    ///
    /// The keys are `(codepoint, style)` pairs chosen by whatever program is
    /// printing to the terminal, so the cache must not grow with them; see
    /// [`GLYPH_CACHE_CAP`]. Clearing costs only re-resolution of the glyphs
    /// still in use, and a bound that cheap needs no eviction order.
    fn cache_resolved_glyph(&mut self, key: (char, GlyphStyle), value: (FaceId, u16)) {
        if self.glyph_cache.len() >= GLYPH_CACHE_CAP {
            self.glyph_cache.clear();
        }
        self.glyph_cache.insert(key, value);
    }

    /// Get the raw font data bytes for a given `FaceId`.
    ///
    /// Returns `None` if the face is not loaded (e.g. a bundled fallback
    /// when no user font is active).
    #[must_use]
    pub fn face_data(&self, face_id: FaceId) -> Option<&[u8]> {
        self.loaded_face(face_id).map(LoadedFace::as_bytes)
    }

    /// Get the font collection index for a given `FaceId`.
    ///
    /// Returns `None` if the face is not loaded.
    #[must_use]
    pub fn face_index(&self, face_id: FaceId) -> Option<usize> {
        self.loaded_face(face_id).map(|f| f.index)
    }

    /// Shape `text` for `face_id` using a cached `harfrust::Font` and a
    /// cached compiled `harfrust::ShapePlan`, instead of
    /// re-parsing the font and recompiling the plan on every call.
    ///
    /// The input `harfrust::Buffer` is built here (`new`, `push_str`,
    /// `guess_segment_properties`) rather than supplied by the caller. harfrust
    /// does not guess segment properties on its own, and both are required:
    /// `ShapePlan::new` panics if the direction is `Invalid`, and shaping
    /// with a plan requires the plan's script/direction to equal the buffer's
    /// (harfrust 0.15 reports a mismatch as a `ShapeError` rather than shaping
    /// with the wrong plan).
    ///
    /// The plan key `(FaceId, LigatureShaping, Option<Script>, Direction)`
    /// captures every plan input: the buffer is built here with no language
    /// set (language is always `None`), and script and direction are guessed
    /// here, so a caller cannot shape with a language, script or direction the
    /// key does not record. The plan's features come from
    /// `ligatures.features()`, which is also passed to
    /// `ShapeOptions::features`.
    ///
    /// Returns `None` if the face is not loaded or fails to parse as a
    /// `harfrust::Font`, or if harfrust rejects the shape call — callers must
    /// fall back to tofu glyphs in that case.
    #[must_use]
    pub(crate) fn shape_cached(
        &self,
        face_id: FaceId,
        ligatures: LigatureShaping,
        text: &str,
    ) -> Option<harfrust::Buffer> {
        let mut buffer = harfrust::Buffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();

        if !self.shaper_cache.borrow().contains_key(&face_id) {
            let built = self.build_cached_shaper(face_id);
            self.shaper_cache.borrow_mut().insert(face_id, built);
        }

        let shaper_cache = self.shaper_cache.borrow();
        let cached = shaper_cache.get(&face_id)?.as_ref()?;
        // Cheap per-call borrow view over the cached font.
        let shaper_font = harfrust::ShaperFont::new(&cached.font);

        let features = ligatures.features();
        let script = buffer.script();
        let direction = buffer.direction();
        let plan_key: PlanKey = (face_id, ligatures, script, direction);

        // Clone the cached `Arc` (if any) out from under the immutable borrow
        // first, so the borrow is released before a miss needs `borrow_mut()`
        // — holding the `Ref` across that call would panic at runtime.
        let cached_plan = self.plan_cache.borrow().get(&plan_key).cloned();
        let plan = cached_plan.unwrap_or_else(|| {
            // The plan is built from the buffer's own raw script and
            // direction, exactly as a one-shot `harfrust::shape` call with no
            // plan would build it. The key's script/direction are taken from
            // this very buffer, so the plan always matches it; if it ever did
            // not, `harfrust::shape` returns a `ShapeError` rather than
            // shaping with the wrong plan. The output-identity test shapes
            // pure-Common-script runs (`->`, `!=`) against the uncached path
            // to guard this.
            let plan = Arc::new(harfrust::ShapePlan::new(
                &cached.font,
                direction,
                script,
                None,
                features,
            ));
            self.plan_cache
                .borrow_mut()
                .insert(plan_key, Arc::clone(&plan));
            plan
        });

        let options = harfrust::ShapeOptions::new()
            .plan(Some(&plan))
            .features(features);
        match harfrust::shape(&shaper_font, &mut buffer, options) {
            Ok(()) => Some(buffer),
            Err(error) => {
                tracing::warn!(?face_id, %error, "harfrust rejected the cached shape plan");
                None
            }
        }
    }

    /// Build (but do not cache) a [`CachedShaper`] for `face_id`. Called from
    /// [`Self::shape_cached`] on a shaper-cache miss.
    ///
    /// Parses the font once (to validate it and build the `harfrust::Font`)
    /// and returns `None` if the face is not loaded, its collection index does
    /// not fit in `u32`, or it fails to parse. An index that does not fit is a
    /// failure rather than silently falling back to index 0, which would shape
    /// with a different face than the one requested.
    fn build_cached_shaper(&self, face_id: FaceId) -> Option<CachedShaper> {
        let loaded = self.loaded_face(face_id)?;
        let index = u32::value_from(loaded.index).ok()?;
        let font = harfrust_font(loaded.arc_bytes(), index)?;
        Some(CachedShaper { font })
    }

    /// Number of per-face font entries currently cached in [`Self::shaper_cache`].
    ///
    /// Test-only: exposes cache population without leaking internals into
    /// the production API.
    #[cfg(test)]
    pub(crate) fn shaper_cache_len(&self) -> usize {
        self.shaper_cache.borrow().len()
    }

    /// Number of shape plans currently cached in [`Self::plan_cache`].
    ///
    /// Test-only: exposes cache population without leaking internals into
    /// the production API.
    #[cfg(test)]
    pub(crate) fn plan_cache_len(&self) -> usize {
        self.plan_cache.borrow().len()
    }

    /// Create a `swash::FontRef` for the given `FaceId`.
    ///
    /// Returns `None` if the face is not loaded.
    #[must_use]
    pub fn swash_font_ref(&self, face_id: FaceId) -> Option<swash::FontRef<'_>> {
        self.loaded_face(face_id)?.as_font_ref()
    }

    /// The font units per em of `face_id`, which converts shaper positions
    /// (font units) to ems.
    ///
    /// `None` when the face is not loaded or reports zero (never cached, so
    /// the answer follows the face if it is loaded later). Cached per face
    /// otherwise: asking swash for the face's metrics parses its tables, and shaping
    /// asks on every run-cache miss.
    #[must_use]
    pub fn units_per_em(&self, face_id: FaceId) -> Option<u16> {
        if let Some(&cached) = self.units_per_em_cache.borrow().get(&face_id) {
            return Some(cached);
        }
        let computed = self
            .swash_font_ref(face_id)
            .map(|font_ref| font_ref.metrics(&[]).units_per_em)
            .filter(|&upem| upem != 0)?;
        self.units_per_em_cache
            .borrow_mut()
            .insert(face_id, computed);
        Some(computed)
    }

    /// Get the swash `CacheKey` for a given `FaceId`.
    ///
    /// Returns `None` if the face is not loaded.
    #[must_use]
    pub fn face_cache_key(&self, face_id: FaceId) -> Option<swash::CacheKey> {
        self.loaded_face(face_id).map(LoadedFace::cache_key)
    }

    /// The own cell height, baseline, and cell width of a **fallback** face, at
    /// the current rasterisation ppem.
    ///
    /// A glyph resolved from a fallback face (bundled or system) was designed
    /// against *that* font's cell, not the primary font's. To place it into the
    /// primary cell without clipping or mis-centring, the renderer needs the
    /// fallback face's own `(cell_height, baseline, cell_width)` so it can scale
    /// the glyph independently on each axis into the primary cell.
    ///
    /// Returns `(cell_height, baseline, cell_width)`, or `None` for the primary
    /// faces (they drive the grid directly and need no normalisation) and for
    /// any face that cannot be measured.
    ///
    /// The result is cached per [`FaceId`]: this is called for every
    /// fallback glyph on every frame, and `compute_cell_metrics` (OS/2 parsing +
    /// Powerline probe) is far too costly to repeat per glyph.
    #[must_use]
    pub fn fallback_cell_metrics(&self, face_id: FaceId) -> Option<(f32, f32, f32)> {
        if let Some(cached) = self.fallback_metrics_cache.borrow().get(&face_id) {
            return cached.map(|m| (m.cell_h, m.baseline, m.cell_w));
        }

        let computed = self.compute_fallback_cell_metrics(face_id);
        self.fallback_metrics_cache
            .borrow_mut()
            .insert(face_id, computed);
        computed.map(|m| (m.cell_h, m.baseline, m.cell_w))
    }

    /// Uncached computation backing [`Self::fallback_cell_metrics`].
    fn compute_fallback_cell_metrics(&self, face_id: FaceId) -> Option<FallbackCellMetrics> {
        match face_id {
            FaceId::PrimaryRegular
            | FaceId::PrimaryBold
            | FaceId::PrimaryItalic
            | FaceId::PrimaryBoldItalic => None,
            _ => {
                let face = self.loaded_face(face_id)?;
                let ppem = pt_to_ppem(self.font_size_pt, self.pixels_per_point);
                let cm = compute_cell_metrics(face, ppem, self.line_height).ok()?;
                let cell_h: f32 = cm.cell_height.value_as::<f32>().ok()?;
                let cell_w: f32 = cm.cell_width.value_as::<f32>().ok()?;
                Some(FallbackCellMetrics {
                    cell_h,
                    baseline: cm.ascent,
                    cell_w,
                })
            }
        }
    }

    // -----------------------------------------------------------------------
    //  Hot reload
    // -----------------------------------------------------------------------

    /// Compare the current configuration against the given `Config` and reload
    /// fonts / recompute cell size as needed.
    ///
    /// Returns a [`RebuildResult`] indicating what changed so the caller can
    /// invalidate the glyph atlas and shaping cache if necessary.
    ///
    /// `pixels_per_point` is the current display scale factor; it may have
    /// changed since the last rebuild (e.g. the window was dragged to a
    /// different monitor).
    ///
    /// # Errors
    ///
    /// Returns [`FontManagerError`] if the bundled fonts or user font data
    /// cannot be (re-)loaded.  Such errors represent build-time or memory
    /// corruption invariant violations and should be treated as fatal.
    pub fn rebuild(
        &mut self,
        config: &Config,
        pixels_per_point: f32,
    ) -> Result<RebuildResult, FontManagerError> {
        let new_family = config.font.family.as_deref();
        let new_size = config.font.size;
        let new_line_height = config.font.line_height;

        let requested_family_differs = new_family != self.current_family.as_deref();
        let size_changed = (new_size - self.font_size_pt).abs() > f32::EPSILON;
        let ppp_changed = (pixels_per_point - self.pixels_per_point).abs() > f32::EPSILON;
        let line_height_changed = (new_line_height - self.line_height).abs() > f32::EPSILON;

        if !requested_family_differs && !size_changed && !ppp_changed && !line_height_changed {
            return Ok(RebuildResult::NoChange);
        }

        // Track whether the effective font family actually changed (as opposed
        // to the config requesting a font that fails to load and falls back to
        // the same bundled CaskaydiaCove that was already active).
        let old_effective = self.current_family.clone();
        let mut effective_family_changed = false;

        if requested_family_differs {
            let bundled = load_bundled_faces()?;

            let (primary, bundled_fallback, current_family) = if let Some(family) = new_family {
                if let Some(user_primary) = load_user_faces(family, &self.font_db)? {
                    info!("Reloaded user font '{}' as primary", family);
                    (user_primary, Some(bundled), Some(family.to_owned()))
                } else {
                    warn!(
                        "Failed to reload user font '{}'; using bundled CaskaydiaCove",
                        family
                    );
                    (bundled, None, None)
                }
            } else {
                (bundled, None, None)
            };

            effective_family_changed = current_family != old_effective;
            self.primary = primary;
            self.bundled_fallback = bundled_fallback;
            self.current_family = current_family;
        }

        self.font_size_pt = new_size;
        self.line_height = new_line_height;
        self.pixels_per_point = pixels_per_point;
        let font_size_ppem = pt_to_ppem(self.font_size_pt, self.pixels_per_point);
        let metrics =
            compute_cell_metrics(&self.primary.regular, font_size_ppem, self.line_height)?;
        self.apply_cell_metrics(metrics);

        // Clear caches — glyph IDs and system face mappings may differ.
        self.glyph_cache.clear();
        self.system_fallback_cache.clear();
        self.system_faces.clear();
        self.fallback_metrics_cache.borrow_mut().clear();
        // The font family may have changed, so a cached `harfrust::Font`
        // (built from a specific `FaceId`'s byte buffer) or `ShapePlan`
        // (compiled against a specific face) may now reference the wrong
        // font entirely — this clear is required for correctness, not just
        // consistency.
        self.shaper_cache.borrow_mut().clear();
        self.plan_cache.borrow_mut().clear();
        self.units_per_em_cache.borrow_mut().clear();
        self.cell_size_cache.borrow_mut().clear();

        if effective_family_changed {
            Ok(RebuildResult::FamilyChanged)
        } else if size_changed || ppp_changed || line_height_changed {
            Ok(RebuildResult::SizeChanged)
        } else {
            // The config requested a different family, but after attempting to
            // load it, the effective font is the same (e.g. both old and new
            // fell back to bundled CaskaydiaCove).  No observable change.
            Ok(RebuildResult::NoChange)
        }
    }

    /// Change the font size without altering the font family.
    ///
    /// Used by font zoom (Ctrl+Plus/Minus/0) to apply a per-tab effective
    /// font size that differs from the config's base size.  Returns `Ok(true)`
    /// if the size actually changed and the cell metrics were recomputed.
    /// Discovered fallback faces, glyph lookups and shaping data are kept:
    /// none of them depends on size.
    ///
    /// # Errors
    ///
    /// Returns [`FontManagerError::FontRefUnavailable`] if re-computing cell
    /// metrics fails due to swash being unable to produce a `FontRef` from the
    /// previously-validated primary face.
    pub fn set_font_size(&mut self, size_pt: f32) -> Result<bool, FontManagerError> {
        if (size_pt - self.font_size_pt).abs() <= f32::EPSILON {
            return Ok(false);
        }

        self.font_size_pt = size_pt;
        let font_size_ppem = pt_to_ppem(self.font_size_pt, self.pixels_per_point);
        let metrics =
            compute_cell_metrics(&self.primary.regular, font_size_ppem, self.line_height)?;
        self.apply_cell_metrics(metrics);

        // Only the fallback faces' cell metrics are measured at a size. Which
        // face covers a codepoint, its glyph id, the discovered system faces
        // and their shaping data (`harfrust::Font` / `ShapePlan` set no scale;
        // positions are font units) are all size-independent, so they are
        // kept: rediscovering the system faces means reading installed font
        // files from disk, which made every zoom step stall.
        self.fallback_metrics_cache.borrow_mut().clear();

        Ok(true)
    }

    /// Check whether `pixels_per_point` has changed and recompute cell metrics
    /// if so.  Returns `Ok(true)` when metrics were recomputed (callers should
    /// invalidate the glyph atlas and shaping cache).
    ///
    /// This is a lightweight per-frame check intended to handle monitor DPI
    /// changes (e.g. dragging the window to a `HiDPI` display) without requiring
    /// a full config reload.
    /// Returns the currently-stored display scale factor.
    #[must_use]
    pub const fn pixels_per_point(&self) -> f32 {
        self.pixels_per_point
    }

    /// Recompute cell metrics if the `pixels_per_point` has changed.
    ///
    /// # Errors
    ///
    /// Returns [`FontManagerError::FontRefUnavailable`] if re-computing cell
    /// metrics fails.
    pub fn update_pixels_per_point(
        &mut self,
        pixels_per_point: f32,
    ) -> Result<bool, FontManagerError> {
        if (pixels_per_point - self.pixels_per_point).abs() <= f32::EPSILON {
            return Ok(false);
        }

        self.pixels_per_point = pixels_per_point;
        let font_size_ppem = pt_to_ppem(self.font_size_pt, self.pixels_per_point);
        let metrics =
            compute_cell_metrics(&self.primary.regular, font_size_ppem, self.line_height)?;
        self.apply_cell_metrics(metrics);
        self.cell_size_cache.borrow_mut().clear();

        // As in `set_font_size`: only the fallback cell metrics depend on the
        // ppem. Face discovery, glyph ids and shaping data are DPI-independent
        // and kept.
        self.fallback_metrics_cache.borrow_mut().clear();

        Ok(true)
    }

    /// Return a sorted, deduplicated list of the monospaced font family names
    /// installed on the system.
    ///
    /// A family is listed when `fontdb` flags one of its faces as monospaced,
    /// or when the fallback index recorded uniform printable-ASCII advances for
    /// it. The second rule catches non-Mono Nerd Fonts, whose wide icon glyphs
    /// clear the `post` table's fixed-pitch flag although their text glyphs
    /// share one advance. Until the background fallback index is ready only
    /// the `fontdb` flag is used, so the list can grow once it is.
    ///
    /// The list is computed fresh from the `fontdb` database each time it is
    /// called. The settings modal reads the list once when it opens, so the
    /// cost is negligible and the list can grow the next time Settings opens
    /// after the index is ready.
    #[must_use]
    pub fn enumerate_monospace_families(&self) -> Vec<String> {
        let index = self.fallback_index.get();
        let mut seen = std::collections::HashSet::new();
        let mut families: Vec<String> = self
            .font_db
            .faces()
            .filter(|f| {
                f.monospaced
                    || index.as_ref().is_some_and(|index| {
                        f.families
                            .iter()
                            .any(|(name, _)| index.has_uniform_ascii(name))
                    })
            })
            .flat_map(|f| f.families.iter().map(|(name, _)| name.clone()))
            .filter(|name| seen.insert(name.clone()))
            .collect();
        families.sort_unstable();
        families
    }

    // -----------------------------------------------------------------------
    //  Internal helpers
    // -----------------------------------------------------------------------

    /// Resolve a glyph without consulting the cache.
    fn resolve_glyph_uncached(&mut self, codepoint: char, style: GlyphStyle) -> (FaceId, u16) {
        // 1. Primary face
        let primary_face = self.primary.get(style);
        let gid = primary_face.map_char(codepoint);
        if gid != 0 {
            return (PrimaryFaces::face_id(style, false), gid);
        }

        // 2. Bundled fallback (only when user font is primary)
        if let Some(bundled) = &self.bundled_fallback {
            let bundled_face = bundled.get(style);
            let gid = bundled_face.map_char(codepoint);
            if gid != 0 {
                return (PrimaryFaces::face_id(style, true), gid);
            }
        }

        // 3. Emoji face
        if let Some(emoji) = &self.emoji_face {
            let gid = emoji.map_char(codepoint);
            if gid != 0 {
                return (FaceId::Emoji, gid);
            }
        }

        // 4. System fallback (lazy discovery via fontdb)
        if let Some(result) = self.try_system_fallback(codepoint) {
            return result;
        }

        // 5. Tofu — return .notdef (glyph 0) from primary regular face
        (FaceId::PrimaryRegular, 0)
    }

    /// Use `handle` to find system fallback faces instead of walking the font
    /// database file by file.
    pub fn set_fallback_index(&mut self, handle: FallbackIndexHandle) {
        self.fallback_index = handle;
    }

    /// Replace the font database the uncached walk searches.
    ///
    /// Exists only so benchmarks and tests can run fallback discovery against
    /// a fixed set of fonts instead of whatever the host has installed. It is
    /// not supported API and must not be called from production code.
    #[doc(hidden)]
    pub fn replace_font_database_for_bench(&mut self, db: Database) {
        self.font_db = db;
    }

    /// The coverage-index handle this manager resolves fallback faces
    /// through, so a test can check which index a window was given.
    #[cfg(test)]
    pub(crate) const fn fallback_index(&self) -> &FallbackIndexHandle {
        &self.fallback_index
    }

    /// Record the outcome of a fallback search for `codepoint`, clearing the
    /// cache first when it is full (see [`SYSTEM_FALLBACK_CACHE_CAP`]).
    fn cache_system_fallback(&mut self, codepoint: char, face: Option<usize>) {
        if self.system_fallback_cache.len() >= SYSTEM_FALLBACK_CACHE_CAP {
            self.system_fallback_cache.clear();
        }
        self.system_fallback_cache.insert(codepoint, face);
    }

    /// Try to find a system font containing the given codepoint.
    fn try_system_fallback(&mut self, codepoint: char) -> Option<(FaceId, u16)> {
        // Check if we've already looked up this codepoint.
        if let Some(cached_idx) = self.system_fallback_cache.get(&codepoint) {
            return cached_idx.map(|idx| {
                let gid = self.system_faces[idx].face.map_char(codepoint);
                (FaceId::System(idx), gid)
            });
        }

        // Check existing system faces first.
        let loaded_hit = self
            .system_faces
            .iter()
            .position(|system| system.face.has_glyph(codepoint));
        if let Some(idx) = loaded_hit {
            let gid = self.system_faces[idx].face.map_char(codepoint);
            self.cache_system_fallback(codepoint, Some(idx));
            return Some((FaceId::System(idx), gid));
        }

        // Find a face covering this codepoint. With the coverage index ready
        // the answer is one lookup and at most one file read, and the walk
        // never runs: an uncovered codepoint costs no I/O at all.
        let found = match self.fallback_index.get() {
            Some(index) => index.lookup(codepoint).and_then(|locator| {
                // A face loaded from this file that did not match above no
                // longer maps the codepoint (the file changed since it was
                // indexed); reading it again cannot change that.
                let loaded = self
                    .system_faces
                    .iter()
                    .any(|system| system.locator.as_ref() == Some(locator));
                if loaded {
                    None
                } else {
                    load_system_face(locator)
                }
            }),
            None => find_system_face_for_char(&self.font_db, codepoint),
        };

        // A face whose file changed since indexing may no longer map the
        // codepoint; treat that as a miss rather than naming glyph 0.
        match found {
            Some(system) if system.face.has_glyph(codepoint) => {
                let idx = self.system_faces.len();
                let gid = system.face.map_char(codepoint);
                self.system_faces.push(system);
                self.cache_system_fallback(codepoint, Some(idx));
                Some((FaceId::System(idx), gid))
            }
            _ => {
                self.cache_system_fallback(codepoint, None);
                None
            }
        }
    }

    /// Register `data` as a face of its own and make `codepoints` resolve to
    /// it for `style`, so a test can shape a script no installed font is
    /// guaranteed to cover.
    ///
    /// The face is appended to the system fallback faces, so it is named by
    /// `FaceId::System`. Returns `None` when `data` is not a parsable font.
    #[cfg(test)]
    pub(crate) fn register_test_face(
        &mut self,
        data: &'static [u8],
        codepoints: &[char],
        style: GlyphStyle,
    ) -> Option<FaceId> {
        let loaded = LoadedFace::from_static(data)?;
        let face_id = FaceId::System(self.system_faces.len());
        for &codepoint in codepoints {
            self.glyph_cache
                .insert((codepoint, style), (face_id, loaded.map_char(codepoint)));
        }
        self.system_faces.push(SystemFace {
            face: loaded,
            locator: None,
        });
        Some(face_id)
    }

    /// Look up a `LoadedFace` by its `FaceId`.
    fn loaded_face(&self, face_id: FaceId) -> Option<&LoadedFace> {
        match face_id {
            FaceId::PrimaryRegular => Some(&self.primary.regular),
            FaceId::PrimaryBold => Some(&self.primary.bold),
            FaceId::PrimaryItalic => Some(&self.primary.italic),
            FaceId::PrimaryBoldItalic => Some(&self.primary.bold_italic),
            FaceId::BundledRegular => self.bundled_fallback.as_ref().map(|b| &b.regular),
            FaceId::BundledBold => self.bundled_fallback.as_ref().map(|b| &b.bold),
            FaceId::BundledItalic => self.bundled_fallback.as_ref().map(|b| &b.italic),
            FaceId::BundledBoldItalic => self.bundled_fallback.as_ref().map(|b| &b.bold_italic),
            FaceId::Emoji => self.emoji_face.as_ref(),
            FaceId::System(idx) => self.system_faces.get(idx).map(|system| &system.face),
        }
    }

    /// Copy freshly-computed cell metrics into the manager's cached fields.
    const fn apply_cell_metrics(&mut self, metrics: CellMetrics) {
        self.cell_width = metrics.cell_width;
        self.cell_height = metrics.cell_height;
        self.ascent = metrics.ascent;
        self.descent = metrics.descent;
        self.underline_offset = metrics.underline_offset;
        self.strikeout_offset = metrics.strikeout_offset;
        self.stroke_size = metrics.stroke_size;
    }
}

// ---------------------------------------------------------------------------
//  Free functions
// ---------------------------------------------------------------------------

/// Load all four bundled `CaskaydiaCove` Nerd Font faces.
///
/// # Errors
///
/// Returns [`FontManagerError::BundledFontCorrupt`] if any bundled font data
/// fails to parse by swash.  This is a build-time invariant — the font files
/// are embedded via `include_bytes!` and should always be valid; a failure here
/// indicates a packaging error.
fn load_bundled_faces() -> Result<PrimaryFaces, FontManagerError> {
    let regular =
        LoadedFace::from_static(CASKAYDIA_REGULAR).ok_or(FontManagerError::BundledFontCorrupt {
            face: "CaskaydiaCove-Regular.ttf",
        })?;
    let bold =
        LoadedFace::from_static(CASKAYDIA_BOLD).ok_or(FontManagerError::BundledFontCorrupt {
            face: "CaskaydiaCove-Bold.ttf",
        })?;
    let italic =
        LoadedFace::from_static(CASKAYDIA_ITALIC).ok_or(FontManagerError::BundledFontCorrupt {
            face: "CaskaydiaCove-Italic.ttf",
        })?;
    let bold_italic = LoadedFace::from_static(CASKAYDIA_BOLD_ITALIC).ok_or(
        FontManagerError::BundledFontCorrupt {
            face: "CaskaydiaCove-BoldItalic.ttf",
        },
    )?;

    Ok(PrimaryFaces {
        regular,
        bold,
        italic,
        bold_italic,
    })
}

/// Attempt to load a user font by file path or system font name.
///
/// If the string is an existing file, loads it directly. Otherwise, searches
/// `fontdb` for a matching family name.
///
/// # Errors
///
/// Returns [`FontManagerError::ReparseFailed`] if a previously-validated font
/// buffer fails to re-parse.  `Ok(None)` means the font was not found and the
/// caller should fall back to the bundled default.
fn load_user_faces(
    path_or_name: &str,
    font_db: &Database,
) -> Result<Option<PrimaryFaces>, FontManagerError> {
    // Try file path first.
    let path = Path::new(path_or_name);
    if path.exists()
        && path.is_file()
        && let Ok(data) = std::fs::read(path)
    {
        return Ok(build_user_primary_from_data(data, path_or_name, font_db));
    }

    // Try system font name lookup.
    load_user_faces_by_name(path_or_name, font_db)
}

/// Build a `PrimaryFaces` from owned font data (the regular face).
///
/// Searches `fontdb` for bold, italic, and bold-italic variants of the same
/// family. Falls back to the regular face for missing variants.
fn build_user_primary_from_data(
    regular_data: Vec<u8>,
    _hint: &str,
    _font_db: &Database,
) -> Option<PrimaryFaces> {
    let regular = LoadedFace::from_owned(regular_data.clone(), 0)?;

    // For a file-path font, we only have one file. Use the same data for all
    // style variants. In the future this could search the same directory for
    // Bold/Italic/BoldItalic variants.
    let bold = LoadedFace::from_owned(regular_data.clone(), 0)?;
    let italic = LoadedFace::from_owned(regular_data.clone(), 0)?;
    let bold_italic = LoadedFace::from_owned(regular_data, 0)?;

    Some(PrimaryFaces {
        regular,
        bold,
        italic,
        bold_italic,
    })
}

/// Load a user font by family name from the system font database.
///
/// Searches for regular, bold, italic, and bold-italic variants. Falls back
/// to the regular face for missing variants.
///
/// # Errors
///
/// Returns [`FontManagerError::ReparseFailed`] if re-parsing the already-validated
/// regular face data fails when building a style fallback.  `Ok(None)` means the
/// family was not found in the system font database.
fn load_user_faces_by_name(
    name: &str,
    font_db: &Database,
) -> Result<Option<PrimaryFaces>, FontManagerError> {
    // Find the family in fontdb (case-insensitive substring match).
    let Some(regular_match) =
        find_system_font_data(font_db, name, fontdb::Weight::NORMAL, fontdb::Style::Normal)
    else {
        return Ok(None);
    };
    let Some(regular) = LoadedFace::from_owned(regular_match.data, regular_match.index) else {
        return Ok(None);
    };

    // Each style is loaded from the face the lookup matched: a family can be
    // a face at a non-zero index inside a font collection.
    let load_style = |weight, style| {
        find_system_font_data(font_db, name, weight, style)
            .and_then(|m| LoadedFace::from_owned(m.data, m.index))
    };

    // Try to find bold variant.
    let bold = load_style(fontdb::Weight::BOLD, fontdb::Style::Normal);

    // Try to find italic variant.
    let italic = load_style(fontdb::Weight::NORMAL, fontdb::Style::Italic);

    // Try to find bold-italic variant.
    let bold_italic = load_style(fontdb::Weight::BOLD, fontdb::Style::Italic);

    // Fall back to regular for missing variants (clone the data, keeping the
    // regular face's collection index).
    let regular_copy = |variant| {
        LoadedFace::from_owned(regular.data.as_bytes().to_vec(), regular.index)
            .ok_or(FontManagerError::ReparseFailed { variant })
    };
    let bold = match bold {
        Some(face) => face,
        None => regular_copy("bold")?,
    };
    let italic = match italic {
        Some(face) => face,
        None => regular_copy("italic")?,
    };
    let bold_italic = match bold_italic {
        Some(face) => face,
        None => regular_copy("bold-italic")?,
    };

    Ok(Some(PrimaryFaces {
        regular,
        bold,
        italic,
        bold_italic,
    }))
}

/// Remove all whitespace from a string (for fuzzy font name matching).
fn strip_whitespace(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Return `true` if an installed font `family` name refers to the same font as
/// the bundled default ([`BUNDLED_FONT_FAMILY`]).
///
/// Uses the same whitespace-stripped, case-insensitive comparison the font
/// lookup uses for naming variations (e.g. "Caskaydia Cove Nerd Font" vs
/// "`CaskaydiaCove` Nerd Font"), so a system copy of the bundled font is
/// recognised regardless of how fontconfig spells the family.
#[must_use]
pub fn family_matches_bundled(family: &str) -> bool {
    strip_whitespace(&family.to_lowercase())
        .eq_ignore_ascii_case(&strip_whitespace(&BUNDLED_FONT_FAMILY.to_lowercase()))
}

/// A font file found by family name, with the matched face's position in it.
struct SystemFontMatch {
    /// The whole font file.
    data: Vec<u8>,
    /// Index of the matched face within the file (non-zero only for a face in
    /// a font collection).
    index: usize,
}

/// Search the fontdb for a font matching a family name, weight, and style.
///
/// Matching strategy (in order):
/// 1. Exact case-insensitive match on any family name
/// 2. Case-insensitive substring match (font family contains the query)
/// 3. Whitespace-normalised match: strip all whitespace from both the query and
///    the font family name, then compare case-insensitively.  This handles
///    naming variations like "Caskaydia Cove Nerd Font" vs "`CaskaydiaCove` Nerd
///    Font" that fontconfig resolves via aliases but fontdb does not.
///
/// The result carries the matched face's index within its file, because a
/// family can be a non-zero face of a font collection.
fn find_system_font_data(
    font_db: &Database,
    name: &str,
    weight: fontdb::Weight,
    style: fontdb::Style,
) -> Option<SystemFontMatch> {
    let lower_name = name.to_lowercase();
    let stripped_name = strip_whitespace(&lower_name);

    for face in font_db.faces() {
        let family_match = face.families.iter().any(|fam| {
            // 1. Exact case-insensitive
            fam.0.eq_ignore_ascii_case(name)
                // 2. Substring (font family contains query)
                || fam.0.to_lowercase().contains(&lower_name)
                // 3. Whitespace-stripped case-insensitive
                || strip_whitespace(&fam.0).eq_ignore_ascii_case(&stripped_name)
        });

        if !family_match {
            continue;
        }

        // Check weight and style.
        let weight_match = (i32::from(face.weight.0) - i32::from(weight.0)).unsigned_abs() < 100;
        let style_match = face.style == style;

        if !weight_match || !style_match {
            continue;
        }

        // A face index that does not fit `usize` cannot be loaded; reading
        // face 0 in its place would load a different face, so skip it.
        if let fontdb::Source::File(path) = &face.source
            && let Ok(index) = usize::value_from(face.index)
            && let Ok(bytes) = std::fs::read(path)
        {
            return Some(SystemFontMatch { data: bytes, index });
        }
    }

    None
}

/// Suggest system font family names similar to the given query.
///
/// Returns up to 5 family names that share at least one word with the query.
/// Useful for diagnostic warnings when font lookup fails.
fn suggest_similar_families(query: &str, font_db: &Database) -> Vec<String> {
    let query_words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();

    let mut seen = std::collections::HashSet::new();
    let mut suggestions = Vec::new();

    for face in font_db.faces() {
        for (family_name, _) in &face.families {
            if seen.contains(family_name) {
                continue;
            }

            let family_lower = family_name.to_lowercase();
            let shares_word = query_words
                .iter()
                .any(|qw| family_lower.contains(qw.as_str()));

            if shares_word {
                seen.insert(family_name.clone());
                suggestions.push(family_name.clone());
                if suggestions.len() >= 5 {
                    return suggestions;
                }
            }
        }
    }

    suggestions
}

/// Resolve the emoji face used by the terminal grid.
///
/// The bundled Noto Color Emoji face is **always** used; system emoji fonts
/// are intentionally **not** consulted. Freminal previously tried to rank
/// installed system emoji fonts by name and by scanning their `cmap` for
/// emoji-block coverage, but a font's aggregate coverage count is not a
/// stable guarantee that it maps any *particular* codepoint the terminal
/// needs to render — a system font could win the ranking and then still
/// produce tofu for a codepoint it happens not to carry. Always
/// using the bundled face removes that host-dependent guessing entirely: the
/// set of codepoints that render correctly is fixed and known at build time,
/// regardless of what is or isn't installed on the system.
fn discover_emoji_face() -> Option<LoadedFace> {
    load_bundled_emoji_floor()
}

/// Load the bundled Noto Color Emoji floor face.
fn load_bundled_emoji_floor() -> Option<LoadedFace> {
    let bundled = LoadedFace::from_static(NOTO_COLOR_EMOJI);
    if bundled.is_some() {
        info!("Using bundled Noto Color Emoji");
    } else {
        warn!("Bundled Noto Color Emoji failed to load");
    }
    bundled
}

/// Read one font file in full.
///
/// Every font file the fallback search opens goes through here, so tests can
/// count the reads a lookup costs.
fn read_face_file(path: &Path) -> std::io::Result<Vec<u8>> {
    #[cfg(test)]
    tests::FACE_FILE_READS.with(|reads| reads.set(reads.get() + 1));
    std::fs::read(path)
}

/// Read and parse the face a coverage-index lookup named.
///
/// Failures are logged without the path and reported as `None`; the caller
/// treats them as "no face covers this codepoint".
fn load_system_face(locator: &FaceLocator) -> Option<SystemFace> {
    let index = usize::value_from(locator.index).ok()?;
    let face = read_face_file(&locator.path)
        .ok()
        .and_then(|bytes| LoadedFace::from_owned(bytes, index));
    if face.is_none() {
        tracing::debug!(
            face_index = locator.index,
            "indexed fallback face could not be loaded"
        );
    }
    Some(SystemFace {
        face: face?,
        locator: Some(locator.clone()),
    })
}

/// Search `fontdb` for any font containing the given codepoint.
///
/// This opens every file-backed face in turn until one covers the codepoint,
/// so it is the slow path used only while the coverage index is not ready.
/// It considers the same faces the coverage index does: those whose source is
/// a file, whether or not the database also holds a mapping of it.
fn find_system_face_for_char(font_db: &Database, c: char) -> Option<SystemFace> {
    for face in font_db.faces() {
        if let fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) = &face.source
            && let Ok(bytes) = read_face_file(path)
            && let Some(loaded) =
                LoadedFace::from_owned(bytes, usize::value_from(face.index).unwrap_or(0))
            && loaded.has_glyph(c)
        {
            return Some(SystemFace {
                face: loaded,
                locator: Some(FaceLocator {
                    path: Arc::from(path.as_path()),
                    index: face.index,
                }),
            });
        }
    }

    None
}

/// Read `usWinAscent` (u16 at byte offset 74) and `usWinDescent` (u16 at byte
/// offset 76) from a raw OS/2 table.  Returns `None` if the table is too short.
const fn read_os2_win_metrics(os2_data: &[u8]) -> Option<(u16, u16)> {
    // usWinAscent is at offset 74, usWinDescent at offset 76.
    // Each is a big-endian u16; the table must be at least 78 bytes.
    if os2_data.len() < 78 {
        return None;
    }
    let win_ascent = u16::from_be_bytes([os2_data[74], os2_data[75]]);
    let win_descent = u16::from_be_bytes([os2_data[76], os2_data[77]]);
    Some((win_ascent, win_descent))
}

/// Parse the font at collection `index` of `bytes` as a `harfrust::Font`.
///
/// `bytes` is shared, not copied: the font holds a second owner of the same
/// allocation. Returns `None` if the data holds no supported font at `index`.
fn harfrust_font(bytes: Arc<[u8]>, index: u32) -> Option<harfrust::Font> {
    let shared: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(bytes);
    harfrust::Font::new(harfrust::font::Blob::from(shared), index)
}

/// Convert a font size in typographic points to pixels-per-em (ppem).
///
/// The standard conversion is `ppem = pt × DPI / 72`.  On Linux and Windows
/// the reference DPI is 96 (CSS reference pixel), so `96 / 72 = 4/3`.
/// `pixels_per_point` (from egui) converts from logical pixels to physical
/// pixels for `HiDPI` displays.
///
/// This matches how `WezTerm`, Ghostty, and other terminals interpret font
/// size: a configured size of 12 pt on a 96 DPI display yields 16 ppem.
fn pt_to_ppem(font_size_pt: f32, pixels_per_point: f32) -> f32 {
    font_size_pt * (96.0 / 72.0) * pixels_per_point
}

/// Compute the pixel dimensions of a single terminal cell from a loaded font face.
///
/// `font_size_ppem` is in pixels-per-em — the value passed directly to
/// swash's `Metrics::scale()`. Callers must convert from typographic points
/// using [`pt_to_ppem`] before calling this function.
///
/// ## Cell width
///
/// The advance width of the ASCII character `'0'` at `font_size_ppem` is used
/// as the canonical cell width.  This avoids the inflated `max_width` that
/// Nerd Font variants carry (their icon/symbol glyphs are far wider than the
/// monospace text glyphs).  Fallback chain:
/// 1. `gm.advance_width(glyph_for_'0')`
/// 2. `metrics.average_width` (if `'0'` has no glyph or zero advance)
/// 3. `metrics.max_width` (last resort)
///
/// ## Cell height and baseline
///
/// Cell height is a *deliberate* line height (the tight `ascent + |descent|`
/// ink box scaled by the configured `font.line_height` factor, floored by the
/// font's own line-gap and — for Nerd Fonts only — the OS/2 `usWinAscent + usWinDescent`
/// box). The extra leading over the tight box is then split evenly above the
/// ascender line and below the descender line, so the space above the tallest
/// glyphs equals the space below the lowest ones. See [`compute_cell_layout`]
/// for the exact, independently unit-tested formula and the rationale for
/// abandoning the previous "cell height = ascent + descent" behaviour (which
/// had no leading to split, leaving ascenders flush against the top edge and
/// the glyphless descent band as empty space below — text biased upward).
fn compute_cell_metrics(
    face: &LoadedFace,
    font_size_ppem: f32,
    line_height: f32,
) -> Result<CellMetrics, FontManagerError> {
    use swash::{TableProvider, tag_from_bytes};

    let font_ref = face
        .as_font_ref()
        .ok_or(FontManagerError::FontRefUnavailable)?;

    let metrics = font_ref.metrics(&[]).scale(font_size_ppem);

    // Determine cell width from the advance width of a representative ASCII
    // glyph ('0').  For a true monospace font every glyph has the same advance,
    // but Nerd Font variants include wide icon/symbol glyphs that inflate
    // `metrics.max_width` far beyond the regular character advance.  Measuring
    // a concrete glyph gives us the correct monospace cell width.
    let glyph_id = font_ref.charmap().map('0');
    let cell_width = if glyph_id != 0 {
        let gm = font_ref.glyph_metrics(&[]).scale(font_size_ppem);
        let advance = gm.advance_width(glyph_id);
        if advance > 0.0 {
            advance.ceil().approx_as::<u32>().unwrap_or(1)
        } else {
            // Fallback: average_width > max_width
            let aw = metrics.average_width.ceil().approx_as::<u32>().unwrap_or(0);
            if aw > 0 {
                aw
            } else {
                metrics.max_width.ceil().approx_as::<u32>().unwrap_or(1)
            }
        }
    } else {
        // '0' not in font — use average_width as a reasonable default.
        let aw = metrics.average_width.ceil().approx_as::<u32>().unwrap_or(0);
        if aw > 0 {
            aw
        } else {
            metrics.max_width.ceil().approx_as::<u32>().unwrap_or(1)
        }
    };

    // --- Determine cell height and baseline placement ---
    //
    // See [`compute_cell_layout`] for the full geometry model. In short: a
    // deliberate line height (factor-scaled ink box, floored by the font's
    // line-gap), with the baseline placed so the *visible ink* (cap-height
    // above, descent below) is centred in the cell — anchored on real ink
    // extent rather than the arbitrary per-font padded ascent.
    let ascent = metrics.ascent;
    let descent = metrics.descent.abs();
    let leading = metrics.leading.max(0.0);

    // Win height from the OS/2 table (font design units → pixels).  This is
    // only actually applied as a height floor when `is_nerd_font` is true
    // (see `compute_cell_layout`), but it is cheap to compute unconditionally.
    let unscaled = font_ref.metrics(&[]);
    let upem_f = if unscaled.units_per_em != 0 {
        f32::from(unscaled.units_per_em)
    } else {
        1.0
    };
    let scale_fdu = font_size_ppem / upem_f;

    let os2_tag = tag_from_bytes(b"OS/2");
    let win_height = font_ref
        .table_by_tag(os2_tag)
        .and_then(read_os2_win_metrics)
        .map_or(0.0, |(wa, wd)| {
            f32::from(wa).mul_add(scale_fdu, f32::from(wd) * scale_fdu)
        });

    let is_nerd_font = has_powerline_glyphs(face);
    let layout = compute_cell_layout(
        ascent,
        descent,
        leading,
        win_height,
        is_nerd_font,
        line_height,
    );

    // Ensure non-zero dimensions.
    let cell_width = cell_width.max(1);
    let cell_height = layout.cell_height.max(1);

    Ok(CellMetrics {
        cell_width,
        cell_height,
        ascent: layout.baseline_offset,
        descent,
        underline_offset: metrics.underline_offset,
        strikeout_offset: metrics.strikeout_offset,
        stroke_size: metrics.stroke_size,
    })
}

/// Powerline core separator glyphs (right/left solid and angled triangles),
/// `U+E0B0`–`U+E0B3`.
///
/// This is the original Powerline patcher's Private-Use-Area range; Nerd
/// Fonts preserve these exact codepoints for backward compatibility with
/// Powerline-style shell prompts, so their presence is the single most
/// reliable signal that a font is Nerd-Font/Powerline-patched. Ordinary
/// (non-patched) fonts essentially never ship glyphs in this PUA range.
///
/// A wider probe set was considered — e.g. also requiring one of the
/// Nerd-Font-only icon glyphs such as `U+F001` (Font Awesome) or `U+E5FA`
/// (devicons) — but the core Powerline block alone is deliberately used as
/// the *sole* gate: it is stable across every Nerd Font patch level and
/// every partial "just the powerline glyphs" patch, whereas the icon PUA
/// ranges vary between Nerd Font versions and are absent from some
/// minimal powerline-only patches. Requiring icon coverage in addition to
/// the core block would produce false negatives on those minimal patches;
/// checking icons *instead of* the core block would be a weaker signal
/// (broader unrelated PUA squatting is more common in icon-only ranges).
const POWERLINE_CORE_GLYPHS: [char; 4] = ['\u{E0B0}', '\u{E0B1}', '\u{E0B2}', '\u{E0B3}'];

/// Returns `true` if `face` appears to be a Nerd Font / Powerline-patched
/// font, based on whether it contains **any** of the core Powerline separator
/// glyphs ([`POWERLINE_CORE_GLYPHS`]).
///
/// This gates whether the OS/2 `usWinAscent`/`usWinDescent` height floor is
/// applied in [`compute_cell_layout`]: that floor exists to give
/// Nerd Font box-drawing/icon glyphs enough vertical room, and applying it
/// to an ordinary font (which has no such glyphs, but may still carry
/// generous, unrelated win metrics) would inflate that font's row height
/// for no reason.
///
/// The gate is `any`, not `all`: some minimal Powerline patches ship only a
/// subset of the four core separators (e.g. just the two solid triangles,
/// omitting the angled variants, or vice-versa). Requiring *all four* would
/// misclassify such a font as non-Nerd and strip the win-metrics headroom
/// from the icon glyphs it *does* carry — clipping them. Any single core PUA
/// separator is already a decisive Nerd-Font signal (ordinary fonts do not
/// ship glyphs in this PUA range), so presence of any one is sufficient.
///
/// Note: the separators themselves (`U+E0B0`–`U+E0BF`) are now rendered
/// procedurally (see `crate::gui::box_drawing`), so this probe is used purely
/// as a *font-type signal* for the headroom decision — not because we depend
/// on the font's own separator glyphs.
fn has_powerline_glyphs(face: &LoadedFace) -> bool {
    POWERLINE_CORE_GLYPHS.iter().any(|&c| face.has_glyph(c))
}

/// Output of [`compute_cell_layout`]: the final integer cell height and the
/// baseline offset (distance in pixels from the top of the cell down to the
/// text baseline).
#[derive(Debug, Clone, Copy, PartialEq)]
struct CellLayout {
    cell_height: u32,
    baseline_offset: f32,
}

/// Decide the final cell height and the baseline offset from font metrics.
///
/// All inputs are pixel-scaled swash metrics (already absolute-valued where
/// noted). `leading` is the font's own line-gap. `win_height` is the OS/2
/// `usWinAscent + usWinDescent` sum; `is_nerd_font` gates whether it acts as a
/// height floor (see [`has_powerline_glyphs`]).
///
/// ## The problem this fixes
///
/// The previous behaviour set `cell_height = ceil(ascent + |descent|)` and
/// `baseline = ascent` (plus only the sub-pixel rounding slack, split evenly).
/// That split *was* symmetric on the ascent/descent box — but there was
/// essentially no leading to split, so the ascender line sat ~0.2px from the
/// top edge of the cell. Lines without descenders (e.g. a row of `l`s) then
/// looked cramped at the top with the whole (glyphless) descent band as empty
/// space below: text visibly biased upward and the rows uncomfortably tight.
///
/// ## The model
///
/// 1. **Line height.** The row pitch is the tight ink box `ascent + |descent|`
///    scaled by `line_height_factor` (the configured `font.line_height`,
///    clamped to at least 1.0), floored by the font's own `leading` and (for
///    Nerd Fonts only) the OS/2 `win_height`. This deliberate leading is the
///    breathing room the tight box lacked.
/// 2. **Baseline.** The extra leading (`cell_height - (ascent + |descent|)`) is
///    split evenly above the ascender line and below the descender line:
///    `baseline = (cell_height + ascent - |descent|) / 2`. The gap above the
///    tallest glyphs then equals the gap below the lowest ones, for any font.
/// 3. **Clip guards.** The baseline is clamped so the full ascent always fits
///    above it and the full descent below it (both hold with margin for the
///    symmetric split; the guards only bite on pathological metrics).
///
/// Block-drawing / box glyphs are unaffected by the taller cell: they are
/// rasterised *procedurally at the exact current cell size* (see
/// `emit_procedural_glyph` / `crate::gui::box_drawing`) and span the cell
/// rectangle exactly, so they tile seamlessly at any cell height. The old
/// "cell height must equal the font's block-glyph ink box" constraint no
/// longer applies now that block glyphs are procedural.
fn compute_cell_layout(
    ascent: f32,
    descent: f32,
    leading: f32,
    win_height: f32,
    is_nerd_font: bool,
    line_height_factor: f32,
) -> CellLayout {
    // Tight ink box (baseline-relative extent of the padded ascent/descent).
    let tight_box = ascent + descent;

    // Deliberate line height: factor-scaled tight box, floored by the font's
    // own line-gap and (Nerd-Font-only) the OS/2 win-metrics box.
    let factor_height = tight_box * line_height_factor.max(1.0);
    let gap_height = tight_box + leading.max(0.0);
    let mut target_height = factor_height.max(gap_height);
    if is_nerd_font {
        target_height = target_height.max(win_height);
    }

    let cell_height_f = target_height.ceil();
    let cell_height = cell_height_f.approx_as::<u32>().unwrap_or(1).max(1);

    // Centre the ascent/descent box within the (now taller) cell: the extra
    // leading is split evenly above the ascender line and below the descender
    // line, so the gap above the tallest glyphs equals the gap below the
    // lowest ones.
    //
    //   baseline = top_leading + ascent,  where top_leading = (H - (asc+desc))/2
    //            = (H + ascent - descent) / 2
    //
    // The previous behaviour computed the *same* even split, but the cell
    // height was pinned to `ceil(ascent + descent)` — so there was essentially
    // no leading to split, leaving ascenders ~0.2px from the top edge and the
    // (glyphless) descent band looking like empty space below. Adding the
    // deliberate line height above and splitting it evenly is what gives the
    // top and bottom breathing room the same size.
    let mut baseline_offset = (cell_height_f + ascent - descent) * 0.5;

    // Clamp so the full ascent always fits above the baseline (no top clip)
    // and the full descent fits below it. Both hold with room to spare for the
    // symmetric split above; the guards only matter for pathological metrics.
    if baseline_offset < ascent {
        baseline_offset = ascent;
    }
    if baseline_offset + descent > cell_height_f {
        baseline_offset = cell_height_f - descent;
    }

    CellLayout {
        cell_height,
        baseline_offset,
    }
}

/// Cell-geometry output of [`compute_cell_metrics`].
#[derive(Debug, Clone, Copy)]
struct CellMetrics {
    cell_width: u32,
    cell_height: u32,
    ascent: f32,
    descent: f32,
    underline_offset: f32,
    strikeout_offset: f32,
    stroke_size: f32,
}

// ---------------------------------------------------------------------------
//  Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::font_fallback_index::FallbackIndex;

    /// Reference line-height factor for the layout tests: mirrors the runtime
    /// default `FontConfig::default().line_height` (1.05). The real value is
    /// user-configurable via `config.font.line_height` and threaded into
    /// `compute_cell_layout`; these pure-function tests pin it explicitly.
    const LINE_HEIGHT_FACTOR: f32 = 1.05;

    /// Helper to create a default `FontManager` with bundled fonts.
    ///
    /// Uses `pixels_per_point = 1.0` (standard non-HiDPI).
    fn default_manager() -> FontManager {
        FontManager::with_font_database(&Config::default(), 1.0, Database::new()).unwrap()
    }

    /// The one test on the production constructor. Every other test builds its
    /// manager over an empty database, so this keeps `FontManager::new` and its
    /// scan of the installed system fonts exercised: with the default config
    /// (no `font.family`) the scan must not change the outcome, which is the
    /// bundled primary with real cell metrics.
    #[test]
    fn new_scans_the_system_fonts_and_builds_the_bundled_default() {
        let fm = FontManager::new(&Config::default(), 1.0).unwrap();
        assert!(fm.cell_width > 0, "cell width must be non-zero");
        assert!(fm.cell_height > 0, "cell height must be non-zero");
        assert!(
            fm.bundled_fallback.is_none(),
            "the bundled font is the primary, so there is no bundled fallback tier"
        );
        assert_eq!(fm.current_family, None, "no user family is active");
        assert!(fm.emoji_face.is_some(), "the bundled emoji face must load");
    }

    // --- Test 1: Bundled font loading produces non-zero metrics ---

    #[test]
    fn bundled_fonts_produce_nonzero_metrics() {
        let fm = default_manager();
        assert!(fm.cell_width > 0, "cell_width must be > 0");
        assert!(fm.cell_height > 0, "cell_height must be > 0");
        assert!(fm.ascent > 0.0, "ascent must be > 0");
        assert!(fm.descent > 0.0, "descent must be > 0 (absolute value)");
    }

    // --- Test 2: Cell size computation matches expected range for CaskaydiaCove ---

    #[test]
    fn cell_size_reasonable_for_caskaydia() {
        let fm = default_manager();
        // At 12pt, CaskaydiaCove Nerd Font produces a 10x19 px cell on the
        // reference machine. The asserted range stays deliberately wide
        // (5-20 wide, 10-30 tall) to tolerate per-platform metric/rounding
        // variation while still catching a grossly wrong cell size.
        assert!(
            fm.cell_width >= 5 && fm.cell_width <= 20,
            "cell_width {} out of expected range for 12pt CaskaydiaCove",
            fm.cell_width
        );
        assert!(
            fm.cell_height >= 10 && fm.cell_height <= 30,
            "cell_height {} out of expected range for 12pt CaskaydiaCove",
            fm.cell_height
        );
    }

    // --- Test 2b: Cell height accounts for OS/2 win metrics (powerline) ---
    //
    // CaskaydiaCove IS a Nerd Font (it has the core Powerline separator
    // glyphs — see `caskaydia_is_detected_as_nerd_font` below), so the
    // win-metrics height floor legitimately applies to it and this test
    // must still pass: gating that floor on
    // `has_powerline_glyphs` does not regress the one bundled font that
    // actually needs the extra headroom.

    #[test]
    fn cell_height_includes_win_metrics() {
        use swash::{FontRef, TableProvider, tag_from_bytes};

        // Load the bundled CaskaydiaCove font and compute the win-metric height
        // at the default font size.  The cell height from `FontManager` must
        // be at least as tall as this value.
        let font_ref = FontRef::from_index(CASKAYDIA_REGULAR, 0);
        assert!(font_ref.is_some(), "bundled CaskaydiaCove must parse");
        let font_ref = font_ref.unwrap();

        let config = Config::default();
        let font_size_pt = config.font.size;
        let font_size_ppem = pt_to_ppem(font_size_pt, 1.0);

        let unscaled = font_ref.metrics(&[]);
        let upem_f = if unscaled.units_per_em != 0 {
            f32::from(unscaled.units_per_em)
        } else {
            1.0
        };
        let scale_fdu = font_size_ppem / upem_f;

        let os2_tag = tag_from_bytes(b"OS/2");
        let os2_data = font_ref.table_by_tag(os2_tag);
        assert!(os2_data.is_some(), "CaskaydiaCove must have an OS/2 table");
        let os2_data = os2_data.unwrap();
        let win_metrics = read_os2_win_metrics(os2_data);
        assert!(win_metrics.is_some(), "OS/2 table must have win metrics");
        let (wa, wd) = win_metrics.unwrap();
        assert!(
            wa > 0 || wd > 0,
            "CaskaydiaCove must have non-zero win metrics"
        );

        let win_height_px = f32::from(wa).mul_add(scale_fdu, f32::from(wd) * scale_fdu);

        let fm = default_manager();
        #[allow(clippy::cast_precision_loss)]
        let cell_h_f = fm.cell_height as f32;
        assert!(
            cell_h_f >= win_height_px.floor(),
            "cell_height ({cell_h_f}) must be >= win_height ({win_height_px})"
        );
    }

    // --- Test 2c: CaskaydiaCove is detected as a Nerd/Powerline font ---

    #[test]
    fn caskaydia_is_detected_as_nerd_font() {
        let face = LoadedFace::from_static(CASKAYDIA_REGULAR)
            .expect("bundled CaskaydiaCove must load as a LoadedFace");
        assert!(
            has_powerline_glyphs(&face),
            "CaskaydiaCove Nerd Font must be detected via its core Powerline \
             separator glyphs (U+E0B0-U+E0B3)"
        );
    }

    // --- bundled Noto Color Emoji, always used ---

    #[test]
    fn bundled_noto_is_a_color_emoji_face() {
        let noto = LoadedFace::from_static(NOTO_COLOR_EMOJI)
            .expect("bundled Noto Color Emoji must load as a LoadedFace");
        assert!(
            noto.has_color_glyphs(),
            "Noto Color Emoji must be detected as a color font (CBDT/CBLC)"
        );
        // A real color-emoji font covers a large chunk of the emoji blocks.
        assert!(
            noto.emoji_coverage() > 500,
            "Noto emoji coverage unexpectedly low: {}",
            noto.emoji_coverage()
        );
    }

    #[test]
    fn caskaydia_is_rejected_by_the_color_gate() {
        // A text/Nerd font must be rejected as an emoji face by the color gate
        // even though it may map a handful of dingbats/symbols as monochrome
        // outlines (its emoji-block coverage is trivial).
        let cask = LoadedFace::from_static(CASKAYDIA_REGULAR).expect("bundled CaskaydiaCove loads");
        assert!(
            !cask.has_color_glyphs(),
            "a monochrome text font must not be treated as a color emoji font"
        );
        assert!(
            cask.emoji_coverage() < noto_coverage_floor(),
            "a text font's emoji-block coverage must be far below a real emoji font's"
        );
    }

    /// A conservative lower bound on the bundled Noto face's emoji coverage,
    /// used to contrast against non-emoji fonts.
    fn noto_coverage_floor() -> u32 {
        500
    }

    #[test]
    fn emoji_face_is_always_bundled_noto() {
        // `discover_emoji_face` takes no font database — it must always
        // resolve to the bundled color face, independent of what is (or
        // isn't) installed on the host.
        let face = discover_emoji_face().expect("bundled Noto Color Emoji must load");
        assert!(
            face.has_color_glyphs(),
            "the emoji face must always be the bundled color emoji face"
        );
    }

    #[test]
    fn discover_emoji_face_returns_bundled_color_face() {
        // Regression guard: the snowflake emoji (U+2744) must
        // resolve to a real glyph in the always-used bundled face, not tofu
        // from a ranked-but-incomplete system font.
        let face = discover_emoji_face().expect("bundled Noto Color Emoji must load");
        assert!(
            face.has_glyph('\u{2744}'),
            "bundled Noto Color Emoji must map U+2744 (snowflake) to a glyph"
        );
        assert_ne!(
            face.map_char('\u{2744}'),
            0,
            "U+2744 must not map to .notdef in the bundled face"
        );
        assert!(
            face.has_color_glyphs(),
            "the bundled emoji face must carry color glyph tables"
        );
    }

    #[test]
    fn default_manager_always_has_an_emoji_face() {
        // Regardless of the host, the manager must have a usable emoji face
        // (bundled floor) so emoji never resolve to tofu.
        let fm = default_manager();
        assert!(
            fm.emoji_face.is_some(),
            "FontManager must always have an emoji face (bundled Noto floor)"
        );
    }

    // --- Test 2d: `has_powerline_glyphs` accepts a *partial* core set ---
    //
    // Regression guard for the gating logic: a face carrying **any** of the
    // four core Powerline separators must be classified as a Nerd Font, so a
    // minimal/partial Powerline patch (e.g. only the two solid triangles) is
    // not stripped of its win-metrics headroom. We can't easily construct a
    // synthetic swash face with an arbitrary partial charmap in a unit test,
    // so the downstream height decision is exercised through
    // `compute_cell_layout`'s `is_nerd_font` parameter in the synthetic tests
    // below, which is exactly the boolean `has_powerline_glyphs` feeds into.

    // --- Test 2e: cell layout — synthetic, pure-function tests ---
    //
    // `compute_cell_layout` is the pure decision function factored out of
    // `compute_cell_metrics` so the height/baseline formula can be tested with
    // synthetic metric combinations, independent of any real font file.
    //
    // The invariants that matter most:
    //   (1) The ascent/descent box is centred in the (taller) cell: the gap
    //       above the ascender line equals the gap below the descender line.
    //   (2) A deliberate line height is applied (the tight box gets leading).
    //   (3) The full ascent/descent never clips.

    /// Cell height as `f32` for a computed layout.
    fn cell_h_f(layout: CellLayout) -> f32 {
        f32::from(u16::try_from(layout.cell_height).unwrap_or(u16::MAX))
    }

    /// Gap above the ascender line for a computed layout.
    fn gap_above_ascent(layout: CellLayout, ascent: f32) -> f32 {
        layout.baseline_offset - ascent
    }

    /// Gap below the descender line for a computed layout.
    fn gap_below_descent(layout: CellLayout, descent: f32) -> f32 {
        cell_h_f(layout) - layout.baseline_offset - descent
    }

    #[test]
    fn layout_centres_ascent_descent_box() {
        // Balanced-metric font (approximating CaskaydiaCove's typo metrics at
        // 14pt). The leading above the ascender must equal the leading below
        // the descender.
        let ascent = 17.32;
        let descent = 4.38;
        let layout = compute_cell_layout(ascent, descent, 0.0, 21.69, true, LINE_HEIGHT_FACTOR);
        let above = gap_above_ascent(layout, ascent);
        let below = gap_below_descent(layout, descent);
        assert!(
            above >= -0.001,
            "full ascent must fit (no top clip): {above}"
        );
        assert!(
            below >= -0.001,
            "full descent must fit (no bottom clip): {below}"
        );
        // Balanced within one pixel of integer-rounding slack.
        assert!(
            (above - below).abs() <= 1.0,
            "leading should be split evenly: above {above} vs below {below}"
        );
    }

    #[test]
    fn layout_centres_descent_heavy_font() {
        // Descent-heavy font (approximating Liberation Mono's hhea metrics at
        // 14pt: ascent 15.5, descent 5.6). Under the OLD behaviour the cell was
        // pinned to `ceil(ascent + descent)` with ~0.2px of leading, leaving
        // ascenders flush against the top. The new layout must give equal
        // breathing room above and below.
        let ascent = 15.54;
        let descent = 5.61;
        let layout = compute_cell_layout(ascent, descent, 0.0, 21.15, false, LINE_HEIGHT_FACTOR);
        let above = gap_above_ascent(layout, ascent);
        let below = gap_below_descent(layout, descent);
        assert!(
            above > 0.5,
            "there must be real breathing room above the ascender, got {above}"
        );
        assert!(
            (above - below).abs() <= 1.0,
            "leading should be split evenly: above {above} vs below {below}"
        );
    }

    #[test]
    fn layout_applies_line_height_factor() {
        // Cell height must exceed the tight `ascent + |descent|` ink box by
        // roughly the LINE_HEIGHT_FACTOR (the deliberate breathing room), not
        // sit exactly on the tight box as the previous behaviour did.
        let ascent = 12.0;
        let descent = 4.0;
        let tight = ascent + descent; // 16.0
        let layout = compute_cell_layout(ascent, descent, 0.0, 0.0, false, LINE_HEIGHT_FACTOR);
        assert!(
            cell_h_f(layout) >= (tight * LINE_HEIGHT_FACTOR).floor(),
            "cell height {} should reflect the line-height factor over tight box {tight}",
            cell_h_f(layout)
        );
    }

    #[test]
    fn layout_honours_font_leading_as_a_floor() {
        // A font asking for a large line-gap gets at least that much spacing,
        // even when it exceeds LINE_HEIGHT_FACTOR.
        let ascent = 12.0;
        let descent = 4.0;
        let big_leading = 20.0;
        let layout =
            compute_cell_layout(ascent, descent, big_leading, 0.0, false, LINE_HEIGHT_FACTOR);
        assert!(
            cell_h_f(layout) >= ascent + descent + big_leading - 1.0,
            "cell height {} should honour the font's own leading floor",
            cell_h_f(layout)
        );
    }

    #[test]
    fn layout_win_floor_only_applies_when_nerd_font() {
        // A large win_height acts as a height floor only for Nerd Fonts.
        let ascent = 6.0;
        let descent = 4.0;
        let win = 40.0;
        let non_nerd = compute_cell_layout(ascent, descent, 0.0, win, false, LINE_HEIGHT_FACTOR);
        let nerd = compute_cell_layout(ascent, descent, 0.0, win, true, LINE_HEIGHT_FACTOR);
        assert!(
            cell_h_f(non_nerd) < win,
            "non-Nerd faces must not be inflated by win_height"
        );
        assert!(
            cell_h_f(nerd) >= win,
            "Nerd faces must be floored to at least win_height"
        );
    }

    #[test]
    fn layout_never_produces_zero_height() {
        // Degenerate all-zero inputs must still floor to a 1px cell height.
        let layout = compute_cell_layout(0.0, 0.0, 0.0, 0.0, false, LINE_HEIGHT_FACTOR);
        assert_eq!(layout.cell_height, 1);
    }

    #[test]
    fn layout_larger_factor_adds_more_leading() {
        // A larger configured line-height factor must produce a taller cell
        // (more leading), and a factor below 1.0 is clamped to 1.0 (never
        // shrinks the cell below the tight ink box).
        let ascent = 12.0;
        let descent = 4.0;
        let tight = compute_cell_layout(ascent, descent, 0.0, 0.0, false, 1.0);
        let loose = compute_cell_layout(ascent, descent, 0.0, 0.0, false, 1.5);
        assert!(
            cell_h_f(loose) > cell_h_f(tight),
            "factor 1.5 (cell {}) must be taller than factor 1.0 (cell {})",
            cell_h_f(loose),
            cell_h_f(tight)
        );

        let clamped = compute_cell_layout(ascent, descent, 0.0, 0.0, false, 0.5);
        assert_eq!(
            clamped.cell_height, tight.cell_height,
            "a factor below 1.0 must be clamped to 1.0 (no sub-tight-box cell)"
        );
    }

    // --- Test 3: Fallback chain — ASCII resolves to primary ---

    #[test]
    fn ascii_resolves_to_primary() {
        let mut fm = default_manager();
        let style = GlyphStyle::new(false, false);
        let (face_id, gid) = fm.resolve_glyph('A', style);
        assert_eq!(face_id, FaceId::PrimaryRegular);
        assert_ne!(gid, 0, "ASCII 'A' should have a non-zero glyph ID");
    }

    // --- Test 4: Glyph cache — second call returns same result ---

    #[test]
    fn glyph_cache_returns_same_result() {
        let mut fm = default_manager();
        let style = GlyphStyle::new(false, false);
        let first = fm.resolve_glyph('X', style);
        let second = fm.resolve_glyph('X', style);
        assert_eq!(first, second, "Cached result must match initial resolution");
    }

    /// The `n`th distinct synthetic cache key: four styles over a run of supplementary-plane
    /// codepoints, every one a valid `char`.
    fn synthetic_glyph_key(n: usize) -> (char, GlyphStyle) {
        let style = GlyphStyle::new(n % 2 == 1, (n / 2) % 2 == 1);
        let offset = u32::try_from(n / 4).unwrap();
        (char::from_u32(0x2_0000 + offset).unwrap(), style)
    }

    #[test]
    fn glyph_cache_entry_fits_its_documented_size() {
        // GLYPH_CACHE_CAP's doc comment sizes the table from these numbers.
        assert_eq!(std::mem::size_of::<(char, GlyphStyle)>(), 8);
        assert_eq!(std::mem::size_of::<(FaceId, u16)>(), 24);
    }

    #[test]
    fn glyph_cache_is_bounded_and_clears_at_the_cap() {
        let mut fm = default_manager();
        let value = (FaceId::PrimaryRegular, 7);

        for n in 0..GLYPH_CACHE_CAP {
            fm.cache_resolved_glyph(synthetic_glyph_key(n), value);
        }
        assert_eq!(
            fm.glyph_cache.len(),
            GLYPH_CACHE_CAP,
            "the cache fills to the cap without clearing"
        );

        // One past the cap: the cache is cleared, then the new entry lands.
        let first_over = synthetic_glyph_key(GLYPH_CACHE_CAP);
        fm.cache_resolved_glyph(first_over, value);
        assert_eq!(
            fm.glyph_cache.len(),
            1,
            "the insert past the cap clears first"
        );
        assert!(fm.glyph_cache.contains_key(&first_over));
        assert!(
            !fm.glyph_cache.contains_key(&synthetic_glyph_key(0)),
            "an entry from before the clear is gone"
        );

        // Well past two further caps' worth: the length never exceeds the cap.
        for n in GLYPH_CACHE_CAP..(3 * GLYPH_CACHE_CAP) {
            fm.cache_resolved_glyph(synthetic_glyph_key(n), value);
            assert!(fm.glyph_cache.len() <= GLYPH_CACHE_CAP);
        }
    }

    #[test]
    fn glyph_lookups_resolve_correctly_after_the_cap_clears_the_cache() {
        let mut fm = default_manager();
        let style = GlyphStyle::new(false, false);
        let before = fm.resolve_glyph('A', style);

        for n in 0..(2 * GLYPH_CACHE_CAP) {
            fm.cache_resolved_glyph(synthetic_glyph_key(n), (FaceId::Emoji, 1));
        }
        assert!(
            !fm.glyph_cache.contains_key(&('A', style)),
            "the clear dropped the earlier resolution"
        );

        let after = fm.resolve_glyph('A', style);
        assert_eq!(after, before, "re-resolution gives the original answer");
        assert_eq!(after.0, FaceId::PrimaryRegular);
    }

    // --- Test 5: Bold style selects bold face ---

    #[test]
    fn bold_resolves_to_bold_face() {
        let mut fm = default_manager();
        let style = GlyphStyle::new(true, false);
        let (face_id, gid) = fm.resolve_glyph('B', style);
        assert_eq!(face_id, FaceId::PrimaryBold);
        assert_ne!(gid, 0);
    }

    // --- Test 6: Italic style selects italic face ---

    #[test]
    fn italic_resolves_to_italic_face() {
        let mut fm = default_manager();
        let style = GlyphStyle::new(false, true);
        let (face_id, gid) = fm.resolve_glyph('I', style);
        assert_eq!(face_id, FaceId::PrimaryItalic);
        assert_ne!(gid, 0);
    }

    // --- Test 7: Bold-italic style selects bold-italic face ---

    #[test]
    fn bold_italic_resolves_to_bold_italic_face() {
        let mut fm = default_manager();
        let style = GlyphStyle::new(true, true);
        let (face_id, gid) = fm.resolve_glyph('Z', style);
        assert_eq!(face_id, FaceId::PrimaryBoldItalic);
        assert_ne!(gid, 0);
    }

    // --- Test 8: Unknown codepoint resolves to tofu ---

    #[test]
    fn unknown_codepoint_resolves_to_primary_tofu() {
        let mut fm = default_manager();
        let style = GlyphStyle::new(false, false);
        // U+FFFFF is in a supplementary private use area, and the bundled faces
        // do not cover it. `default_manager()` has an empty font database and
        // an empty system index, so no system face can supply it either: the
        // fallback chain must end at the primary regular face's `.notdef`.
        // The `System` arm of the fallback is covered by the tests that build
        // a fixture database.
        let (face_id, gid) = fm.resolve_glyph('\u{FFFFF}', style);

        assert_eq!(
            (face_id, gid),
            (FaceId::PrimaryRegular, 0),
            "an uncovered codepoint must resolve to the primary face's .notdef"
        );
    }

    // --- Test 9: User font failure — graceful fallback to bundled ---

    #[test]
    fn user_font_failure_falls_back_to_bundled() {
        let mut config = Config::default();
        config.font.family = Some("/nonexistent/path/to/font.ttf".to_owned());
        let fm = FontManager::with_font_database(&config, 1.0, Database::new()).unwrap();

        // Should have fallen back to bundled CaskaydiaCove as primary.
        assert!(
            fm.bundled_fallback.is_none(),
            "No bundled fallback tier when bundled is primary"
        );
        assert!(fm.cell_width > 0);
        assert!(fm.cell_height > 0);
    }

    // --- Test 10: rebuild() with no changes returns NoChange ---

    #[test]
    fn rebuild_no_change() {
        let config = Config::default();
        let mut fm = FontManager::with_font_database(&config, 1.0, Database::new()).unwrap();
        let result = fm.rebuild(&config, 1.0).unwrap();
        assert_eq!(result, RebuildResult::NoChange);
    }

    // --- Test 11: rebuild() with size change ---

    #[test]
    fn rebuild_size_change() {
        let config = Config::default();
        let mut fm = FontManager::with_font_database(&config, 1.0, Database::new()).unwrap();

        // Pre-populate the glyph cache.
        let style = GlyphStyle::new(false, false);
        let _ = fm.resolve_glyph('A', style);
        assert!(!fm.glyph_cache.is_empty(), "cache should have an entry");

        let old_width = fm.cell_width;
        let old_height = fm.cell_height;

        let mut new_config = config;
        new_config.font.size = 24.0;
        let result = fm.rebuild(&new_config, 1.0).unwrap();

        assert_eq!(result, RebuildResult::SizeChanged);
        assert!(fm.glyph_cache.is_empty(), "cache should be cleared");

        // Cell size should differ at a very different font size.
        // (24pt vs 12pt should roughly double the cell dimensions.)
        assert_ne!(
            (fm.cell_width, fm.cell_height),
            (old_width, old_height),
            "cell size should change with font size"
        );
    }

    // --- Test 12: rebuild() with family change to invalid font ---

    #[test]
    fn rebuild_family_change_with_invalid_font() {
        let config = Config::default();
        let mut fm = FontManager::with_font_database(&config, 1.0, Database::new()).unwrap();

        let mut new_config = config;
        new_config.font.family = Some("/nonexistent/font.ttf".to_owned());
        let result = fm.rebuild(&new_config, 1.0).unwrap();

        // The requested font fails to load, so the effective family stays as
        // bundled CaskaydiaCove (None → None).  No observable change.
        assert_eq!(result, RebuildResult::NoChange);
        // Should have gracefully fallen back to bundled.
        assert!(fm.cell_width > 0);
    }

    // --- Test 13: GlyphStyle::from_format ---

    #[test]
    fn glyph_style_from_format() {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Italic);
        let style = GlyphStyle::from_format(&FontWeight::Bold, flags);
        assert!(style.bold);
        assert!(style.italic);

        let style = GlyphStyle::from_format(&FontWeight::Normal, FontDecorationFlags::empty());
        assert!(!style.bold);
        assert!(!style.italic);
    }

    // --- Test 14: cached harfrust shaper construction ---

    #[test]
    fn build_cached_shaper_creation() {
        let fm = default_manager();
        let cached = fm.build_cached_shaper(FaceId::PrimaryRegular);
        assert!(
            cached.is_some(),
            "Should be able to build a cached harfrust shaper from primary regular"
        );
    }

    /// Shape `text` through an uncached harfrust reference built directly from
    /// the face bytes, with a guessed buffer and no plan, and flatten the
    /// result like [`shape_flat`].
    fn shape_reference_flat(
        fm: &FontManager,
        face_id: FaceId,
        text: &str,
        ligatures: LigatureShaping,
    ) -> Vec<(u32, u32, i32, i32, i32, i32)> {
        let bytes = fm.face_data(face_id).expect("face must be loaded");
        let index = u32::value_from(fm.face_index(face_id).expect("face must be loaded"))
            .expect("face index must fit in u32");
        let font = harfrust::Font::new(bytes.to_vec(), index).expect("face must parse");
        let shaper_font = harfrust::ShaperFont::new(&font);
        let mut buffer = harfrust::Buffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        harfrust::shape(
            &shaper_font,
            &mut buffer,
            harfrust::ShapeOptions::new().features(ligatures.features()),
        )
        .expect("reference shape must succeed");
        flatten_glyph_buffer(&buffer)
    }

    /// Flatten a shaped buffer to
    /// `(glyph_id, cluster, x_advance, y_advance, x_offset, y_offset)` tuples.
    fn flatten_glyph_buffer(output: &harfrust::Buffer) -> Vec<(u32, u32, i32, i32, i32, i32)> {
        output
            .glyph_infos()
            .iter()
            .zip(output.glyph_positions())
            .map(|(info, pos)| {
                (
                    info.glyph_id,
                    info.cluster,
                    pos.x_advance,
                    pos.y_advance,
                    pos.x_offset,
                    pos.y_offset,
                )
            })
            .collect()
    }

    /// `shape_cached` builds and guesses the buffer itself, so a right-to-left
    /// run (non-default direction, plan key differs from LTR) must shape
    /// without tripping harfrust's plan-construction / plan-match asserts and
    /// must equal an uncached reference built with `guess_segment_properties`.
    /// Hebrew is absent from the bundled face, so it shapes to `.notdef`
    /// (one glyph per character). This test exercises the RTL
    /// direction / plan-key path only; real shaping output across scripts is
    /// pinned by `golden_extended_bundled_shaping_matches_rustybuzz`.
    #[test]
    fn shape_cached_handles_rtl_direction_without_panicking() {
        let fm = default_manager();
        let text = "\u{05D0}\u{05D1}";

        let cached = fm
            .shape_cached(FaceId::PrimaryRegular, LigatureShaping::Disabled, text)
            .expect("RTL text must shape");
        assert_eq!(
            cached.glyph_infos().len(),
            2,
            "two characters must shape to two glyphs"
        );
        assert_eq!(
            flatten_glyph_buffer(&cached),
            shape_reference_flat(&fm, FaceId::PrimaryRegular, text, LigatureShaping::Disabled),
            "cached output must equal the uncached reference"
        );
    }

    #[test]
    fn shape_cached_handles_empty_text() {
        let fm = default_manager();
        let output = fm
            .shape_cached(FaceId::PrimaryRegular, LigatureShaping::Disabled, "")
            .expect("empty text must still shape on a loaded face");
        assert_eq!(output.glyph_infos().len(), 0);
    }

    /// Shape `text` on `PrimaryRegular` and flatten the result to
    /// `(glyph_id, cluster, x_advance, y_advance, x_offset, y_offset)` tuples.
    fn shape_flat(
        fm: &FontManager,
        text: &str,
        ligatures: LigatureShaping,
    ) -> Vec<(u32, u32, i32, i32, i32, i32)> {
        let output = fm
            .shape_cached(FaceId::PrimaryRegular, ligatures, text)
            .expect("the bundled regular face must shape");
        flatten_glyph_buffer(&output)
    }

    /// The plan cache is keyed on the ligature mode, so whichever mode shapes
    /// first on a given manager must not decide the plan used by the other.
    #[test]
    fn plan_cache_ligature_modes_do_not_contaminate_each_other() {
        let enabled_first = default_manager();
        let enabled_a = shape_flat(&enabled_first, "->", LigatureShaping::Enabled);
        let disabled_a = shape_flat(&enabled_first, "->", LigatureShaping::Disabled);

        let disabled_first = default_manager();
        let disabled_b = shape_flat(&disabled_first, "->", LigatureShaping::Disabled);
        let enabled_b = shape_flat(&disabled_first, "->", LigatureShaping::Enabled);

        assert_eq!(
            disabled_a, disabled_b,
            "Disabled output must not depend on which mode shaped first"
        );
        assert_eq!(
            enabled_a, enabled_b,
            "Enabled output must not depend on which mode shaped first"
        );

        let ids = |v: &[(u32, u32, i32, i32, i32, i32)]| v.iter().map(|g| g.0).collect::<Vec<_>>();
        assert_ne!(
            ids(&disabled_a),
            ids(&enabled_a),
            "the bundled face ligates `->`, so the two modes must shape differently"
        );

        // With ligatures off, each character shapes to its own cmap glyph; the
        // expected ids come from the face itself rather than being hard-coded.
        let charmap = enabled_first
            .swash_font_ref(FaceId::PrimaryRegular)
            .expect("the bundled regular face must be loaded")
            .charmap();
        assert_eq!(
            ids(&disabled_a),
            [u32::from(charmap.map('-')), u32::from(charmap.map('>'))],
            "Disabled must shape `->` to the per-character cmap glyphs"
        );
    }

    // --- shape_cached reuses the Font + ShapePlan caches ---

    #[test]
    fn shape_cached_reuses_shaper_and_plan_across_calls() {
        let fm = default_manager();

        let first = fm.shape_cached(FaceId::PrimaryRegular, LigatureShaping::Disabled, "AB");
        assert!(first.is_some(), "first shape_cached call should succeed");
        assert_eq!(
            fm.shaper_cache_len(),
            1,
            "shaper cache should have one entry after the first call"
        );
        assert_eq!(
            fm.plan_cache_len(),
            1,
            "plan cache should have one entry after the first call"
        );

        let second = fm.shape_cached(FaceId::PrimaryRegular, LigatureShaping::Disabled, "CD");
        assert!(second.is_some(), "second shape_cached call should succeed");
        assert_eq!(
            fm.shaper_cache_len(),
            1,
            "shaper cache must not grow on a cache hit for the same face"
        );
        assert_eq!(
            fm.plan_cache_len(),
            1,
            "plan cache must not grow on a cache hit for the same \
             (face, ligatures, script, direction) combination"
        );
    }

    #[test]
    fn shape_cached_misses_on_face_change() {
        let fm = default_manager();

        let _ = fm.shape_cached(FaceId::PrimaryRegular, LigatureShaping::Disabled, "A");

        let _ = fm.shape_cached(FaceId::PrimaryBold, LigatureShaping::Disabled, "B");

        assert_eq!(
            fm.shaper_cache_len(),
            2,
            "a different FaceId must populate a separate shaper-cache entry"
        );
        assert_eq!(
            fm.plan_cache_len(),
            2,
            "a different FaceId must populate a separate plan-cache entry"
        );
    }

    #[test]
    fn rebuild_clears_shaper_and_plan_caches() {
        let config = Config::default();
        let mut fm = FontManager::with_font_database(&config, 1.0, Database::new()).unwrap();

        let _ = fm.shape_cached(FaceId::PrimaryRegular, LigatureShaping::Disabled, "A");
        assert_eq!(fm.shaper_cache_len(), 1);
        assert_eq!(fm.plan_cache_len(), 1);

        let mut new_config = config;
        new_config.font.size = 24.0;
        let _ = fm.rebuild(&new_config, 1.0).unwrap();

        assert_eq!(
            fm.shaper_cache_len(),
            0,
            "shaper cache must be cleared by rebuild()"
        );
        assert_eq!(
            fm.plan_cache_len(),
            0,
            "plan cache must be cleared by rebuild()"
        );
    }

    /// The cached units per em is the face's own value, on the first read
    /// (computed) and on every later one (cached), and an unloaded face has none.
    #[test]
    fn cached_units_per_em_equals_the_faces() {
        let fm = default_manager();
        for face_id in [
            FaceId::PrimaryRegular,
            FaceId::PrimaryBold,
            FaceId::PrimaryItalic,
            FaceId::PrimaryBoldItalic,
        ] {
            let direct = fm
                .swash_font_ref(face_id)
                .map(|font_ref| font_ref.metrics(&[]).units_per_em)
                .filter(|&upem| upem != 0);
            assert!(direct.is_some(), "{face_id:?} reports units per em");
            assert!(!fm.units_per_em_cache.borrow().contains_key(&face_id));
            assert_eq!(fm.units_per_em(face_id), direct, "{face_id:?}: computed");
            assert_eq!(
                fm.units_per_em_cache.borrow().get(&face_id).copied(),
                direct,
                "{face_id:?}: stored"
            );
            assert_eq!(fm.units_per_em(face_id), direct, "{face_id:?}: cached");
        }
        assert_eq!(fm.units_per_em(FaceId::System(usize::MAX)), None);
        assert!(
            !fm.units_per_em_cache
                .borrow()
                .contains_key(&FaceId::System(usize::MAX)),
            "an unanswered query is not stored"
        );
    }

    /// A face that was not loaded when first asked about is not remembered as
    /// having no units per em: once it exists the answer follows it.
    #[test]
    fn units_per_em_of_a_face_loaded_later_is_not_shadowed_by_an_earlier_miss() {
        let mut fm = default_manager();
        let style = GlyphStyle::new(false, false);
        let next = FaceId::System(0);
        assert_eq!(fm.units_per_em(next), None);

        let face = fm
            .register_test_face(
                include_bytes!("../../tests/data/fonts/NotoSansThai/NotoSansThai-Subset.ttf"),
                &['\u{0E01}'],
                style,
            )
            .unwrap();
        assert_eq!(face, next);
        assert_eq!(fm.units_per_em(face), Some(1000));
    }

    /// `rebuild` drops cached units per em, and a size change evicts only the
    /// `System(_)` entries, like the shaper cache.
    #[test]
    fn units_per_em_cache_is_invalidated_with_the_shaper_cache() {
        let config = Config::default();
        let mut fm = FontManager::with_font_database(&config, 1.0, Database::new()).unwrap();
        let _ = fm.units_per_em(FaceId::PrimaryRegular);
        fm.units_per_em_cache
            .borrow_mut()
            .insert(FaceId::System(0), 1);
        assert_eq!(fm.units_per_em_cache.borrow().len(), 2);

        let _ = fm.set_font_size(fm.font_size_pt() + 4.0).unwrap();
        assert_eq!(
            fm.units_per_em_cache.borrow().len(),
            2,
            "a size change keeps every face's value: units per em is size-independent"
        );

        let mut new_config = config;
        new_config.font.size = 24.0;
        let _ = fm.rebuild(&new_config, 1.0).unwrap();
        assert!(
            fm.units_per_em_cache.borrow().is_empty(),
            "rebuild must clear the cache"
        );
    }

    /// Primary, bundled and emoji faces keep their cached shaper and plan
    /// across a size/DPI change: their bytes are untouched and shaping is
    /// size-independent (positions are in font units).
    #[test]
    fn set_font_size_keeps_non_system_shaping_caches() {
        let mut fm = default_manager();

        let before = shape_flat(&fm, "->", LigatureShaping::Enabled);
        assert_eq!(fm.shaper_cache_len(), 1);
        assert_eq!(fm.plan_cache_len(), 1);

        let _ = fm.set_font_size(fm.font_size_pt() + 4.0).unwrap();

        assert_eq!(
            fm.shaper_cache_len(),
            1,
            "set_font_size() must keep the PrimaryRegular shaper entry"
        );
        assert_eq!(
            fm.plan_cache_len(),
            1,
            "set_font_size() must keep the PrimaryRegular plan entry"
        );
        assert_eq!(
            shape_flat(&fm, "->", LigatureShaping::Enabled),
            before,
            "re-shaping the primary face after set_font_size() must be unchanged"
        );
    }

    /// Primary, bundled and emoji faces keep their cached shaper and plan
    /// across a size/DPI change: their bytes are untouched and shaping is
    /// size-independent (positions are in font units).
    #[test]
    fn update_ppp_changed_keeps_non_system_shaping_caches() {
        let mut fm = default_manager();

        let before = shape_flat(&fm, "->", LigatureShaping::Enabled);
        assert_eq!(fm.shaper_cache_len(), 1);
        assert_eq!(fm.plan_cache_len(), 1);

        let _ = fm.update_pixels_per_point(2.0).unwrap();

        assert_eq!(
            fm.shaper_cache_len(),
            1,
            "update_pixels_per_point() must keep the PrimaryRegular shaper entry"
        );
        assert_eq!(
            fm.plan_cache_len(),
            1,
            "update_pixels_per_point() must keep the PrimaryRegular plan entry"
        );
        assert_eq!(
            shape_flat(&fm, "->", LigatureShaping::Enabled),
            before,
            "re-shaping the primary face after update_pixels_per_point() must be unchanged"
        );
    }

    /// Seed the caches with a `FaceId::System(0)` entry alongside the real
    /// `PrimaryRegular` ones. The `System(0)` shaper entry is a cached failure
    /// and the plan is borrowed from the primary shaper: both are only cache
    /// values here, the point is which keys survive.
    fn seed_system_face_shaping_caches(fm: &FontManager) {
        let _ = shape_flat(fm, "->", LigatureShaping::Disabled);
        assert_eq!(fm.shaper_cache_len(), 1);
        assert_eq!(fm.plan_cache_len(), 1);

        let plan = {
            let loaded = fm
                .loaded_face(FaceId::PrimaryRegular)
                .expect("primary regular must be loaded");
            let font = harfrust_font(loaded.arc_bytes(), 0).expect("face must parse");
            Arc::new(harfrust::ShapePlan::new(
                &font,
                harfrust::Direction::LeftToRight,
                Some(harfrust::Script::LATIN),
                None,
                LigatureShaping::Disabled.features(),
            ))
        };
        fm.shaper_cache.borrow_mut().insert(FaceId::System(0), None);
        fm.plan_cache.borrow_mut().insert(
            (
                FaceId::System(0),
                LigatureShaping::Disabled,
                Some(harfrust::Script::LATIN),
                harfrust::Direction::LeftToRight,
            ),
            plan,
        );
        assert_eq!(fm.shaper_cache_len(), 2);
        assert_eq!(fm.plan_cache_len(), 2);
    }

    /// Assert that both the `System(0)` and the `PrimaryRegular` cache entries
    /// survived.
    fn assert_system_shaping_caches_kept(fm: &FontManager, what: &str) {
        assert_eq!(fm.shaper_cache_len(), 2, "{what}: shaper cache size");
        assert!(
            fm.shaper_cache.borrow().contains_key(&FaceId::System(0)),
            "{what}: System(0) shaper entry must remain"
        );
        assert_eq!(fm.plan_cache_len(), 2, "{what}: plan cache size");
        assert!(
            fm.plan_cache
                .borrow()
                .keys()
                .any(|(face_id, ..)| *face_id == FaceId::System(0)),
            "{what}: System(0) plan entry must remain"
        );
    }

    /// A size or DPI change keeps `system_faces`, so a `FaceId::System(idx)`
    /// still names the same bytes and its shaping data stays valid.
    #[test]
    fn size_and_dpi_changes_keep_system_face_shaping_caches() {
        let mut sized = default_manager();
        seed_system_face_shaping_caches(&sized);
        let _ = sized.set_font_size(sized.font_size_pt() + 4.0).unwrap();
        assert_system_shaping_caches_kept(&sized, "set_font_size()");

        let mut scaled = default_manager();
        seed_system_face_shaping_caches(&scaled);
        let _ = scaled.update_pixels_per_point(2.0).unwrap();
        assert_system_shaping_caches_kept(&scaled, "update_pixels_per_point()");
    }

    /// Discovering a system fallback face reads installed font files from
    /// disk, and which face covers a codepoint does not depend on size. A size
    /// or DPI change must keep the discovered faces, the codepoint-to-face
    /// cache and the resolved glyphs, and drop only the size-dependent
    /// fallback cell metrics.
    fn assert_fallback_discovery_kept_after(change: impl FnOnce(&mut FontManager), what: &str) {
        let mut fm = default_manager();
        let style = GlyphStyle::new(false, false);
        let face_id = fm
            .register_test_face(CASKAYDIA_BOLD, &['a'], style)
            .expect("bundled bold loads");
        fm.system_fallback_cache.insert('a', Some(0));
        let resolved = *fm.glyph_cache.get(&('a', style)).expect("glyph registered");
        fm.fallback_metrics_cache.borrow_mut().insert(face_id, None);

        change(&mut fm);

        assert_eq!(
            fm.system_faces.len(),
            1,
            "{what}: system faces must be kept"
        );
        assert_eq!(
            fm.system_fallback_cache.get(&'a'),
            Some(&Some(0)),
            "{what}: codepoint-to-face cache must be kept"
        );
        assert_eq!(
            fm.glyph_cache.get(&('a', style)),
            Some(&resolved),
            "{what}: resolved glyph must be kept"
        );
        assert_eq!(
            fm.try_system_fallback('a').map(|(id, _)| id),
            Some(face_id),
            "{what}: the codepoint must resolve from the cache, without a new search"
        );
        assert!(
            fm.fallback_metrics_cache.borrow().is_empty(),
            "{what}: fallback cell metrics are size-dependent and must be dropped"
        );
    }

    #[test]
    fn size_and_dpi_changes_keep_discovered_fallback_faces() {
        assert_fallback_discovery_kept_after(
            |fm| {
                let _ = fm.set_font_size(fm.font_size_pt() + 4.0).unwrap();
            },
            "set_font_size()",
        );
        assert_fallback_discovery_kept_after(
            |fm| {
                let _ = fm.update_pixels_per_point(2.0).unwrap();
            },
            "update_pixels_per_point()",
        );
    }

    // --- System fallback discovery: coverage index versus the file walk ---

    thread_local! {
        /// Font files opened by [`read_face_file`] on this thread.
        pub(super) static FACE_FILE_READS: std::cell::Cell<usize> =
            const { std::cell::Cell::new(0) };
    }

    fn face_file_reads() -> usize {
        FACE_FILE_READS.with(std::cell::Cell::get)
    }

    static THAI: &[u8] =
        include_bytes!("../../tests/data/fonts/NotoSansThai/NotoSansThai-Subset.ttf");
    static HEBREW: &[u8] =
        include_bytes!("../../tests/data/fonts/NotoSansHebrew/NotoSansHebrew-Subset.ttf");

    /// A temp directory holding a Hebrew face then a Thai face (in that
    /// database order) and a database loaded from those files.
    struct FallbackFixture {
        /// Keeps the directory alive for the fixture's lifetime.
        _dir: tempfile::TempDir,
        db: Database,
        thai: std::path::PathBuf,
    }

    fn fallback_fixture() -> FallbackFixture {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let hebrew = dir.path().join("hebrew.ttf");
        let thai = dir.path().join("thai.ttf");
        std::fs::write(&hebrew, HEBREW).unwrap();
        std::fs::write(&thai, THAI).unwrap();
        let mut db = Database::new();
        db.load_font_file(&hebrew).unwrap();
        db.load_font_file(&thai).unwrap();
        FallbackFixture {
            _dir: dir,
            db,
            thai,
        }
    }

    /// Pack single-font files into one font collection (`ttcf`, version 1.0).
    ///
    /// Each font's bytes are appended unchanged at a 4-byte-aligned offset and
    /// the offsets in its table directory (which are absolute from the start of
    /// the file) are shifted by that base, so every embedded font keeps
    /// resolving its own tables. Fonts are numbered in the order given.
    fn build_collection(fonts: &[&[u8]]) -> Vec<u8> {
        let be32 = |bytes: &[u8], at: usize| -> u32 {
            u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
        };
        let header_len = 12 + 4 * fonts.len();
        let mut out = Vec::new();
        out.extend_from_slice(b"ttcf");
        out.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
        out.extend_from_slice(&u32::try_from(fonts.len()).unwrap().to_be_bytes());
        out.resize(header_len, 0);

        for (slot, font) in fonts.iter().enumerate() {
            while out.len() % 4 != 0 {
                out.push(0);
            }
            let base = out.len();
            let at = 12 + 4 * slot;
            out[at..at + 4].copy_from_slice(&u32::try_from(base).unwrap().to_be_bytes());
            out.extend_from_slice(font);

            let table_count = usize::from(u16::from_be_bytes([font[4], font[5]]));
            for record in 0..table_count {
                // Record layout: tag, checksum, offset, length (4 bytes each).
                let offset_at = 12 + 16 * record + 8;
                let shifted = be32(font, offset_at) + u32::try_from(base).unwrap();
                out[base + offset_at..base + offset_at + 4].copy_from_slice(&shifted.to_be_bytes());
            }
        }
        out
    }

    /// Selecting a family that is a non-zero face of a font collection must
    /// load that face, not face 0 of the file (a different family) — in every
    /// style slot, including the ones filled by cloning the regular face.
    #[test]
    fn user_family_in_a_collection_loads_its_own_face() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("pair.ttc");
        std::fs::write(&path, build_collection(&[HEBREW, THAI])).unwrap();
        let mut db = Database::new();
        db.load_font_file(&path).unwrap();

        let family_of = |data: &[u8]| -> String {
            let font = swash::FontRef::from_index(data, 0).unwrap();
            font.localized_strings()
                .find_by_id(swash::StringId::Family, None)
                .unwrap()
                .to_string()
        };
        let hebrew_family = family_of(HEBREW);
        let thai_family = family_of(THAI);
        assert_ne!(hebrew_family, thai_family);

        let faces = load_user_faces_by_name(&thai_family, &db)
            .unwrap()
            .expect("the collection's second family must be found");
        for (label, face) in [
            ("regular", &faces.regular),
            ("bold", &faces.bold),
            ("italic", &faces.italic),
            ("bold-italic", &faces.bold_italic),
        ] {
            assert_eq!(face.index, 1, "{label} face must keep the collection index");
            let font = face.as_font_ref().unwrap();
            let family = font
                .localized_strings()
                .find_by_id(swash::StringId::Family, None)
                .unwrap()
                .to_string();
            assert_eq!(family, thai_family, "{label} face must be the Thai face");
        }

        let hebrew = load_user_faces_by_name(&hebrew_family, &db)
            .unwrap()
            .expect("the collection's first family must be found");
        assert_eq!(hebrew.regular.index, 0);
    }

    /// A styled lookup (not the regular-face clone) of a family that is a
    /// non-zero face of a collection must also load from that face.
    ///
    /// The test collection holds one face per family, so a bold entry for the
    /// Thai family is registered by hand: the same collection file, the same
    /// face index, but a bold weight. Only the bold lookup can match it.
    #[test]
    fn styled_lookup_in_a_collection_keeps_the_face_index() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("pair.ttc");
        std::fs::write(&path, build_collection(&[HEBREW, THAI])).unwrap();
        let mut db = Database::new();
        db.load_font_file(&path).unwrap();

        let thai_info = db
            .faces()
            .find(|face| face.index == 1)
            .expect("the collection's second face must be registered")
            .clone();
        let thai_family = thai_info.families[0].0.clone();
        let bold_info = fontdb::FaceInfo {
            weight: fontdb::Weight::BOLD,
            style: fontdb::Style::Normal,
            ..thai_info
        };
        db.push_face_info(bold_info);

        let faces = load_user_faces_by_name(&thai_family, &db)
            .unwrap()
            .expect("the collection's second family must be found");
        assert_eq!(faces.regular.index, 1);
        assert_eq!(
            faces.bold.index, 1,
            "the styled lookup must load the matched face, not face 0"
        );
        let family = faces
            .bold
            .as_font_ref()
            .unwrap()
            .localized_strings()
            .find_by_id(swash::StringId::Family, None)
            .unwrap()
            .to_string();
        assert_eq!(family, thai_family, "the bold face must be the Thai face");
    }

    /// The first two codepoints in the Thai block that the Thai face maps.
    fn thai_codepoints() -> [char; 2] {
        let font = swash::FontRef::from_index(THAI, 0).unwrap();
        let charmap = font.charmap();
        let mut covered = ('\u{0E00}'..='\u{0E7F}').filter(|&c| charmap.map(c) != 0);
        [covered.next().unwrap(), covered.next().unwrap()]
    }

    /// A manager whose primary and emoji faces cover none of `codepoints`
    /// (so the system fallback is the only place they can resolve), reading
    /// from the fixture's database, with `handle` installed as its index.
    fn fallback_manager(
        fixture: &FallbackFixture,
        handle: FallbackIndexHandle,
        codepoints: &[char],
    ) -> FontManager {
        let mut fm = default_manager();
        fm.replace_font_database_for_bench(fixture.db.clone());
        fm.set_fallback_index(handle);
        for &c in codepoints {
            assert!(!fm.primary.regular.has_glyph(c), "primary covers {c:?}");
            assert!(
                !fm.emoji_face.as_ref().is_some_and(|e| e.has_glyph(c)),
                "emoji face covers {c:?}"
            );
        }
        FACE_FILE_READS.with(|reads| reads.set(0));
        fm
    }

    fn ready_handle(fixture: &FallbackFixture) -> FallbackIndexHandle {
        FallbackIndexHandle::ready(FallbackIndex::build(&fixture.db))
    }

    #[test]
    fn ready_index_reads_no_file_for_an_uncovered_codepoint() {
        let fixture = fallback_fixture();
        let mut fm = fallback_manager(&fixture, ready_handle(&fixture), &['\u{FFFFF}']);

        assert_eq!(fm.try_system_fallback('\u{FFFFF}'), None);

        assert_eq!(face_file_reads(), 0, "an index miss must not open a font");
        assert_eq!(fm.system_fallback_cache.get(&'\u{FFFFF}'), Some(&None));
        assert!(fm.system_faces.is_empty());
    }

    #[test]
    fn ready_index_loads_exactly_the_one_covering_face() {
        let fixture = fallback_fixture();
        let [first, second] = thai_codepoints();
        let mut fm = fallback_manager(&fixture, ready_handle(&fixture), &[first, second]);

        let (face_id, gid) = fm.try_system_fallback(first).expect("Thai face covers it");
        assert_eq!(face_id, FaceId::System(0));
        assert_ne!(gid, 0);
        assert_eq!(
            face_file_reads(),
            1,
            "only the covering file is read, not the Hebrew face before it"
        );
        let locator = fm.system_faces[0].locator.as_ref().expect("locator kept");
        assert_eq!(&*locator.path, fixture.thai.as_path());
        assert_eq!(locator.index, 0);

        let (second_id, _) = fm.try_system_fallback(second).expect("same face covers it");
        assert_eq!(second_id, FaceId::System(0));
        assert_eq!(face_file_reads(), 1, "a loaded face is reused, not re-read");
        assert_eq!(fm.system_faces.len(), 1);
    }

    #[test]
    fn unreadable_indexed_face_is_a_cached_miss_and_never_falls_back_to_the_walk() {
        let fixture = fallback_fixture();
        let [thai_cp, _] = thai_codepoints();
        let mut fm = fallback_manager(&fixture, ready_handle(&fixture), &[thai_cp]);
        std::fs::remove_file(&fixture.thai).unwrap();

        assert_eq!(fm.try_system_fallback(thai_cp), None);

        assert_eq!(
            face_file_reads(),
            1,
            "only the indexed file is tried; the walk would also open the Hebrew face"
        );
        assert_eq!(fm.system_fallback_cache.get(&thai_cp), Some(&None));
        assert!(fm.system_faces.is_empty());
    }

    #[test]
    fn without_an_index_the_walk_finds_the_face_and_records_its_locator() {
        let fixture = fallback_fixture();
        let [thai_cp, _] = thai_codepoints();
        let mut fm = fallback_manager(&fixture, FallbackIndexHandle::empty(), &[thai_cp]);

        let (face_id, gid) = fm.try_system_fallback(thai_cp).expect("walk finds Thai");
        assert_eq!(face_id, FaceId::System(0));
        assert_ne!(gid, 0);
        assert_eq!(face_file_reads(), 2, "the walk opens Hebrew, then Thai");
        let locator = fm.system_faces[0].locator.as_ref().expect("locator kept");
        assert_eq!(&*locator.path, fixture.thai.as_path());
        assert_eq!(locator.index, 0);

        FACE_FILE_READS.with(|reads| reads.set(0));
        assert_eq!(fm.try_system_fallback('\u{FFFFF}'), None);
        assert_eq!(
            face_file_reads(),
            2,
            "the walk re-reads every file-backed face, loaded or not"
        );
    }

    #[test]
    fn indexed_face_that_is_already_loaded_is_not_read_again() {
        let fixture = fallback_fixture();
        let [thai_cp, _] = thai_codepoints();
        let mut fm = fallback_manager(&fixture, ready_handle(&fixture), &[thai_cp]);
        // A face already loaded for the Thai file whose bytes do not map the
        // codepoint, as if the file had been replaced since it was loaded.
        let stale = LoadedFace::from_static(CASKAYDIA_REGULAR).unwrap();
        fm.system_faces.push(SystemFace {
            face: stale,
            locator: Some(FaceLocator {
                path: Arc::from(fixture.thai.as_path()),
                index: 0,
            }),
        });

        assert_eq!(fm.try_system_fallback(thai_cp), None);
        assert_eq!(face_file_reads(), 0, "the loaded face must not be re-read");
        assert_eq!(fm.system_faces.len(), 1);
    }

    #[test]
    fn walk_then_index_agree_on_the_face_and_a_loaded_face_is_reused() {
        let fixture = fallback_fixture();
        let [first, second] = thai_codepoints();
        let mut fm = fallback_manager(&fixture, FallbackIndexHandle::empty(), &[first, second]);

        fm.try_system_fallback(first).expect("the walk finds Thai");
        let walked = fm.system_faces[0].locator.clone().expect("locator kept");

        // The index finishes building mid-session.
        let handle = ready_handle(&fixture);
        let index = handle.get().expect("ready handle holds an index");
        fm.set_fallback_index(handle);
        assert_eq!(
            index.lookup(first),
            Some(&walked),
            "the walk and the index must name the same face"
        );

        FACE_FILE_READS.with(|reads| reads.set(0));
        let (face_id, _) = fm
            .try_system_fallback(second)
            .expect("the Thai face covers it");
        assert_eq!(face_id, FaceId::System(0));
        assert_eq!(face_file_reads(), 0, "the face the walk loaded is reused");
        assert_eq!(fm.system_faces.len(), 1);
    }

    #[test]
    fn the_walk_also_considers_faces_the_database_holds_a_mapping_of() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let thai = dir.path().join("thai.ttf");
        std::fs::write(&thai, THAI).unwrap();
        let mut db = Database::new();
        db.load_font_source(fontdb::Source::SharedFile(
            thai.clone(),
            Arc::new(THAI.to_vec()),
        ));
        let [thai_cp, _] = thai_codepoints();
        let mut fm = default_manager();
        fm.replace_font_database_for_bench(db);
        fm.set_fallback_index(FallbackIndexHandle::empty());

        let (face_id, gid) = fm.try_system_fallback(thai_cp).expect("walk finds Thai");
        assert_eq!(face_id, FaceId::System(0));
        assert_ne!(gid, 0);
        let locator = fm.system_faces[0].locator.as_ref().expect("locator kept");
        assert_eq!(&*locator.path, thai.as_path());
    }

    #[test]
    fn system_fallback_cache_is_cleared_at_its_cap_and_keeps_system_faces() {
        let fixture = fallback_fixture();
        let [thai_cp, _] = thai_codepoints();
        let mut fm = fallback_manager(&fixture, ready_handle(&fixture), &[thai_cp]);
        fm.try_system_fallback(thai_cp)
            .expect("Thai face covers it");
        assert_eq!(fm.system_faces.len(), 1);

        // Distinct codepoints from CJK Extension B, which neither face maps.
        let uncovered = |n: u32| char::from_u32(0x2_0000 + n).unwrap();
        for n in 0..u32::try_from(SYSTEM_FALLBACK_CACHE_CAP - 1).unwrap() {
            assert_eq!(fm.try_system_fallback(uncovered(n)), None);
        }
        assert_eq!(fm.system_fallback_cache.len(), SYSTEM_FALLBACK_CACHE_CAP);

        let overflow = uncovered(u32::try_from(SYSTEM_FALLBACK_CACHE_CAP).unwrap());
        assert_eq!(fm.try_system_fallback(overflow), None);
        assert_eq!(
            fm.system_fallback_cache.len(),
            1,
            "the full cache is cleared, then holds only the new entry"
        );
        assert_eq!(fm.system_faces.len(), 1, "discovered faces must be kept");

        // The face a cleared entry named is found again without a new read.
        let reads = face_file_reads();
        assert_eq!(
            fm.try_system_fallback(thai_cp).map(|(id, _)| id),
            Some(FaceId::System(0))
        );
        assert_eq!(face_file_reads(), reads);
    }

    // --- Test 15: swash FontRef creation ---

    #[test]
    fn swash_font_ref_creation() {
        let fm = default_manager();
        let font_ref = fm.swash_font_ref(FaceId::PrimaryRegular);
        assert!(
            font_ref.is_some(),
            "Should be able to create a swash FontRef from primary regular"
        );
    }

    // --- Test 16: rebuild() font_changed() predicate ---

    #[test]
    fn rebuild_result_font_changed_predicate() {
        assert!(!RebuildResult::NoChange.font_changed());
        assert!(RebuildResult::SizeChanged.font_changed());
        assert!(RebuildResult::FamilyChanged.font_changed());
    }

    // --- Test 17: Cell size scales with font size ---

    #[test]
    fn cell_size_scales_with_font_size() {
        let mut config_small = Config::default();
        config_small.font.size = 8.0;
        let fm_small =
            FontManager::with_font_database(&config_small, 1.0, Database::new()).unwrap();

        let mut config_large = Config::default();
        config_large.font.size = 32.0;
        let fm_large =
            FontManager::with_font_database(&config_large, 1.0, Database::new()).unwrap();

        assert!(
            fm_large.cell_width > fm_small.cell_width,
            "Larger font size should produce larger cell width"
        );
        assert!(
            fm_large.cell_height > fm_small.cell_height,
            "Larger font size should produce larger cell height"
        );
    }

    #[test]
    fn strip_whitespace_removes_all_whitespace() {
        assert_eq!(
            strip_whitespace("Caskaydia Cove Nerd Font"),
            "CaskaydiaCoveNerdFont"
        );
        assert_eq!(
            strip_whitespace("CaskaydiaCove Nerd Font"),
            "CaskaydiaCoveNerdFont"
        );
        assert_eq!(strip_whitespace("  A  B  "), "AB");
        assert_eq!(strip_whitespace("NoSpaces"), "NoSpaces");
        assert_eq!(strip_whitespace(""), "");
    }

    #[test]
    fn strip_whitespace_matching_detects_nerd_font_variants() {
        // Simulates the matching logic: user queries "Caskaydia Cove Nerd Font",
        // font family is "CaskaydiaCove Nerd Font". Whitespace-stripped comparison
        // should match.
        let query = "Caskaydia Cove Nerd Font";
        let family = "CaskaydiaCove Nerd Font";

        let stripped_query = strip_whitespace(&query.to_lowercase());
        let stripped_family = strip_whitespace(family);

        assert!(
            stripped_family.eq_ignore_ascii_case(&stripped_query),
            "Whitespace-stripped comparison should match: '{stripped_family}' vs '{stripped_query}'"
        );
    }

    #[test]
    fn family_matches_bundled_recognises_naming_variants() {
        // Exact and spacing/case variants of the bundled family all match.
        assert!(family_matches_bundled(BUNDLED_FONT_FAMILY));
        assert!(family_matches_bundled("CaskaydiaCove Nerd Font"));
        assert!(family_matches_bundled("Caskaydia Cove Nerd Font"));
        assert!(family_matches_bundled("caskaydiacove nerd font"));
        assert!(family_matches_bundled("CaskaydiaCoveNerdFont"));

        // Unrelated fonts do not match.
        assert!(!family_matches_bundled("Fira Code"));
        assert!(!family_matches_bundled("Cascadia Code"));
        assert!(!family_matches_bundled("Caskaydia Mono Nerd Font"));
        assert!(!family_matches_bundled(""));
    }

    // --- Test: update_pixels_per_point returns false when unchanged ---

    #[test]
    fn update_ppp_unchanged_returns_false() {
        let mut fm = default_manager();
        // The manager was created with ppp = 1.0; updating with the same
        // value must be a no-op.
        assert!(
            !fm.update_pixels_per_point(1.0).unwrap(),
            "Same pixels_per_point should return false"
        );
    }

    // --- Test: update_pixels_per_point returns true and updates metrics ---

    #[test]
    fn update_ppp_changed_updates_cell_size() {
        let mut fm = default_manager();
        let old_w = fm.cell_width;
        let old_h = fm.cell_height;

        // Switching to 2.0 (simulating a HiDPI monitor) must return true
        // and produce different cell metrics.
        assert!(
            fm.update_pixels_per_point(2.0).unwrap(),
            "Different pixels_per_point should return true"
        );
        assert_ne!(
            (fm.cell_width, fm.cell_height),
            (old_w, old_h),
            "Cell size must change after DPI scale change"
        );
        // At 2x DPI the ppem doubles, so cell size should roughly double.
        assert!(
            fm.cell_width > old_w,
            "Cell width should increase at higher DPI"
        );
        assert!(
            fm.cell_height > old_h,
            "Cell height should increase at higher DPI"
        );
    }

    // --- Test: update_pixels_per_point clears glyph cache ---

    #[test]
    fn update_ppp_changed_keeps_glyph_cache() {
        let mut fm = default_manager();

        let style = GlyphStyle::new(false, false);
        let resolved = fm.resolve_glyph('A', style);
        assert!(!fm.glyph_cache.is_empty(), "cache should be populated");

        let _ = fm.update_pixels_per_point(2.0).unwrap();
        assert_eq!(
            fm.glyph_cache.get(&('A', style)),
            Some(&resolved),
            "a glyph's face and id do not depend on DPI, so the cache is kept"
        );
    }

    // --- Test: enumerate_monospace_families returns sorted, deduplicated list ---

    /// Add to `db` a monospaced face of family `name`, copied from `template`
    /// (a real, loaded face) so it has real font data behind it.
    fn push_monospace_face(
        db: &mut Database,
        template: &fontdb::FaceInfo,
        name: &str,
        weight: fontdb::Weight,
    ) {
        let mut face = template.clone();
        face.families = vec![(name.to_owned(), fontdb::Language::English_UnitedStates)];
        face.weight = weight;
        face.monospaced = true;
        db.push_face_info(face);
    }

    /// The database the family-enumeration tests share. The bundled and test
    /// fonts fontdb flags as monospaced are few: only Noto Color Emoji is
    /// (`CaskaydiaCove` and the Noto Sans subsets are not), so the other
    /// monospace families are copies of a loaded face with a new name.
    /// Everything is inserted out of order, with a duplicated family and
    /// several faces that fontdb does not flag as monospaced and that must be
    /// filtered out.
    fn enumeration_db() -> Database {
        let mut db = Database::new();
        db.load_font_data(include_bytes!("../../../res/NotoColorEmoji.ttf").to_vec());
        db.load_font_data(
            include_bytes!("../../tests/data/fonts/NotoSansHebrew/NotoSansHebrew-Subset.ttf")
                .to_vec(),
        );
        let template = db
            .faces()
            .find(|face| !face.monospaced)
            .cloned()
            .expect("a loaded face that is not monospaced");
        push_monospace_face(&mut db, &template, "Zebra Mono", fontdb::Weight::NORMAL);
        push_monospace_face(&mut db, &template, "Aardvark Mono", fontdb::Weight::NORMAL);
        // The same family again, as its bold face.
        push_monospace_face(&mut db, &template, "Zebra Mono", fontdb::Weight::BOLD);
        // Faces fontdb does not flag as monospaced, one with two family names.
        db.load_font_data(CASKAYDIA_REGULAR.to_vec());
        db.load_font_data(CASKAYDIA_BOLD.to_vec());
        db
    }

    static NOTO_SANS: &[u8] = include_bytes!("../../tests/data/fonts/NotoSans/NotoSans-Subset.ttf");

    /// A fallback-index handle, ready, built from font files written to a
    /// temporary directory (the index only records file-backed faces).
    fn ready_index_over(fonts: &[(&str, &[u8])]) -> FallbackIndexHandle {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let mut files_db = Database::new();
        for (name, bytes) in fonts {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            files_db.load_font_file(&path).unwrap();
        }
        FallbackIndexHandle::ready(FallbackIndex::build(&files_db))
    }

    #[test]
    fn enumerate_monospace_families_returns_sorted_deduplicated_list() {
        let mut fm =
            FontManager::with_font_database(&Config::default(), 1.0, enumeration_db()).unwrap();
        // No index has been published: only fontdb's flag decides.
        fm.set_fallback_index(FallbackIndexHandle::empty());

        assert_eq!(
            fm.enumerate_monospace_families(),
            vec![
                "Aardvark Mono".to_owned(),
                "Noto Color Emoji".to_owned(),
                "Zebra Mono".to_owned(),
            ]
        );
    }

    /// Once the index is ready, a family whose ASCII advances are uniform is
    /// listed although fontdb does not flag it, and only once however many
    /// faces it has; a proportional family the index also saw stays out.
    #[test]
    fn enumerate_monospace_families_lists_uniform_ascii_family_once_index_is_ready() {
        let mut db = enumeration_db();
        db.load_font_data(NOTO_SANS.to_vec());
        let mut fm = FontManager::with_font_database(&Config::default(), 1.0, db).unwrap();
        fm.set_fallback_index(ready_index_over(&[
            ("caskaydia.ttf", CASKAYDIA_REGULAR),
            ("noto-sans.ttf", NOTO_SANS),
        ]));

        let families = fm.enumerate_monospace_families();

        assert_eq!(
            families,
            vec![
                "Aardvark Mono".to_owned(),
                // The family's two names (both faces carry both), each once.
                "CaskaydiaCove NF".to_owned(),
                "CaskaydiaCove Nerd Font".to_owned(),
                "Noto Color Emoji".to_owned(),
                "Zebra Mono".to_owned(),
            ]
        );
    }

    /// A ready index lists only the families it recorded: readiness alone does
    /// not make every non-flagged family in the database appear.
    #[test]
    fn enumerate_monospace_families_ignores_family_absent_from_ready_index() {
        let mut fm =
            FontManager::with_font_database(&Config::default(), 1.0, enumeration_db()).unwrap();
        fm.set_fallback_index(ready_index_over(&[("noto-sans.ttf", NOTO_SANS)]));

        assert_eq!(
            fm.enumerate_monospace_families(),
            vec![
                "Aardvark Mono".to_owned(),
                "Noto Color Emoji".to_owned(),
                "Zebra Mono".to_owned(),
            ]
        );
    }

    // --- Tests: set_font_size ---

    #[test]
    fn set_font_size_changes_metrics() {
        let mut fm = default_manager();
        let old_w = fm.cell_width;
        let old_h = fm.cell_height;
        let old_pt = fm.font_size_pt();

        // Increase by 8pt — should produce larger cells.
        let changed = fm.set_font_size(old_pt + 8.0).unwrap();
        assert!(
            changed,
            "set_font_size should return true when size differs"
        );
        assert!(
            fm.cell_width > old_w,
            "cell width should increase with larger font"
        );
        assert!(
            fm.cell_height > old_h,
            "cell height should increase with larger font"
        );
        assert!(
            (fm.font_size_pt() - (old_pt + 8.0)).abs() < f32::EPSILON,
            "font_size_pt should reflect the new size"
        );
    }

    // --- Tests: cell_size_at ---

    /// The cell size a fresh manager reports after switching to `size_pt`.
    /// Built on an empty font database: the default config never reads it,
    /// and scanning the host's fonts would make this slow and host-dependent.
    fn cell_size_after_switching(config: &Config, ppp: f32, size_pt: f32) -> (u32, u32) {
        let mut fm = FontManager::with_font_database(config, ppp, Database::new()).unwrap();
        fm.set_font_size(size_pt).unwrap();
        fm.cell_size()
    }

    #[test]
    fn cell_size_at_equals_the_cell_size_after_switching_to_that_size() {
        let mut config = Config::default();
        for (ppp, line_height) in [(1.0, 1.05), (1.5, 1.05), (2.0, 1.4), (1.25, 0.9)] {
            config.font.line_height = line_height;
            let fm = FontManager::with_font_database(&config, ppp, Database::new()).unwrap();
            for size_pt in [6.0, 9.5, 12.0, 14.0, 18.0, 27.5, 48.0] {
                assert_eq!(
                    fm.cell_size_at(size_pt).unwrap(),
                    cell_size_after_switching(&config, ppp, size_pt),
                    "size {size_pt}pt at ppp {ppp}, line height {line_height}"
                );
            }
        }
    }

    #[test]
    fn cell_size_at_does_not_switch_the_manager_or_touch_its_caches() {
        let mut fm = default_manager();
        let style = GlyphStyle::new(false, false);
        fm.resolve_glyph('A', style);
        let before = (fm.cell_size(), fm.font_size_pt(), fm.ascent());

        let other = fm.cell_size_at(fm.font_size_pt() + 10.0).unwrap();

        assert_ne!(other, before.0, "the other size measures differently");
        assert_eq!((fm.cell_size(), fm.font_size_pt(), fm.ascent()), before);
        assert!(
            !fm.glyph_cache.is_empty(),
            "the glyph cache is left as it was"
        );
    }

    #[test]
    fn cell_size_at_the_current_size_is_the_current_cell_size() {
        let mut fm = default_manager();
        fm.set_font_size(21.0).unwrap();
        assert_eq!(fm.cell_size_at(21.0).unwrap(), fm.cell_size());
        assert_eq!(
            fm.cell_size_at(21.0 + f32::EPSILON).unwrap(),
            fm.cell_size()
        );
    }

    #[test]
    fn cell_size_at_follows_a_display_scale_change() {
        let mut fm = default_manager();
        let at_one = fm.cell_size_at(20.0).unwrap();

        fm.update_pixels_per_point(2.0).unwrap();

        let at_two = fm.cell_size_at(20.0).unwrap();
        assert_ne!(
            at_one, at_two,
            "a remembered size must not outlive the scale"
        );
        assert_eq!(
            at_two,
            cell_size_after_switching(&Config::default(), 2.0, 20.0)
        );
    }

    #[test]
    fn cell_size_at_follows_a_line_height_change() {
        let mut fm = default_manager();
        let tight = fm.cell_size_at(20.0).unwrap();

        let mut config = Config::default();
        config.font.line_height = 1.6;
        fm.rebuild(&config, 1.0).unwrap();

        let loose = fm.cell_size_at(20.0).unwrap();
        assert!(loose.1 > tight.1, "a taller line height gives taller cells");
        assert_eq!(loose, cell_size_after_switching(&config, 1.0, 20.0));
    }

    #[test]
    fn cell_size_at_survives_a_size_switch() {
        let mut fm = default_manager();
        let at_twenty = fm.cell_size_at(20.0).unwrap();

        fm.set_font_size(30.0).unwrap();

        assert_eq!(fm.cell_size_at(20.0).unwrap(), at_twenty);
        assert_eq!(fm.cell_size_at(30.0).unwrap(), fm.cell_size());
    }

    #[test]
    fn cell_size_at_remembers_a_bounded_number_of_sizes() {
        let fm = default_manager();
        for step in 0..(CELL_SIZE_CACHE_LIMIT * 3) {
            let size = 8.0 + u16::try_from(step).map(f32::from).unwrap();
            fm.cell_size_at(size).unwrap();
            assert!(fm.cell_size_cache.borrow().len() <= CELL_SIZE_CACHE_LIMIT);
        }
    }

    #[test]
    fn set_font_size_same_size_returns_false() {
        let mut fm = default_manager();
        let current = fm.font_size_pt();
        let changed = fm.set_font_size(current).unwrap();
        assert!(
            !changed,
            "set_font_size should return false when size is unchanged"
        );
    }

    #[test]
    fn set_font_size_keeps_glyph_cache() {
        let mut fm = default_manager();
        let style = GlyphStyle::new(false, false);
        let resolved = fm.resolve_glyph('A', style);
        assert!(!fm.glyph_cache.is_empty(), "cache should be populated");

        let _ = fm.set_font_size(fm.font_size_pt() + 4.0).unwrap();
        assert_eq!(
            fm.glyph_cache.get(&('A', style)),
            Some(&resolved),
            "a glyph's face and id do not depend on size, so the cache is kept"
        );
    }
}
