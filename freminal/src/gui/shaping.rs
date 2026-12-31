// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Run segmentation and text shaping via `harfrust`.
//!
//! Splits visible terminal content into [`TextRun`] spans based on format changes
//! and font-face boundaries, then shapes each run to produce glyph IDs and advances.
//! Results are cached per-line for incremental updates.

use std::hash::{BuildHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use rustc_hash::FxHasher;

use conv2::{ConvUtil, ValueFrom};

use freminal_common::buffer_states::{
    cluster_table::ClusterLookup,
    fonts::{BlinkState, Concealment, FontDecorationFlags, FontWeight},
    format_tag::FormatTag,
    multicell_span::MulticellSpan,
    tchar::TChar,
    text_attributes::TextAttributes,
    text_sizing::TextSizing,
    unicode_cells::{CodepointWidth, codepoint_width},
    unicode_placeholder::is_placeholder,
};
use freminal_terminal_emulator::LineWidth;

use super::font_manager::{FaceId, FontManager, GlyphStyle};
use super::ligature_shaping::LigatureShaping;

mod block_runs;
mod placement;
mod row_keys;
mod visible_content;

pub use block_runs::{BlockPlacement, ShapedBlock, fit_shrink, scale_factor, scaled_size_px};
use block_runs::{LineCells, segment_line_with_blocks, shaped_block_run};
use placement::{
    GlyphScratch, GlyphTemplate, ShaperOutput, TemplateGlyph, build_shaped_glyphs,
    build_shaped_run_from_template, build_tofu_glyphs,
};
pub use row_keys::VisibleRowKeys;
use row_keys::{LineKey, hash_block_shapes};
pub use visible_content::VisibleContent;

// ---------------------------------------------------------------------------
//  Public types
// ---------------------------------------------------------------------------

/// A contiguous span of characters that share the same format and font face,
/// suitable for a single `harfrust` shape call.
#[derive(Debug, Clone)]
pub struct TextRun {
    /// Column index of the first character in this run (within a single line).
    pub col_start: usize,
    /// Number of terminal columns covered by characters in this run.
    ///
    /// For wide characters (CJK) a single character counts as 2 columns.
    pub col_count: usize,
    /// The `FaceId` that all characters in this run resolved to.
    pub face_id: FaceId,
    /// Style (bold/italic) for this run.
    pub style: GlyphStyle,
    /// The font weight from the format tag.
    pub font_weight: FontWeight,
    /// Font decorations (underline, strikethrough, etc.) from the format tag.
    pub font_decorations: FontDecorationFlags,
    /// Foreground color index (as-is from the `FormatTag`).
    pub colors: freminal_common::buffer_states::cursor::StateColors,
    /// URL associated with this run, if any.
    pub url: Option<Arc<freminal_common::buffer_states::url::Url>>,
    /// The UTF-8 text content of this run, concatenated: every code point of
    /// every cell, so a cell holding a base and its combining marks
    /// contributes all of them.
    pub text: String,
    /// Per-code-point column widths. A cell's stored width (1 for normal, 2
    /// for wide) is carried by the cell's first code point; every further
    /// code point of the same cell has width 0. The widths therefore sum to
    /// the run's column count.
    pub char_widths: Vec<usize>,
    /// Blink state for all characters in this run.
    pub blink: BlinkState,
    /// Whether the text of this run is hidden (SGR 8).
    pub concealment: Concealment,
    /// Set when this run is one row's slice of a text sizing block: the
    /// block's text as one run, with its sizing. `None` for ordinary text.
    pub block: Option<BlockPlacement>,
}

/// The output of shaping a single [`TextRun`].
///
/// Contains glyph IDs, x-advances, y-offsets, and cluster→character mapping
/// produced by `harfrust`.
#[derive(Debug, Clone)]
pub struct ShapedGlyph {
    /// Glyph ID in the font.
    pub glyph_id: u16,
    /// X position of this glyph in pixels. A cell's leading glyph is snapped
    /// to the cell grid; a further glyph of the same cell (a combining mark
    /// or vowel sign) sits at the cell's origin plus the font's own
    /// positioning of it.
    pub x_px: f32,
    /// Y offset in pixels, positive upward (zero except for a further glyph
    /// of a cell, such as a mark the font raises over its base).
    pub y_offset: f32,
    /// The `FaceId` for rasterisation.
    pub face_id: FaceId,
    /// Whether this is a color glyph (emoji).
    pub is_color: bool,
    /// Number of terminal columns this glyph advances (1 or 2 for a cell's
    /// leading glyph, more for a ligature across cells). A further glyph of
    /// the same cell advances 0 columns: the cell's columns are already
    /// counted by its leading glyph.
    pub cell_width: usize,
    /// The source Unicode scalar this glyph was shaped from.
    ///
    /// Used to route box-drawing / block-element codepoints to the procedural
    /// renderer. `'\0'` when the source char is unavailable (e.g.
    /// ligature clusters spanning multiple chars, or placeholder glyphs).
    pub source_char: char,
    /// The characters this glyph shows, for what is drawn per character
    /// rather than per glyph (see [`GlyphCharacters`]).
    pub characters: GlyphCharacters,
}

/// The characters a [`ShapedGlyph`] shows.
///
/// A character here is a cell: its first code point and the marks that follow
/// it.  A glyph shows one character, except a ligature, which shows several
/// whose columns together make up its `cell_width`.
///
/// One byte, in the padding the glyph already has: `ShapedGlyph` is copied
/// for every glyph of every shaped run, so its size matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlyphCharacters {
    /// One character, whose columns are the glyph's `cell_width`.
    #[default]
    One,
    /// A ligature over several characters.
    Ligature(LigatureWidths),
}

/// Which characters of a ligature are two columns wide: the other characters
/// are one.  Tracks the first seven characters (no font ligature is longer);
/// any further character counts as one column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LigatureWidths(std::num::NonZeroU8);

impl LigatureWidths {
    /// The marker bit that keeps the value non-zero, so a ligature takes no
    /// more room than "one character" does.
    const MARKER: u8 = 0x80;

    /// The ligature whose characters have the given column widths; a width
    /// above 1 is wide.
    fn new(widths: impl Iterator<Item = usize>) -> Self {
        let mut bits = Self::MARKER;
        for (index, width) in widths.take(7).enumerate() {
            if width > 1 {
                bits |= 1 << index;
            }
        }
        Self(std::num::NonZeroU8::new(bits).unwrap_or(std::num::NonZeroU8::MIN))
    }

    /// Whether character `index` is two columns wide.
    const fn is_wide(self, index: u32) -> bool {
        index < 7 && (self.0.get() >> index) & 1 == 1
    }
}

impl ShapedGlyph {
    /// The columns of each character the glyph shows, in order.  They sum to
    /// `cell_width`; a glyph that advances nothing (a mark) shows none.
    pub fn character_widths(&self) -> impl Iterator<Item = usize> + use<> {
        let characters = self.characters;
        let total = self.cell_width;
        let mut covered = 0;
        let mut index = 0_u32;
        std::iter::from_fn(move || {
            if covered >= total {
                return None;
            }
            let natural = match characters {
                GlyphCharacters::One if index == 0 => total,
                GlyphCharacters::One => 1,
                GlyphCharacters::Ligature(widths) => 1 + usize::from(widths.is_wide(index)),
            };
            let width = natural.min(total - covered);
            covered += width;
            index += 1;
            Some(width)
        })
    }
}

impl GlyphCharacters {
    /// The characters of a glyph covering cells of the given widths (the
    /// run's `char_widths` from the glyph's first cell up to the next glyph's;
    /// a width of 0 is a mark, which belongs to the cell before it).
    #[must_use]
    pub fn of_cells(widths: &[usize]) -> Self {
        let mut cells = widths.iter().copied().filter(|&width| width != 0);
        let (Some(_), Some(_)) = (cells.next(), cells.next()) else {
            return Self::One;
        };
        Self::Ligature(LigatureWidths::new(
            widths.iter().copied().filter(|&width| width != 0),
        ))
    }
}

/// All shaped glyphs for a single [`TextRun`].
#[derive(Debug, Clone)]
pub struct ShapedRun {
    /// Shaped glyphs in visual order.
    pub glyphs: Vec<ShapedGlyph>,
    /// Starting column of this run.
    pub col_start: usize,
    /// Style for this run (for decoration rendering).
    pub style: GlyphStyle,
    /// Font weight for this run.
    pub font_weight: FontWeight,
    /// Font decorations for this run.
    pub font_decorations: FontDecorationFlags,
    /// Colors for this run.
    pub colors: freminal_common::buffer_states::cursor::StateColors,
    /// URL for this run.
    pub url: Option<Arc<freminal_common::buffer_states::url::Url>>,
    /// Blink state for all glyphs in this run.
    pub blink: BlinkState,
    /// Whether the text of this run is hidden (SGR 8).
    pub concealment: Concealment,
    /// Set for a text sizing block's run: its sizing, the pixel size to
    /// rasterise its glyphs at, and the text's natural width. `None` for
    /// ordinary text, whose glyphs are rasterised at the base size.
    pub block: Option<ShapedBlock>,
}

/// Shaped output for a single terminal line.
#[derive(Debug, Clone)]
pub struct ShapedLine {
    /// All shaped runs for this line.
    pub runs: Vec<ShapedRun>,
    /// Line-width attribute from the buffer row (DECDWL / DECDHL).
    ///
    /// The renderer uses this to apply horizontal and/or vertical scaling.
    pub line_width: LineWidth,
}

/// Per-line shaping cache.
///
/// Stores a `CachedLine` (content key, content hash and the shaped line) per
/// row index.  On each snapshot, only re-shape rows whose content changed.  A
/// row is recognised as unchanged by its content key when the caller supplies
/// one, and by its content hash otherwise.  Cache hits return an `Arc` clone
/// (refcount bump) instead of a deep clone.
///
/// A second, content-addressed cache
/// (`RunCache`) sits alongside the line cache. The line cache is keyed by line
/// index, so a one-line scroll invalidates every line even though most of
/// their runs are byte-identical to runs shaped a moment ago at a different
/// index (see `Documents/DESIGN_DECISIONS.md`, "Damage Model" /
/// "Shaping: run-level cache"). The run cache is keyed by
/// `(face_id, ligatures, run text)` instead, so it can still hit across that
/// shift.
pub struct ShapingCache {
    /// Per-line cache, one slot per line of the previous call.
    entries: Vec<Option<CachedLine>>,
    /// Cumulative hit/miss tally across every
    /// [`Self::shape_visible`] call since the last [`Self::reset_stats`].
    stats: ShapingCacheStats,
    /// Content-addressed run-level glyph-template cache.
    run_cache: RunCache,
    /// Buffers the glyph placement of a run-cache miss fills and clears,
    /// kept between runs so a miss does not allocate them again.
    glyph_scratch: GlyphScratch,
}

/// One line of the line cache: the shaped line and the two ways of
/// recognising that a later line has the same content.
struct CachedLine {
    /// The content key the line was shaped under, when its caller supplied one.
    ///
    /// A later line with the same key has the same content and reuses
    /// `shaped` without hashing its characters. A `None` key, or one that does
    /// not match, leaves the decision to `hash`.
    key: Option<LineKey>,
    /// Hash of the line's characters, widths, tags and line width. The
    /// authority whenever `key` does not decide.
    hash: u64,
    /// The shaped line.
    shaped: Arc<ShapedLine>,
}

/// Borrowed identity of a run for [`RunCache`]: what is hashed and compared,
/// built from a [`TextRun`] without copying its text or widths.
///
/// `char_widths` is part of the identity, not just `text`: [`TextRun::text`]
/// carries every code point of every cell, but not where one cell ends and
/// the next begins, and a cell's stored width need not match what its text
/// would get on its own. A base followed by a mark in one cell
/// (`e` + U+0301, widths `[1, 0]`) and the same two code points in two
/// cells (widths `[1, 1]`), or a base character alone at width 1 versus
/// width 2, produce byte-identical `text` with different cell layouts.
/// Without `char_widths`, the second run's lookup would hit the first run's
/// entry and reuse its glyph placement, corrupting the second run's
/// cell-grid layout (glyphs would occupy the wrong number of columns) even
/// though nothing about the actual shaping call was wrong.
#[derive(Clone, Copy, Hash)]
struct RunKey<'a> {
    /// The font face the run resolved to.
    face_id: FaceId,
    /// The ligature mode this run was shaped in. Part of the identity
    /// because the same text shapes to different glyphs with `calt`/`liga`
    /// on versus off.
    ligatures: LigatureShaping,
    /// The sizing of the text sizing block the run is a slice of, or `None`
    /// for ordinary text. The same text at another size is another run: a
    /// block's text is laid out at its own scale, so a template shaped for
    /// one sizing must never serve another. The block's row (`dy`) is not
    /// part of the identity, so every row of one block shares one template.
    sizing: Option<TextSizing>,
    /// The run's UTF-8 text content.
    text: &'a str,
    /// Per-character column widths, from [`TextRun::char_widths`].
    char_widths: &'a [usize],
}

/// One cached template with the owned identity it was shaped under.
///
/// The identity is owned because a `TextRun`'s text does not outlive the
/// `shape_visible` call that built it, while entries must survive across
/// calls. It exists to be compared, not hashed: a lookup finds candidates by
/// hash and then requires structural equality ([`Self::matches`]), so a hash
/// collision can never be mistaken for a real match.
#[derive(Debug)]
struct RunEntry {
    /// [`RunCache::hash_key`] of this entry's identity. Stored so the table
    /// can rehash on growth without recomputing it from the owned identity.
    hash: u64,
    face_id: FaceId,
    ligatures: LigatureShaping,
    sizing: Option<TextSizing>,
    text: String,
    char_widths: Vec<usize>,
    template: GlyphTemplate,
}

impl RunEntry {
    fn matches(&self, key: &RunKey<'_>) -> bool {
        self.face_id == key.face_id
            && self.ligatures == key.ligatures
            && self.sizing == key.sizing
            && self.text == key.text
            && self.char_widths == key.char_widths
    }
}

/// One generation: entries indexed by the 64-bit hash of their identity, each
/// entry carrying that hash itself. Entries are stored in the table directly,
/// so a cached run costs no allocation beyond its own identity; entries whose
/// hashes collide sit side by side and are told apart by [`RunEntry::matches`].
type RunGeneration = hashbrown::HashTable<RunEntry>;

/// Two-generation, content-addressed cache of [`GlyphTemplate`]s, owned by
/// [`ShapingCache`].
///
/// Bounded without an arbitrary capacity: only the current and immediately
/// previous **miss-bearing** `shape_visible` call's generation are kept. A
/// call in which every line hits the line-level cache does not rotate, so a
/// generation survives across any number of quiet calls — letting a later
/// scroll still reuse runs shaped several quiet frames earlier. A call is
/// rotated at most once, on its first line miss; every later miss within
/// the same call shares that call's `current` generation.
#[derive(Debug, Default)]
struct RunCache {
    /// Hashes run identities. Randomly seeded at construction and kept for
    /// the cache's lifetime (so a hash computed for one generation is valid
    /// in the other): run text is terminal output, and a fixed seed would let
    /// a program choose runs that all collide.
    ///
    /// The seed is not the only defence, because foldhash does not claim full
    /// `HashDoS` resistance. The real bound is structural: the cache holds
    /// only two generations, each at most the runs of one `shape_visible`
    /// call (itself bounded by the visible cells), so even a successful
    /// collision attack costs a bounded amount per frame.
    hasher: foldhash::fast::RandomState,
    /// Templates cached during the in-progress (or most recent) miss-bearing
    /// call.
    current: RunGeneration,
    /// Templates cached during the miss-bearing call before that. Evicted
    /// wholesale the next time [`Self::rotate`] runs.
    previous: RunGeneration,
}

impl RunCache {
    /// Hash `key`; the value every other method takes as `hash`.
    fn hash_key(&self, key: &RunKey<'_>) -> u64 {
        self.hasher.hash_one(key)
    }

    /// Age `current` into `previous`, discarding whatever was in `previous`
    /// before. Called at most once per miss-bearing `shape_visible` call.
    fn rotate(&mut self) {
        self.previous = std::mem::take(&mut self.current);
    }

    /// Drop every cached template in both generations.
    ///
    /// Needed alongside [`ShapingCache::clear`]: font rebuilds can reuse
    /// `FaceId` values for entirely different font data, and `FaceId` is
    /// part of [`RunKey`] but says nothing about *which* font backs it.
    fn clear(&mut self) {
        self.current.clear();
        self.previous.clear();
    }

    /// Find the template for `key`, whose [`Self::hash_key`] is `hash`:
    /// current generation first, then the previous one. A previous-generation
    /// entry is moved (not copied) into the current generation so it
    /// survives the *next* rotation too.
    fn get(&mut self, hash: u64, key: &RunKey<'_>) -> Option<GlyphTemplate> {
        let is_match = |entry: &RunEntry| entry.hash == hash && entry.matches(key);
        if let Some(entry) = self.current.find(hash, is_match) {
            return Some(Arc::clone(&entry.template));
        }
        let (entry, _vacant) = self.previous.find_entry(hash, is_match).ok()?.remove();
        let template = Arc::clone(&entry.template);
        self.current.insert_unique(hash, entry, |entry| entry.hash);
        Some(template)
    }

    /// Cache `template` for `key` in the current generation. The caller has
    /// just seen [`Self::get`] return `None` for the same `hash` and `key`.
    fn insert(&mut self, hash: u64, key: &RunKey<'_>, template: GlyphTemplate) {
        let entry = RunEntry {
            hash,
            face_id: key.face_id,
            ligatures: key.ligatures,
            sizing: key.sizing,
            text: key.text.to_owned(),
            char_widths: key.char_widths.to_vec(),
            template,
        };
        self.current.insert_unique(hash, entry, |entry| entry.hash);
    }
}

/// Per-line shaping cache hit/miss tally.
///
/// [`ShapingCache::shape_visible`] already decides, per line, whether to
/// reuse an `Arc<ShapedLine>` or re-shape from scratch, but it returned only
/// `Vec<Arc<ShapedLine>>` — the outcome was computed and thrown away. That
/// made it the fifth and last collapse point in the damage-model
/// chain, and the reason a content-addressed run cache could not be
/// justified or sized. This surfaces it.
///
/// Counting only. Nothing here influences which branch is taken, and the
/// counters are always compiled (not feature-gated) so a measurement can
/// never diverge from the code path it claims to describe — the same
/// rationale `PaneResolution`'s diagnostic terms follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ShapingCacheStats {
    /// Lines served by an `Arc` refcount bump.
    pub hits: u64,
    /// Of [`Self::hits`], the lines recognised by their content key, without
    /// hashing their characters.
    pub keyed_hits: u64,
    /// Lines re-segmented and re-shaped through harfrust.
    pub misses: u64,
    /// Runs served from `RunCache` (current or previous
    /// generation) as a template clone, without a `harfrust` shape call.
    /// Only counted for runs belonging to a line that missed the line-level
    /// cache — a line hit never touches the run cache at all.
    pub run_hits: u64,
    /// Runs that missed `RunCache` entirely and were shaped
    /// fresh through `harfrust`.
    pub run_misses: u64,
}

impl ShapingCacheStats {
    /// Lines considered — `hits + misses`.
    #[must_use]
    pub const fn total(self) -> u64 {
        self.hits.saturating_add(self.misses)
    }

    /// Fraction of considered lines served from cache, or `None` when no
    /// line has been considered yet.
    ///
    /// `None` rather than `0.0` deliberately: "no data" and "nothing hit"
    /// are different findings, and a measurement that silently reports the
    /// second when it means the first is worse than one that reports
    /// nothing.
    #[must_use]
    pub fn hit_rate(self) -> Option<f64> {
        let total = self.total();
        if total == 0 {
            return None;
        }
        #[allow(clippy::cast_precision_loss)]
        Some(self.hits as f64 / total as f64)
    }

    /// Runs considered by `RunCache` — `run_hits + run_misses`.
    ///
    /// Always `<=` the number of runs segmented from missed lines: a run
    /// belonging to a line-level cache hit is never counted here at all.
    #[must_use]
    pub const fn run_total(self) -> u64 {
        self.run_hits.saturating_add(self.run_misses)
    }

    /// Fraction of considered runs served from `RunCache`, or `None` when
    /// no run has been considered yet. See [`Self::hit_rate`] for why `None`
    /// is distinct from `0.0`.
    #[must_use]
    pub fn run_hit_rate(self) -> Option<f64> {
        let total = self.run_total();
        if total == 0 {
            return None;
        }
        let hits: f64 = self.run_hits.approx_as::<f64>().unwrap_or(0.0);
        let total_f: f64 = total.approx_as::<f64>().unwrap_or(0.0);
        Some(hits / total_f)
    }
}

impl Default for ShapingCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ShapingCache {
    /// Create a new empty shaping cache.
    ///
    /// Not `const`: `RunCache`'s hash tables and
    /// random hasher have no `const` constructor.
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            stats: ShapingCacheStats::default(),
            run_cache: RunCache::default(),
            glyph_scratch: GlyphScratch::default(),
        }
    }

    /// Invalidate the entire cache (e.g. on font change).
    ///
    /// Deliberately does **not** reset [`Self::stats`]: a font change is one
    /// of the events a hit-rate measurement most wants to see the cost of,
    /// and zeroing the tally here would hide it. Use [`Self::reset_stats`].
    ///
    /// Also clears `Self::run_cache`: a font rebuild can
    /// reuse the same `FaceId` values for entirely different font data, so
    /// leaving stale run-cache entries keyed on those `FaceId`s behind would
    /// serve glyph templates shaped against the old font.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.run_cache.clear();
    }

    /// The cumulative hit/miss tally.
    #[must_use]
    pub const fn stats(&self) -> ShapingCacheStats {
        self.stats
    }

    /// Zero the hit/miss tally, leaving cached lines (and,
    /// cached runs) intact.
    ///
    /// Separate from [`Self::clear`] so a measurement can prime the cache and
    /// then count only the frames it cares about.
    pub const fn reset_stats(&mut self) {
        self.stats = ShapingCacheStats {
            hits: 0,
            keyed_hits: 0,
            misses: 0,
            run_hits: 0,
            run_misses: 0,
        };
    }

    /// Shape all visible lines, using cached results where possible.
    ///
    /// `content` is the visible window of a `TerminalSnapshot`: its
    /// `chars`, `widths` and `tags` come directly from the snapshot, and
    /// `widths` is the column span of each `chars` entry and must be the same
    /// length.  The function splits them into per-line segments and only
    /// re-shapes lines whose content changed.
    ///
    /// A line's cached run is found two ways. When `content.row_keys` gives
    /// the line a key and that key equals the one stored with the cached run,
    /// the run is reused without looking at the line's characters, so a hit
    /// costs per line rather than per character. Otherwise the line is
    /// hashed, and the hash decides: a key mismatch never forces a re-shape
    /// and never prevents one. A line without a key (past the end of the
    /// keys, or any line of [`VisibleRowKeys::none`]) is always found by
    /// hashing.
    ///
    /// A key identifies content only for the font, size, ligature setting and
    /// width the cached run was shaped with. The cache must be
    /// [cleared](Self::clear) when any of them changes, exactly as it must
    /// be for hash lookups.
    ///
    /// `font_manager` is the only argument the call mutates besides the
    /// cache, which is why it is not part of the read-only `content`.
    ///
    /// Returns a `Vec<Arc<ShapedLine>>` with one entry per visible line.
    /// Cache hits are cheap `Arc` refcount bumps — no deep clone.
    pub fn shape_visible<C: ClusterLookup>(
        &mut self,
        content: &VisibleContent<'_, C>,
        font_manager: &mut FontManager,
        cell_width: f32,
        ligatures: LigatureShaping,
    ) -> Vec<Arc<ShapedLine>> {
        // Every line keyed and unchanged: nothing to split, hash or shape.
        if let Some(reused) = self.reuse_all_keyed(content.row_keys) {
            return reused;
        }

        // The cache holds one entry per line of the previous call, which is
        // the right size whenever the screen height has not changed.
        let lines = split_into_lines(content.chars, content.widths, self.entries.len());
        let line_count = lines.len();

        // Keys that do not line up with the lines belong to some other
        // window; trusting one could reuse the wrong line, so none is used.
        let row_keys = if content.row_keys.len() == line_count {
            content.row_keys
        } else {
            content.row_keys.without_epochs()
        };

        // Resize cache to match line count.
        self.entries.resize_with(line_count, || None);
        if self.entries.len() > line_count {
            self.entries.truncate(line_count);
        }

        let mut result = Vec::with_capacity(line_count);

        // Track the character offset into the global flat array for tag lookup.
        let mut global_offset: usize = 0;

        // Whether `self.run_cache` has already rotated for
        // THIS call. A call rotates at most once, on its first line miss —
        // a call where every line hits (e.g. an identical full-screen
        // redraw) never touches this and never rotates, so a generation
        // survives across any number of quiet calls.
        let mut run_cache_rotated = false;

        for (line_idx, &(line_chars, line_widths)) in lines.iter().enumerate() {
            let lw = content
                .line_widths
                .get(line_idx)
                .copied()
                .unwrap_or_default();
            let key = row_keys.key(line_idx);
            let blocks = row_keys.blocks(line_idx);

            let keyed_hit = key.and_then(|key| {
                self.entries
                    .get(line_idx)
                    .and_then(|e| e.as_ref())
                    .filter(|cached| cached.key == Some(key))
                    .map(|cached| Arc::clone(&cached.shaped))
            });

            let shaped = if let Some(shaped_line) = keyed_hit {
                // The key says the content is the one already shaped, so the
                // characters are not hashed.
                self.stats.hits = self.stats.hits.saturating_add(1);
                self.stats.keyed_hits = self.stats.keyed_hits.saturating_add(1);
                shaped_line
            } else {
                // Include line_width in hash so cache invalidates when DECDWL/DECDHL changes.
                let mut line_hash = hash_line(
                    line_chars,
                    line_widths,
                    content.tags,
                    content.clusters,
                    global_offset,
                );
                {
                    let mut h = FxHasher::default();
                    line_hash.hash(&mut h);
                    std::mem::discriminant(&lw).hash(&mut h);
                    if !blocks.is_empty() {
                        hash_blocks(blocks, content.clusters, &mut h);
                    }
                    line_hash = h.finish();
                }

                if let Some(cached) = self
                    .entries
                    .get_mut(line_idx)
                    .and_then(|e| e.as_mut())
                    .filter(|cached| cached.hash == line_hash)
                {
                    // Cache hit — reuse via Arc refcount bump. The content is
                    // the cached content, so the line's key (if it has one)
                    // now names it.
                    self.stats.hits = self.stats.hits.saturating_add(1);
                    if key.is_some() {
                        cached.key = key;
                    }
                    Arc::clone(&cached.shaped)
                } else {
                    // Cache miss — segment and shape.
                    self.stats.misses = self.stats.misses.saturating_add(1);
                    if !run_cache_rotated {
                        self.run_cache.rotate();
                        run_cache_rotated = true;
                    }
                    let cells = LineCells {
                        chars: line_chars,
                        widths: line_widths,
                        tags: content.tags,
                        clusters: content.clusters,
                        global_offset,
                    };
                    let runs = segment_cells(&cells, blocks, content.term_width, font_manager);
                    let shaped_runs =
                        self.shape_runs_via_run_cache(&runs, font_manager, cell_width, ligatures);
                    let shaped_line = Arc::new(ShapedLine {
                        runs: shaped_runs,
                        line_width: lw,
                    });
                    self.entries[line_idx] = Some(CachedLine {
                        key,
                        hash: line_hash,
                        shaped: Arc::clone(&shaped_line),
                    });
                    shaped_line
                }
            };

            result.push(shaped);

            // Advance past this line's chars + the NewLine separator.
            global_offset += line_chars.len() + 1; // +1 for the NewLine
        }

        result
    }

    /// The previous call's lines, when `row_keys` is exactly the set of keys
    /// they were shaped under, and `None` otherwise.
    ///
    /// The all-hit case of [`Self::shape_visible`] (a redraw that changed
    /// nothing), answered from the keys alone: no line is split, hashed or
    /// shaped. Counts every line as a keyed hit, as the line-by-line path
    /// would.
    ///
    /// Returns `None` for an empty `row_keys`, since an unkeyed call is
    /// answered by hashing and an empty window still has one (empty) line.
    fn reuse_all_keyed(&mut self, row_keys: VisibleRowKeys<'_>) -> Option<Vec<Arc<ShapedLine>>> {
        let count = row_keys.len();
        if count == 0 || count != self.entries.len() {
            return None;
        }
        let all_match = self.entries.iter().enumerate().all(|(line_idx, entry)| {
            entry
                .as_ref()
                .is_some_and(|cached| cached.key.is_some() && cached.key == row_keys.key(line_idx))
        });
        if !all_match {
            return None;
        }
        let lines = self
            .entries
            .iter()
            .flatten()
            .map(|cached| Arc::clone(&cached.shaped))
            .collect();
        let reused = u64::value_from(count).unwrap_or(u64::MAX);
        self.stats.hits = self.stats.hits.saturating_add(reused);
        self.stats.keyed_hits = self.stats.keyed_hits.saturating_add(reused);
        Some(lines)
    }

    /// Shape `runs` (all belonging to one line-cache-missed line), consulting
    /// [`Self::run_cache`] per run instead of shaping every one from scratch.
    ///
    /// Only ever called from the line-cache-miss
    /// branch of [`Self::shape_visible`] — a run belonging to a line that hit
    /// the line-level cache never reaches here, since the whole
    /// `Arc<ShapedLine>` (all its runs included) is reused by refcount bump.
    fn shape_runs_via_run_cache(
        &mut self,
        runs: &[TextRun],
        font_manager: &FontManager,
        cell_width: f32,
        ligatures: LigatureShaping,
    ) -> Vec<ShapedRun> {
        runs.iter()
            .map(|run| self.shape_run_via_run_cache(run, font_manager, cell_width, ligatures))
            .collect()
    }

    /// Shape a single run via [`Self::run_cache`], falling back to a fresh
    /// `harfrust` shape on a genuine miss.
    fn shape_run_via_run_cache(
        &mut self,
        run: &TextRun,
        font_manager: &FontManager,
        cell_width: f32,
        ligatures: LigatureShaping,
    ) -> ShapedRun {
        let key = RunKey {
            face_id: run.face_id,
            ligatures,
            sizing: run.block.map(|block| block.sizing),
            text: &run.text,
            char_widths: &run.char_widths,
        };
        let hash = self.run_cache.hash_key(&key);

        let template = if let Some(template) = self.run_cache_lookup(hash, &key) {
            template
        } else {
            self.stats.run_misses = self.stats.run_misses.saturating_add(1);
            let glyphs = shape_run_canonical(run, font_manager, ligatures, &mut self.glyph_scratch);
            let template: GlyphTemplate = Arc::from(glyphs);
            self.run_cache.insert(hash, &key, Arc::clone(&template));
            template
        };

        shaped_run_from_template(
            run,
            &template,
            cell_width,
            font_manager.rasterization_ppem(),
        )
    }

    /// Look up `key` (hashing to `hash`) in [`Self::run_cache`] and count a
    /// hit. See [`RunCache::get`] for the generation order and promotion.
    ///
    /// Returns `None` on a genuine miss in both generations; the caller is
    /// responsible for shaping and inserting in that case (kept out of this
    /// method so it doesn't need `font_manager` just to record a hit).
    fn run_cache_lookup(&mut self, hash: u64, key: &RunKey<'_>) -> Option<GlyphTemplate> {
        let template = self.run_cache.get(hash, key)?;
        self.stats.run_hits = self.stats.run_hits.saturating_add(1);
        Some(template)
    }
}

// ---------------------------------------------------------------------------
//  Line splitting
// ---------------------------------------------------------------------------

/// One line of the flat arrays: its characters and their column spans.
type LineSlices<'a> = (&'a [TChar], &'a [u8]);

/// Split a flat `TChar` array and its parallel column spans into per-line
/// segments.
///
/// Lines are delimited by `TChar::NewLine`.  The `NewLine` characters (and
/// their span entries) are NOT included in the returned slices.  Each
/// line's span slice covers the same index range as its character slice, so
/// the two stay aligned across every line.  `widths` shorter than `chars` is
/// a caller bug (debug assertion); in release the affected lines get a short
/// or empty span slice and the run builder falls back to one column per
/// missing entry.
///
/// `expected_lines` is only the capacity the result is allocated with, so
/// that a screen of the same height as last time is split without growing
/// the vector; a wrong value never changes the lines returned.  Kept out of
/// line so the loop over the flat array is compiled on its own rather than
/// inside the much larger `shape_visible`.
#[inline(never)]
fn split_into_lines<'a>(
    chars: &'a [TChar],
    widths: &'a [u8],
    expected_lines: usize,
) -> Vec<LineSlices<'a>> {
    debug_assert_eq!(
        chars.len(),
        widths.len(),
        "visible_widths must be parallel to visible_chars"
    );
    let mut lines = Vec::with_capacity(expected_lines);
    let mut start = 0;

    for (i, ch) in chars.iter().enumerate() {
        if matches!(ch, TChar::NewLine) {
            lines.push((&chars[start..i], widths.get(start..i).unwrap_or_default()));
            start = i + 1;
        }
    }

    // Trailing content after the last NewLine (or the entire array if no NewLine).
    if start <= chars.len() {
        lines.push((&chars[start..], widths.get(start..).unwrap_or_default()));
    }

    lines
}

// ---------------------------------------------------------------------------
//  Hashing
// ---------------------------------------------------------------------------

/// Bytes of an ASCII run gathered on the stack before each `write`.
///
/// 64 is four of the 16-byte blocks the hasher's byte compressor works in, and
/// is long enough that an ordinary line (a few words, or one 200-column run)
/// takes one to four writes, while the buffer stays one cache line.
const ASCII_RUN_CHUNK: usize = 64;

/// Feed `hasher` one run of consecutive `TChar::Ascii` characters: a
/// discriminant byte, the length of the whole run, then its bytes, written in
/// chunks of [`ASCII_RUN_CHUNK`] taken from the start of the run.
///
/// The length comes before the bytes, so the encoding is unambiguous whatever
/// follows, and the chunking depends only on the run, so equal runs always
/// feed the hasher equal writes. One `write` per chunk replaces a dependent
/// multiply per character. The hasher is passed and returned by value so its
/// state stays in a register across the loop in [`hash_line`]; it is generic
/// so a test can read the writes it makes.
#[inline(never)]
fn hash_ascii_run<H: Hasher>(run: &[TChar], mut hasher: H) -> H {
    0u8.hash(&mut hasher); // discriminant
    run.len().hash(&mut hasher);
    let mut buf = [0u8; ASCII_RUN_CHUNK];
    for chunk in run.chunks(ASCII_RUN_CHUNK) {
        for (dst, ch) in buf.iter_mut().zip(chunk) {
            if let TChar::Ascii(byte) = ch {
                *dst = *byte;
            }
        }
        hasher.write(buf.get(..chunk.len()).unwrap_or_default());
    }
    hasher
}

/// Feed `hasher` the bytes of a character that is neither printable ASCII nor
/// a space: a discriminant byte and its payload.
///
/// Kept out of line so the per-token loop in [`hash_line`] holds only the
/// common cases. The hasher is passed and returned by value so that its state
/// stays in a register across the loop instead of living in memory.
#[inline(never)]
fn hash_other_char(ch: &TChar, clusters: &impl ClusterLookup, mut hasher: FxHasher) -> FxHasher {
    match ch {
        TChar::Utf8(..) | TChar::Cluster(_) => {
            1u8.hash(&mut hasher);
            // Hash the text, not a cluster's id: an id only means something
            // relative to its table.
            ch.as_bytes_with(clusters).hash(&mut hasher);
        }
        TChar::NewLine => 3u8.hash(&mut hasher),
        // Handled by the caller.
        TChar::Ascii(_) | TChar::Space => {}
    }
    hasher
}

/// Compute a content hash for a single line, incorporating both character data
/// and the format tags that overlap this line's range.
///
/// Uses `FxHasher` (non-cryptographic) for speed — these hashes are cache keys,
/// not security-sensitive, and are never persisted, so the encoding may change
/// freely as long as different content keeps getting different keys.
fn hash_line(
    line_chars: &[TChar],
    line_widths: &[u8],
    tags: &[FormatTag],
    clusters: &impl ClusterLookup,
    global_offset: usize,
) -> u64 {
    let mut hasher = FxHasher::default();

    // Hash character content. Printable ASCII is nearly every character and
    // hashing it a character at a time is a chain of dependent multiplies, so
    // each run of consecutive ASCII characters is hashed as one length-prefixed
    // byte string (see `hash_ascii_run`). Spaces are tested next with a plain
    // branch, and everything else goes through a separate function. A single
    // `match` over all variants in this loop would compile to a jump table and
    // cost an indirect jump per token; with only these cases left here there
    // are too few targets for a table.
    let mut rest = line_chars;
    while let Some((first, after_first)) = rest.split_first() {
        if matches!(first, TChar::Ascii(_)) {
            let run_len = rest
                .iter()
                .take_while(|ch| matches!(ch, TChar::Ascii(_)))
                .count();
            let (run, after_run) = rest.split_at_checked(run_len).unwrap_or((rest, &[]));
            hasher = hash_ascii_run(run, hasher);
            rest = after_run;
        } else if matches!(first, TChar::Space) {
            2u8.hash(&mut hasher);
            rest = after_first;
        } else {
            hasher = hash_other_char(first, clusters, hasher);
            rest = after_first;
        }
    }

    // Hash the column spans: the same text at a different width lays out
    // differently, so it must not hit the same cache entry.
    line_widths.hash(&mut hasher);

    // Hash overlapping tags. Those that end at or before the line's start
    // cannot overlap it; skip them by binary search rather than one by one.
    hash_tags(
        tags,
        global_offset..global_offset + line_chars.len(),
        &mut hasher,
    );

    hasher.finish()
}

/// Feed `hasher` every tag that overlaps the flat positions `line`.
///
/// Runs for every tag on screen when the lines move, so what one tag adds must
/// not depend on anything a program can make long. Generic so a test can count
/// the bytes.
#[inline]
fn hash_tags<H: Hasher>(tags: &[FormatTag], line: Range<usize>, hasher: &mut H) {
    for tag in tags.iter().skip(first_tag_ending_after(tags, line.start)) {
        if tag.start >= line.end {
            break; // Tags are sorted by start; no more can overlap.
        }
        // This tag overlaps our line — hash its properties.
        tag.start.hash(hasher);
        tag.end.hash(hasher);
        tag.colors.hash(hasher);
        tag.attributes.hash(hasher);
        tag.url.hash(hasher);
    }
}

/// Feed `hasher` the text sizing blocks of a line: their shapes and their
/// text. A lower row of a block holds only a space in the line's characters,
/// so the block text is read from the slice itself; without it two lines that
/// differ only in a block's text would hash alike.
#[cold]
#[inline(never)]
fn hash_blocks<H: Hasher>(blocks: &[MulticellSpan], clusters: &impl ClusterLookup, hasher: &mut H) {
    hash_block_shapes(blocks, hasher);
    for block in blocks {
        block.text.as_bytes_with(clusters).hash(hasher);
    }
}

// ---------------------------------------------------------------------------
//  Run segmentation
// ---------------------------------------------------------------------------

/// A forward cursor over a snapshot's tags, answering "which tag covers this
/// position" for positions that never decrease.
///
/// The snapshot's tags are sorted by `start` and do not overlap (apart from
/// zero-width tags, which cover no position, so the cursor never selects one
/// as covering a position; only the `tags.first()` fallback can still yield
/// one, e.g. `[0, 0)` for an empty first row). That is established by
/// `Buffer::merge_rows_range`, which appends rows in order and rebases each
/// row's tags to ascending global offsets after `splice_auto_urls` has split
/// them without overlap, by `Buffer::finish_merge`, which rewrites the last
/// tag's `end`, and by `Buffer::build_reused_prefix`, which only ever
/// truncates such a list.
/// Because the tags are ordered and disjoint, their `end`s are non-decreasing
/// too, so the first tag that can cover `pos` is the first whose `end` is
/// past it; everything before that is behind the cursor for good.
struct TagCursor<'a> {
    tags: &'a [FormatTag],
    /// Index of the first tag whose `end` is past the last position asked for.
    index: usize,
}

impl<'a> TagCursor<'a> {
    /// A cursor positioned for lookups starting at `start_pos`, found by
    /// binary search rather than by walking the tags from the front.
    fn seek(tags: &'a [FormatTag], start_pos: usize) -> Self {
        Self {
            tags,
            index: first_tag_ending_after(tags, start_pos),
        }
    }

    /// The tag covering `pos`, which must not be smaller than any position
    /// asked for before.
    ///
    /// Falls back to the first tag, or to a default tag when there are none,
    /// when no tag covers `pos`. That happens when the tag list is empty or
    /// when a character falls outside every tag range (for example after a
    /// partial snapshot or during a buffer transition).
    fn tag_at(&mut self, pos: usize) -> &'a FormatTag {
        while self.tags.get(self.index).is_some_and(|tag| tag.end <= pos) {
            self.index += 1;
        }
        match self.tags.get(self.index) {
            Some(tag) if tag.start <= pos => tag,
            _ => self.tags.first().unwrap_or(&DEFAULT_TAG),
        }
    }
}

/// The tag used when a position is covered by none and there are no tags at
/// all: default colours and no decorations.
static DEFAULT_TAG: FormatTag = FormatTag {
    start: 0,
    end: usize::MAX,
    colors: freminal_common::buffer_states::cursor::StateColors {
        color: freminal_common::colors::TerminalColor::Default,
        background_color: freminal_common::colors::TerminalColor::DefaultBackground,
        underline_color: freminal_common::colors::TerminalColor::DefaultUnderlineColor,
        reverse_video: freminal_common::buffer_states::cursor::ReverseVideo::Off,
    },
    attributes: TextAttributes::new(
        FontWeight::Normal,
        FontDecorationFlags::empty(),
        freminal_common::buffer_states::fonts::BlinkState::None,
    ),
    url: None,
};

/// Index of the first tag whose `end` is greater than `pos`.
///
/// Valid because the tags are sorted and disjoint, so `end <= pos` holds for a
/// prefix of the list and fails for the rest (see [`TagCursor`]).
fn first_tag_ending_after(tags: &[FormatTag], pos: usize) -> usize {
    tags.partition_point(|tag| tag.end <= pos)
}

/// Check if two tags have the same visual format (ignoring position).
#[inline]
fn same_format(a: &FormatTag, b: &FormatTag) -> bool {
    a.attributes == b.attributes && a.colors == b.colors && a.url == b.url
}

/// Segment a single line into `TextRun`s based on format and face boundaries.
///
/// `line_widths` is the column span of each `line_chars` entry (one slice
/// element per character); the runs' column positions and per-character
/// widths come from it.  A span missing from a short slice counts as one
/// column.
fn segment_line(
    line_chars: &[TChar],
    line_widths: &[u8],
    tags: &[FormatTag],
    clusters: &impl ClusterLookup,
    global_offset: usize,
    _term_width: usize,
    font_manager: &mut FontManager,
) -> Vec<TextRun> {
    if line_chars.is_empty() {
        return Vec::new();
    }
    debug_assert_eq!(
        line_chars.len(),
        line_widths.len(),
        "line widths must be parallel to line chars"
    );
    let span_at = |i: usize| line_widths.get(i).copied().map_or(1, usize::from);

    let mut runs = Vec::new();
    let mut run_col_start: usize = 0;
    let mut run_col_count: usize = 0;
    let mut run_text = String::new();
    let mut run_char_widths: Vec<usize> = Vec::new();

    // Resolve first cell. A cell's face is chosen by its first code point;
    // the rest of the cell is shaped in that face so a mark stays with its
    // base.
    let first_char = tchar_to_char(&line_chars[0], clusters);
    let mut tag_cursor = TagCursor::seek(tags, global_offset);
    let first_tag = tag_cursor.tag_at(global_offset);
    let first_style = GlyphStyle::from_format(
        &first_tag.attributes.font_weight(),
        first_tag.attributes.decorations(),
    );
    let (first_face, _) = font_manager.resolve_glyph(first_char, first_style);
    let first_width = span_at(0);

    let mut current_tag = first_tag;
    let mut current_face = first_face;
    let mut current_style = first_style;

    // Start first run.
    push_cell_to_run(
        &mut run_text,
        &mut run_char_widths,
        &line_chars[0],
        first_width,
        clusters,
    );
    run_col_count += first_width;

    for (i, tch) in line_chars.iter().enumerate().skip(1) {
        let ch = tchar_to_char(tch, clusters);
        let gpos = global_offset + i;
        let tag = tag_cursor.tag_at(gpos);
        let style =
            GlyphStyle::from_format(&tag.attributes.font_weight(), tag.attributes.decorations());
        let (face, _) = font_manager.resolve_glyph(ch, style);
        let width = span_at(i);

        let format_changed = !same_format(current_tag, tag);
        let face_changed = face != current_face;

        if format_changed || face_changed {
            // Flush current run.
            runs.push(TextRun {
                col_start: run_col_start,
                col_count: run_col_count,
                face_id: current_face,
                style: current_style,
                font_weight: current_tag.attributes.font_weight(),
                font_decorations: current_tag.attributes.decorations(),
                colors: current_tag.colors,
                url: current_tag.url.clone(),
                text: run_text.clone(),
                char_widths: run_char_widths.clone(),
                blink: current_tag.attributes.blink(),
                concealment: current_tag.attributes.concealment(),
                block: None,
            });

            // A mid-line run owns exactly-sized copies; the scratch keeps its
            // capacity for the next run. (The final run moves the scratch
            // instead.)
            run_text.clear();
            run_char_widths.clear();

            // Start new run.
            run_col_start += run_col_count;
            run_col_count = 0;
            current_tag = tag;
            current_face = face;
            current_style = style;
        }

        push_cell_to_run(&mut run_text, &mut run_char_widths, tch, width, clusters);
        run_col_count += width;
    }

    // Flush final run.
    if !run_text.is_empty() {
        runs.push(TextRun {
            col_start: run_col_start,
            col_count: run_col_count,
            face_id: current_face,
            style: current_style,
            font_weight: current_tag.attributes.font_weight(),
            font_decorations: current_tag.attributes.decorations(),
            colors: current_tag.colors,
            url: current_tag.url.clone(),
            text: run_text,
            char_widths: run_char_widths,
            blink: current_tag.attributes.blink(),
            concealment: current_tag.attributes.concealment(),
            block: None,
        });
    }

    runs
}

/// Segment one line into runs: [`segment_line`] when the line has no text
/// sizing blocks, which is every line of an ordinary window, and the block
/// aware segmentation otherwise.
#[inline]
fn segment_cells<C: ClusterLookup>(
    cells: &LineCells<'_, C>,
    blocks: &[MulticellSpan],
    term_width: usize,
    font_manager: &mut FontManager,
) -> Vec<TextRun> {
    if blocks.is_empty() {
        segment_line(
            cells.chars,
            cells.widths,
            cells.tags,
            cells.clusters,
            cells.global_offset,
            term_width,
            font_manager,
        )
    } else {
        segment_line_with_blocks(cells, term_width, font_manager, blocks)
    }
}

/// Whether `tch` is a kitty Unicode placeholder cell: a cluster that starts
/// with U+10EEEE.
///
/// The cell holds that text so its marks and colours can name an image, but it
/// has no glyph of its own: no font has one, and the image is drawn in its own
/// pass. Shaping therefore sees such a cell as a space of the same width.
fn is_placeholder_cell(tch: &TChar, clusters: &impl ClusterLookup) -> bool {
    matches!(tch, TChar::Utf8(..) | TChar::Cluster(_))
        && is_placeholder(tch.as_bytes_with(clusters))
}

/// Convert a `TChar` to a `char`: the cell's first code point, which picks the
/// font face for the whole cell. A Unicode placeholder cell is a space (see
/// [`is_placeholder_cell`]).
fn tchar_to_char(tch: &TChar, clusters: &impl ClusterLookup) -> char {
    match tch {
        TChar::Ascii(b) => char::from(*b),
        TChar::Space => ' ',
        TChar::NewLine => '\n',
        TChar::Utf8(..) | TChar::Cluster(_) => non_ascii_cell_char(tch, clusters),
    }
}

/// The first code point of a `Utf8` or `Cluster` cell, or a space for a
/// Unicode placeholder cell, or U+FFFD for bytes that are not valid UTF-8.
///
/// Out of line so [`tchar_to_char`], called once per cell, stays a few
/// instructions for ASCII, spaces and newlines.  Deliberately not `#[cold]`:
/// non-ASCII text (CJK, accents, symbols) is ordinary output, and only the
/// placeholder test's taken branch is rare.
#[inline(never)]
fn non_ascii_cell_char(tch: &TChar, clusters: &impl ClusterLookup) -> char {
    if is_placeholder_cell(tch, clusters) {
        return ' ';
    }
    std::str::from_utf8(tch.as_bytes_with(clusters))
        .ok()
        .and_then(|s| s.chars().next())
        .unwrap_or('\u{FFFD}') // replacement character
}

/// Append every code point of one cell to the run text and its column widths.
///
/// The cell's stored `width` goes to its first code point and 0 to each
/// further one, so the widths still sum to the cell's columns and the shaper
/// sees the base together with its marks. A cell whose bytes are not valid
/// UTF-8 (or are empty) contributes one U+FFFD, as [`tchar_to_char`] reports.
/// A Unicode placeholder cell contributes one space, however many marks it
/// holds, so it takes its columns and draws no glyph.
#[inline]
fn push_cell_to_run(
    text: &mut String,
    widths: &mut Vec<usize>,
    tch: &TChar,
    width: usize,
    clusters: &impl ClusterLookup,
) {
    match tch {
        TChar::Utf8(..) | TChar::Cluster(_) => {
            push_non_ascii_cell_to_run(text, widths, tch, width, clusters);
        }
        TChar::Ascii(_) | TChar::Space | TChar::NewLine => {
            text.push(tchar_to_char(tch, clusters));
            widths.push(width);
        }
    }
}

/// The `Utf8` / `Cluster` case of [`push_cell_to_run`].
///
/// Out of line for the same reason as [`non_ascii_cell_char`]: the ASCII path
/// stays small, and this is not `#[cold]` because non-ASCII text is ordinary.
#[inline(never)]
fn push_non_ascii_cell_to_run(
    text: &mut String,
    widths: &mut Vec<usize>,
    tch: &TChar,
    width: usize,
    clusters: &impl ClusterLookup,
) {
    let cell = std::str::from_utf8(tch.as_bytes_with(clusters))
        .ok()
        .filter(|s| !s.is_empty());
    if is_placeholder_cell(tch, clusters) {
        text.push(' ');
        widths.push(width);
    } else if let Some(cell) = cell {
        text.push_str(cell);
        widths.push(width);
        widths.extend(cell.chars().skip(1).map(|_| 0));
    } else {
        text.push('\u{FFFD}');
        widths.push(width);
    }
}

// ---------------------------------------------------------------------------
//  Shaping
// ---------------------------------------------------------------------------

/// Shape a set of `TextRun`s into `ShapedRun`s.
fn shape_runs(
    runs: &[TextRun],
    font_manager: &FontManager,
    cell_width: f32,
    ligatures: LigatureShaping,
) -> Vec<ShapedRun> {
    runs.iter()
        .map(|run| shape_single_run(run, font_manager, cell_width, ligatures))
        .collect()
}

/// Shape a single line of synthetic text in a uniform color.
///
/// Used by the widget layer to build fold-placeholder rows:
/// rows that are not present in the snapshot buffer but need to render real
/// glyphs through the same shaping pipeline as buffer text so atlas
/// rasterisation, font fallback, and ligature features behave identically.
///
/// `text` is treated as a single contiguous run with the given foreground
/// color, normal weight, and no decorations.  Per-character cell widths come
/// from the shared code point width table (narrow = 1, wide = 2); a
/// zero-width code point is given one column, because this is chrome text
/// with no cell to attach a mark to and a collapsed column would overlap its
/// neighbour.  Face
/// resolution falls back to the primary face for any character whose
/// natural face cannot be determined — sufficient for the ASCII +
/// triangle (`▶`) + ellipsis (`…`) glyphs used by the placeholder UI.
///
/// Returns a fully-shaped [`ShapedLine`] with one [`ShapedRun`] per
/// face-segmented sub-span, mirroring what `shape_visible` would produce
/// for the same text in the buffer.
#[must_use]
pub fn shape_placeholder_line(
    text: &str,
    fg: freminal_common::colors::TerminalColor,
    font_manager: &mut FontManager,
    cell_width: f32,
    ligatures: LigatureShaping,
) -> ShapedLine {
    use freminal_common::buffer_states::cursor::{ReverseVideo, StateColors};

    if text.is_empty() {
        return ShapedLine {
            runs: Vec::new(),
            line_width: LineWidth::Normal,
        };
    }

    let colors = StateColors {
        color: fg,
        background_color: freminal_common::colors::TerminalColor::DefaultBackground,
        underline_color: freminal_common::colors::TerminalColor::DefaultUnderlineColor,
        reverse_video: ReverseVideo::Off,
    };

    // Segment the text into runs by font-face boundary so glyph fallback
    // works for non-ASCII placeholder glyphs (▶, …).  All other format
    // attributes are uniform across the line.
    let style = GlyphStyle::from_format(&FontWeight::Normal, FontDecorationFlags::empty());
    let chars: Vec<char> = text.chars().collect();
    let char_widths: Vec<usize> = chars
        .iter()
        .map(|&c| match codepoint_width(c) {
            CodepointWidth::Zero | CodepointWidth::One => 1,
            CodepointWidth::Two => 2,
        })
        .collect();

    let mut runs: Vec<TextRun> = Vec::new();
    let mut run_text = String::new();
    let mut run_char_widths: Vec<usize> = Vec::new();
    let mut run_col_start: usize = 0;
    let mut run_col_count: usize = 0;
    let mut current_face = {
        let (face, _) = font_manager.resolve_glyph(chars[0], style);
        face
    };

    for (i, &ch) in chars.iter().enumerate() {
        let (face, _) = font_manager.resolve_glyph(ch, style);
        if face != current_face && !run_text.is_empty() {
            runs.push(TextRun {
                col_start: run_col_start,
                col_count: run_col_count,
                face_id: current_face,
                style,
                font_weight: FontWeight::Normal,
                font_decorations: FontDecorationFlags::empty(),
                colors,
                url: None,
                text: run_text.clone(),
                char_widths: run_char_widths.clone(),
                blink: BlinkState::None,
                concealment: Concealment::Visible,
                block: None,
            });
            run_text.clear();
            run_char_widths.clear();
            run_col_start += run_col_count;
            run_col_count = 0;
            current_face = face;
        }
        run_text.push(ch);
        run_char_widths.push(char_widths[i]);
        run_col_count += char_widths[i];
    }

    if !run_text.is_empty() {
        runs.push(TextRun {
            col_start: run_col_start,
            col_count: run_col_count,
            face_id: current_face,
            style,
            font_weight: FontWeight::Normal,
            font_decorations: FontDecorationFlags::empty(),
            colors,
            url: None,
            text: run_text,
            char_widths: run_char_widths,
            blink: BlinkState::None,
            concealment: Concealment::Visible,
            block: None,
        });
    }

    let shaped_runs = shape_runs(&runs, font_manager, cell_width, ligatures);
    ShapedLine {
        runs: shaped_runs,
        line_width: LineWidth::Normal,
    }
}

/// Shape a single `TextRun` via `harfrust`.
///
/// Composed from [`shape_run_canonical`] (the actual `harfrust` call, at
/// the canonical `col_start = 0` / pixel `cell_width = 1.0` position) and
/// [`build_shaped_run_from_template`] (rebasing to `run`'s real position and
/// attaching its metadata). This is the same composition
/// [`ShapingCache::shape_run_via_run_cache`] uses on a run-cache miss, so the
/// two paths cannot silently diverge — this one just never consults or
/// populates the cache, since callers of this function (placeholder-line
/// shaping, tests) have no `ShapingCache` to share it through (there is
/// deliberately no global/static cache state).
fn shape_single_run(
    run: &TextRun,
    font_manager: &FontManager,
    cell_width: f32,
    ligatures: LigatureShaping,
) -> ShapedRun {
    let template = shape_run_canonical(run, font_manager, ligatures, &mut GlyphScratch::default());
    shaped_run_from_template(
        run,
        &template,
        cell_width,
        font_manager.rasterization_ppem(),
    )
}

/// Rebase a run's template onto its real position and size: a block's run at
/// the block's scale, any other run at the base size.
fn shaped_run_from_template(
    run: &TextRun,
    template: &[TemplateGlyph],
    cell_width: f32,
    base_ppem: f32,
) -> ShapedRun {
    run.block.map_or_else(
        || build_shaped_run_from_template(run, template, cell_width, base_ppem),
        |block| shaped_block_run(run, block, template, cell_width, base_ppem),
    )
}

/// Shape `run` via `harfrust` at the canonical position `col_start = 0` and
/// canonical pixel cell width `1.0`, producing glyph identity data whose
/// `x_px` is exactly the glyph's column offset *within the run*, independent
/// of where the run actually sits or how wide a cell is in pixels.
///
/// Returns a plain `Vec`, not a [`GlyphTemplate`]: this is the one-time build
/// on a run-cache miss (or the whole computation on the uncached path), and
/// the caller decides whether/how to wrap it in the `Arc` a [`GlyphTemplate`]
/// requires. Converting here unconditionally would force an `Arc` allocation
/// even on [`shape_single_run`]'s uncached path, which never touches the
/// cache at all.
///
/// This is the shaping half used by both the uncached path
/// ([`shape_single_run`]) and the run-cache-miss path
/// ([`ShapingCache::shape_run_via_run_cache`]) — see
/// [`build_shaped_run_from_template`] for the rebasing half.
fn shape_run_canonical(
    run: &TextRun,
    font_manager: &FontManager,
    ligatures: LigatureShaping,
    scratch: &mut GlyphScratch,
) -> Vec<TemplateGlyph> {
    let is_emoji_face = run.face_id == FaceId::Emoji;

    // Try to shape via the cached shaper data + ShapePlan.
    // `shape_cached` builds the buffer and guesses its segment properties
    // (script, direction) itself before looking up or building the matching
    // cached `ShapePlan`.
    font_manager
        .shape_cached(run.face_id, ligatures, &run.text)
        .map_or_else(
            || {
                // No face available — produce tofu (glyph_id=0) per cell.
                build_tofu_glyphs(&run.char_widths, 0, run.face_id, 1.0)
            },
            |output| {
                // Positions are in font units; they only matter for a cell of
                // more than one code point (a width-0 entry), so the face's
                // units-per-em is looked up only for those runs.
                let shaped = ShaperOutput {
                    infos: output.glyph_infos(),
                    positions: output.glyph_positions(),
                    units_per_em: run_units_per_em(run, font_manager),
                };

                // Map shaped glyphs back to canonical column offsets.
                scratch.fill(&run.text, &run.char_widths);
                build_shaped_glyphs(
                    &shaped,
                    &run.char_widths,
                    0,
                    run.face_id,
                    is_emoji_face,
                    1.0,
                    scratch,
                )
            },
        )
}

/// The font units per em of `run`'s face, which converts the shaper's
/// positions to ems.
///
/// Positions only matter for a cell of more than one code point (a width-0
/// entry), so the face is consulted only for those runs; any other run gets
/// `1.0`.
fn run_units_per_em(run: &TextRun, font_manager: &FontManager) -> f32 {
    if run.char_widths.contains(&0) {
        font_manager
            .units_per_em(run.face_id)
            .map_or(1.0, f32::from)
    } else {
        1.0
    }
}

// ---------------------------------------------------------------------------
//  Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::test_support::{natural_widths, test_font_manager};
    use conv2::ValueFrom;
    use freminal_common::buffer_states::cluster_table::{ClusterTable, ClusterTableView};

    /// Helper: create a simple format tag covering a range.
    fn make_tag(start: usize, end: usize) -> FormatTag {
        FormatTag {
            start,
            end,
            ..FormatTag::default()
        }
    }

    /// Helper: create a bold format tag covering a range.
    fn make_bold_tag(start: usize, end: usize) -> FormatTag {
        FormatTag {
            start,
            end,
            attributes: TextAttributes::new(
                FontWeight::Bold,
                FontDecorationFlags::empty(),
                BlinkState::None,
            ),
            ..FormatTag::default()
        }
    }

    /// Helper: create a tag with a custom foreground color covering a range.
    fn make_colored_tag(
        start: usize,
        end: usize,
        color: freminal_common::colors::TerminalColor,
    ) -> FormatTag {
        FormatTag {
            start,
            end,
            colors: freminal_common::buffer_states::cursor::StateColors {
                color,
                ..Default::default()
            },
            ..FormatTag::default()
        }
    }

    /// Helper: build a minimal `TextRun` with default metadata, for the
    /// run-cache unit tests. Each character is 1 cell wide.
    fn make_run(text: &str, col_start: usize, face_id: FaceId) -> TextRun {
        let width = text.chars().count();
        TextRun {
            col_start,
            col_count: width,
            face_id,
            style: GlyphStyle::from_format(&FontWeight::Normal, FontDecorationFlags::empty()),
            font_weight: FontWeight::Normal,
            font_decorations: FontDecorationFlags::empty(),
            colors: freminal_common::buffer_states::cursor::StateColors::default(),
            url: None,
            text: text.to_string(),
            char_widths: vec![1; width],
            blink: BlinkState::None,
            concealment: Concealment::Visible,
            block: None,
        }
    }

    // -- Line splitting --

    #[test]
    fn split_empty() {
        let chars: Vec<TChar> = vec![];
        let widths = natural_widths(&chars);
        let lines = split_into_lines(&chars, &widths, 0);
        assert_eq!(lines.len(), 1); // One empty trailing line.
        assert_eq!(lines[0].0, [] as [TChar; 0]);
        assert_eq!(lines[0].1, [] as [u8; 0]);
    }

    #[test]
    fn split_single_line() {
        let chars = vec![TChar::Ascii(b'A'), TChar::Ascii(b'B')];
        let widths = natural_widths(&chars);
        let lines = split_into_lines(&chars, &widths, 0);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].0.len(), 2);
    }

    #[test]
    fn split_two_lines() {
        let chars = vec![TChar::Ascii(b'A'), TChar::NewLine, TChar::Ascii(b'B')];
        let widths = natural_widths(&chars);
        let lines = split_into_lines(&chars, &widths, 0);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].0.len(), 1);
        assert_eq!(lines[1].0.len(), 1);
    }

    #[test]
    fn split_keeps_widths_aligned_with_chars() {
        let chars = vec![
            TChar::Ascii(b'a'),
            TChar::from('中'),
            TChar::NewLine,
            TChar::NewLine,
            TChar::Ascii(b'b'),
        ];
        let widths: Vec<u8> = vec![1, 2, 0, 0, 1];
        let lines = split_into_lines(&chars, &widths, 0);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].1, [1, 2]);
        assert!(lines[1].0.is_empty() && lines[1].1.is_empty());
        assert_eq!(lines[2].1, [1]);
        for (line_chars, line_widths) in &lines {
            assert_eq!(line_chars.len(), line_widths.len());
        }
    }

    /// The expected line count only sets the allocation: a too-small, exact or
    /// too-large hint returns the same lines, and an exact one never grows.
    #[test]
    fn split_lines_do_not_depend_on_the_expected_line_count() {
        let chars = vec![
            TChar::Ascii(b'a'),
            TChar::NewLine,
            TChar::from('中'),
            TChar::NewLine,
            TChar::Ascii(b'b'),
        ];
        let widths: Vec<u8> = vec![1, 0, 2, 0, 1];
        let reference = split_into_lines(&chars, &widths, 0);
        assert_eq!(reference.len(), 3);
        for hint in [1, 3, 50] {
            let lines = split_into_lines(&chars, &widths, hint);
            assert_eq!(lines, reference, "hint {hint}");
            assert!(lines.capacity() >= hint, "hint {hint}");
        }
        assert_eq!(split_into_lines(&chars, &widths, 3).capacity(), 3);
    }

    // -- Run segmentation --

    #[test]
    fn segment_run_columns_follow_stored_widths() {
        // Both characters are narrow ASCII, but the first has a stored span
        // of 2. The format boundary starts the second run at column 2, and
        // the first run's per-character widths are the stored ones.
        let mut fm = test_font_manager();
        let chars = vec![TChar::Ascii(b'a'), TChar::Ascii(b'b')];
        let widths: Vec<u8> = vec![2, 1];
        let tags = vec![make_tag(0, 1), make_bold_tag(1, 2)];
        let runs = segment_line(
            &chars,
            &widths,
            &tags,
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].col_start, 0);
        assert_eq!(runs[0].col_count, 2);
        assert_eq!(runs[0].char_widths, vec![2]);
        assert_eq!(runs[1].col_start, 2);
        assert_eq!(runs[1].col_count, 1);
    }

    /// A long run followed by shorter ones: each run holds exactly its own
    /// text and widths, so nothing of an earlier, longer run survives in the
    /// scratch reused between runs. The scratch is per call, so segmenting the
    /// same line twice is only a determinism check, not cross-line reuse.
    #[test]
    fn segment_line_runs_do_not_leak_scratch_between_runs() {
        let mut fm = test_font_manager();
        let chars: Vec<TChar> = "abcdefghijk".chars().map(TChar::from).collect();
        let widths = natural_widths(&chars);
        // Runs split at chars 0..6, 6..9, 9..11 (long run first, shorter after).
        let tags = vec![
            make_tag(0, 6),
            make_bold_tag(6, 9),
            make_colored_tag(9, 11, freminal_common::colors::TerminalColor::Red),
        ];
        let segment = |fm: &mut _| {
            segment_line(
                &chars,
                &widths,
                &tags,
                &ClusterTableView::default(),
                0,
                80,
                fm,
            )
        };

        let first = segment(&mut fm);
        let second = segment(&mut fm);

        let texts: Vec<&str> = first.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["abcdef", "ghi", "jk"]);
        let char_widths: Vec<&[usize]> = first.iter().map(|r| r.char_widths.as_slice()).collect();
        assert_eq!(
            char_widths,
            [&[1, 1, 1, 1, 1, 1][..], &[1, 1, 1][..], &[1, 1][..]]
        );
        let cols: Vec<(usize, usize)> = first.iter().map(|r| (r.col_start, r.col_count)).collect();
        assert_eq!(cols, [(0, 6), (6, 3), (9, 2)]);

        assert_eq!(second.len(), first.len());
        for (a, b) in first.iter().zip(&second) {
            assert_eq!(a.text, b.text);
            assert_eq!(a.char_widths, b.char_widths);
            assert_eq!((a.col_start, a.col_count), (b.col_start, b.col_count));
        }
    }

    #[test]
    fn shape_visible_run_columns_follow_stored_widths_on_later_lines() {
        let mut fm = test_font_manager();
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        let mut cache = ShapingCache::new();
        let chars = vec![
            TChar::Ascii(b'z'),
            TChar::NewLine,
            TChar::Ascii(b'a'),
            TChar::Ascii(b'b'),
        ];
        let widths: Vec<u8> = vec![1, 0, 2, 1];
        let tags = vec![make_tag(0, 3), make_bold_tag(3, 4)];
        let lines = cache.shape_visible(
            &VisibleContent {
                chars: &chars,
                widths: &widths,
                tags: &tags,
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].runs.len(), 2);
        assert_eq!(lines[1].runs[1].col_start, 2);
    }

    #[test]
    fn changed_width_with_same_text_is_a_cache_miss() {
        let mut fm = test_font_manager();
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        let mut cache = ShapingCache::new();
        let chars = vec![TChar::Ascii(b'a'), TChar::Ascii(b'b')];
        let tags = vec![make_tag(0, 2)];
        for widths in [[1u8, 1], [2, 1]] {
            let _ = cache.shape_visible(
                &VisibleContent {
                    chars: &chars,
                    widths: &widths,
                    tags: &tags,
                    clusters: &ClusterTableView::default(),
                    term_width: 80,
                    line_widths: &[],
                    row_keys: VisibleRowKeys::none(),
                },
                &mut fm,
                cell_w,
                LigatureShaping::Disabled,
            );
        }
        assert_eq!(cache.stats().misses, 2, "a width change must re-shape");
        assert_eq!(cache.stats().hits, 0);
    }

    #[test]
    fn placeholder_line_widths_wide_is_two_and_mark_is_one() {
        let mut fm = test_font_manager();
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        let fg = freminal_common::colors::TerminalColor::Default;

        // The text may split across faces, so sum over every run's glyphs.
        let columns = |line: &ShapedLine| {
            line.runs
                .iter()
                .flat_map(|r| r.glyphs.iter())
                .map(|g| g.cell_width)
                .sum::<usize>()
        };

        let wide = shape_placeholder_line("中", fg, &mut fm, cell_w, LigatureShaping::Disabled);
        assert_eq!(columns(&wide), 2, "a wide CJK character takes two columns");

        // A combining mark is zero-width in the table but chrome text keeps
        // one column for it.
        let mark =
            shape_placeholder_line("\u{301}", fg, &mut fm, cell_w, LigatureShaping::Disabled);
        assert_eq!(columns(&mark), 1, "a combining mark keeps one column");

        let narrow = shape_placeholder_line("a", fg, &mut fm, cell_w, LigatureShaping::Disabled);
        assert_eq!(columns(&narrow), 1);
    }

    #[test]
    fn segment_ascii_single_run() {
        let mut fm = test_font_manager();
        let chars = vec![TChar::Ascii(b'H'), TChar::Ascii(b'i')];
        let tags = vec![make_tag(0, 10)];

        let runs = segment_line(
            &chars,
            &natural_widths(&chars),
            &tags,
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].text, "Hi");
        assert_eq!(runs[0].col_start, 0);
        assert_eq!(runs[0].col_count, 2);
        assert_eq!(runs[0].char_widths, vec![1, 1]);
    }

    #[test]
    fn hashing_a_line_does_not_depend_on_the_length_of_its_links() {
        /// Counts what is written to it.
        #[derive(Default)]
        struct CountingHasher(usize);
        impl Hasher for CountingHasher {
            fn finish(&self) -> u64 {
                0
            }
            fn write(&mut self, bytes: &[u8]) {
                self.0 += bytes.len();
            }
        }

        let bytes_hashed = |link_bytes: usize| {
            let link = Arc::new(freminal_common::buffer_states::url::Url::new(
                None,
                "a".repeat(link_bytes),
            ));
            let tags: Vec<FormatTag> = (0..300)
                .map(|column| FormatTag {
                    start: column,
                    end: column + 1,
                    url: Some(Arc::clone(&link)),
                    ..FormatTag::default()
                })
                .collect();
            let mut hasher = CountingHasher::default();
            hash_tags(&tags, 0..300, &mut hasher);
            hasher.0
        };

        assert!(bytes_hashed(1) > 0);
        assert_eq!(bytes_hashed(1), bytes_hashed(1_000_000));
    }

    #[test]
    fn segment_splits_on_format_change() {
        let mut fm = test_font_manager();
        // "AB" where A is normal and B is bold.
        let chars = vec![TChar::Ascii(b'A'), TChar::Ascii(b'B')];
        let tags = vec![make_tag(0, 1), make_bold_tag(1, 2)];

        let runs = segment_line(
            &chars,
            &natural_widths(&chars),
            &tags,
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].text, "A");
        assert_eq!(runs[0].font_weight, FontWeight::Normal);
        assert_eq!(runs[1].text, "B");
        assert_eq!(runs[1].font_weight, FontWeight::Bold);
    }

    // -- ASCII shaping --

    #[test]
    fn shape_ascii_uniform_advances() {
        let mut fm = test_font_manager();
        #[allow(clippy::cast_precision_loss)]
        let cell_w = fm.cell_width() as f32;

        let chars = vec![TChar::Ascii(b'A'), TChar::Ascii(b'B'), TChar::Ascii(b'C')];
        let tags = vec![make_tag(0, 10)];

        let runs = segment_line(
            &chars,
            &natural_widths(&chars),
            &tags,
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        let shaped = shape_runs(&runs, &fm, cell_w, LigatureShaping::Disabled);

        assert_eq!(shaped.len(), 1);
        assert_eq!(shaped[0].glyphs.len(), 3);

        // Check that glyphs are at cell-grid positions.
        for (i, g) in shaped[0].glyphs.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let expected_x = i as f32 * cell_w;
            assert!(
                (g.x_px - expected_x).abs() < f32::EPSILON,
                "glyph {i}: expected x={expected_x}, got x={}",
                g.x_px
            );
            assert_eq!(g.cell_width, 1);
            assert!(!g.is_color);
        }
    }

    // -- CJK wide character --

    #[test]
    fn shape_cjk_two_cell_advance() {
        let mut fm = test_font_manager();
        #[allow(clippy::cast_precision_loss)]
        let cell_w = fm.cell_width() as f32;

        // U+4E2D (中) is a wide CJK character, two columns.
        let chars = vec![TChar::from('中')];
        let tags = vec![make_tag(0, 10)];

        let runs = segment_line(
            &chars,
            &natural_widths(&chars),
            &tags,
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        let shaped = shape_runs(&runs, &fm, cell_w, LigatureShaping::Disabled);

        assert_eq!(shaped.len(), 1);
        assert_eq!(shaped[0].glyphs.len(), 1);
        assert_eq!(shaped[0].glyphs[0].cell_width, 2);
    }

    // -- Emoji routing --

    #[test]
    fn shape_emoji_routes_to_emoji_face() {
        let mut fm = test_font_manager();
        #[allow(clippy::cast_precision_loss)]
        let cell_w = fm.cell_width() as f32;

        // U+1F600 (😀) must route to the emoji face. With the bundled Noto
        // Color Emoji floor there is always an emoji face, so this
        // is now deterministic rather than environment-dependent.
        let chars = vec![TChar::from('😀')];
        let tags = vec![make_tag(0, 10)];

        let runs = segment_line(
            &chars,
            &natural_widths(&chars),
            &tags,
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        assert!(
            runs.iter().any(|r| r.face_id == FaceId::Emoji),
            "emoji must resolve to FaceId::Emoji (bundled Noto floor guarantees one)"
        );

        let shaped = shape_runs(&runs, &fm, cell_w, LigatureShaping::Disabled);
        assert_eq!(shaped.len(), 1);
        assert!(!shaped[0].glyphs.is_empty());
    }

    // -- Face boundary splitting --

    #[test]
    fn segment_splits_on_face_boundary() {
        let mut fm = test_font_manager();

        // "A😀B" — ASCII, emoji, ASCII.  Should produce at least 2 runs
        // (face boundary between ASCII and emoji).
        let chars = vec![TChar::Ascii(b'A'), TChar::from('😀'), TChar::Ascii(b'B')];
        let tags = vec![make_tag(0, 10)];

        let runs = segment_line(
            &chars,
            &natural_widths(&chars),
            &tags,
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        // At minimum, ASCII and emoji should be in different runs if emoji face differs.
        // On systems without emoji font, they may all fall back to the same face.
        assert!(!runs.is_empty());
    }

    // -- Cache --

    #[test]
    fn cache_hit_avoids_reshaping() {
        let mut fm = test_font_manager();
        #[allow(clippy::cast_precision_loss)]
        let cell_w = fm.cell_width() as f32;
        let mut cache = ShapingCache::new();

        let chars = vec![TChar::Ascii(b'X'), TChar::Ascii(b'Y')];
        let tags = vec![make_tag(0, 10)];

        // First call — cache miss.
        let r1 = cache.shape_visible(
            &VisibleContent {
                chars: &chars,
                widths: &natural_widths(&chars),
                tags: &tags,
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );
        assert_eq!(r1.len(), 1);

        // Second call with identical input — cache hit.
        let r2 = cache.shape_visible(
            &VisibleContent {
                chars: &chars,
                widths: &natural_widths(&chars),
                tags: &tags,
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );
        assert_eq!(r2.len(), 1);

        // Results should be identical (same glyph count).
        assert_eq!(r1[0].runs.len(), r2[0].runs.len());
    }

    #[test]
    fn cache_miss_on_changed_content() {
        let mut fm = test_font_manager();
        #[allow(clippy::cast_precision_loss)]
        let cell_w = fm.cell_width() as f32;
        let mut cache = ShapingCache::new();

        let chars1 = vec![TChar::Ascii(b'X')];
        let tags = vec![make_tag(0, 10)];

        let _ = cache.shape_visible(
            &VisibleContent {
                chars: &chars1,
                widths: &natural_widths(&chars1),
                tags: &tags,
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );

        // Change content.
        let chars2 = vec![TChar::Ascii(b'Y')];
        let r2 = cache.shape_visible(
            &VisibleContent {
                chars: &chars2,
                widths: &natural_widths(&chars2),
                tags: &tags,
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );

        // Should still produce valid output (cache miss, re-shaped).
        assert_eq!(r2.len(), 1);
        assert_eq!(r2[0].runs.len(), 1);
        assert_eq!(r2[0].runs[0].glyphs.len(), 1);
    }

    // -- Run cache --
    //
    // These drive `ShapingCache::shape_run_via_run_cache` directly (rather
    // than through `shape_visible`) to pin the run cache's key semantics and
    // generation lifecycle precisely, independent of line-level segmentation.
    // The end-to-end integration — that `shape_visible` rotates a generation
    // only on a genuine line miss — is covered separately by
    // `shaping_cache_hit_rate::a_scroll_by_one_line_reuses_unchanged_runs`.

    #[test]
    fn run_cache_hits_on_identical_key() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let run = make_run("hello", 0, FaceId::PrimaryRegular);

        let _ = cache.shape_run_via_run_cache(&run, &fm, 10.0, LigatureShaping::Disabled);
        assert_eq!(cache.stats().run_misses, 1);
        assert_eq!(cache.stats().run_hits, 0);

        let _ = cache.shape_run_via_run_cache(&run, &fm, 10.0, LigatureShaping::Disabled);
        let stats = cache.stats();
        assert_eq!(
            stats.run_hits, 1,
            "identical (face_id, ligatures, text) key must hit"
        );
        assert_eq!(stats.run_misses, 1);
    }

    #[test]
    fn run_cache_misses_when_face_id_differs() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();

        let run_a = make_run("hello", 0, FaceId::PrimaryRegular);
        let run_b = make_run("hello", 0, FaceId::PrimaryBold);

        let _ = cache.shape_run_via_run_cache(&run_a, &fm, 10.0, LigatureShaping::Disabled);
        let _ = cache.shape_run_via_run_cache(&run_b, &fm, 10.0, LigatureShaping::Disabled);

        let stats = cache.stats();
        assert_eq!(
            stats.run_misses, 2,
            "a different face_id must not hit the other face's entry"
        );
        assert_eq!(stats.run_hits, 0);
    }

    #[test]
    fn run_cache_misses_when_ligatures_differs() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();

        let run = make_run("->", 0, FaceId::PrimaryRegular);

        let _ = cache.shape_run_via_run_cache(&run, &fm, 10.0, LigatureShaping::Disabled);
        let _ = cache.shape_run_via_run_cache(&run, &fm, 10.0, LigatureShaping::Enabled);

        let stats = cache.stats();
        assert_eq!(
            stats.run_misses, 2,
            "the ligature mode must be part of the run-cache key"
        );
        assert_eq!(stats.run_hits, 0);
    }

    #[test]
    fn run_cache_misses_when_text_differs() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();

        let run_a = make_run("hello", 0, FaceId::PrimaryRegular);
        let run_b = make_run("world", 0, FaceId::PrimaryRegular);

        let _ = cache.shape_run_via_run_cache(&run_a, &fm, 10.0, LigatureShaping::Disabled);
        let _ = cache.shape_run_via_run_cache(&run_b, &fm, 10.0, LigatureShaping::Disabled);

        let stats = cache.stats();
        assert_eq!(stats.run_misses, 2, "different run text must not hit");
        assert_eq!(stats.run_hits, 0);
    }

    /// Regression for a real reachable case, not just a synthetic fixture:
    /// [`TextRun::text`] is built by `tchar_to_char`, which keeps only the
    /// FIRST Unicode scalar of a `TChar::Utf8` grapheme cluster (see that
    /// function's doc). Two different grapheme clusters that happen to
    /// share a first scalar therefore produce byte-identical `text` while
    /// the stored cell widths differ between the two
    /// clusters — e.g. a base character alone versus the same base
    /// character combined with a wide combining mark. `run_a`/`run_b` below
    /// stand in for exactly that: identical `(face_id, ligatures, text)` but
    /// genuinely different `char_widths`, built directly (via `TextRun`
    /// struct-update over [`make_run`], the same pattern
    /// `run_cache_hit_never_leaks_prior_metadata` below uses) rather than
    /// through `segment_line`, so this test pins the run-cache key contract
    /// independent of grapheme segmentation. Before `char_widths` joined
    /// the run-cache identity, `run_b` would incorrectly hit `run_a`'s cached
    /// template and inherit its `cell_width`, corrupting `run_b`'s
    /// cell-grid layout.
    #[test]
    fn run_cache_misses_when_char_widths_differ_for_identical_text() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();

        let run_a = make_run("e", 0, FaceId::PrimaryRegular);
        assert_eq!(run_a.char_widths, vec![1]);
        let run_b = TextRun {
            char_widths: vec![2],
            col_count: 2,
            ..make_run("e", 0, FaceId::PrimaryRegular)
        };

        let shaped_a = cache.shape_run_via_run_cache(&run_a, &fm, 10.0, LigatureShaping::Disabled);
        assert_eq!(cache.stats().run_misses, 1);

        let shaped_b = cache.shape_run_via_run_cache(&run_b, &fm, 10.0, LigatureShaping::Disabled);
        let stats = cache.stats();
        assert_eq!(
            stats.run_misses, 2,
            "same (face_id, ligatures, text) but different char_widths \
             must not hit the run cache"
        );
        assert_eq!(stats.run_hits, 0);

        assert_eq!(shaped_a.glyphs.len(), 1);
        assert_eq!(shaped_b.glyphs.len(), 1);
        assert_eq!(
            shaped_a.glyphs[0].cell_width, 1,
            "run_a's own glyph must keep its own width"
        );
        assert_eq!(
            shaped_b.glyphs[0].cell_width, 2,
            "run_b's own glyph must keep its own width (2), not leak \
             run_a's cached width (1)"
        );
    }

    #[test]
    fn run_cache_hit_never_leaks_prior_metadata() {
        use freminal_common::buffer_states::fonts::FontDecorations;

        let fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let cell_w = 10.0;

        let run_a = make_run("hi", 0, FaceId::PrimaryRegular);
        let _ = cache.shape_run_via_run_cache(&run_a, &fm, cell_w, LigatureShaping::Disabled);
        assert_eq!(cache.stats().run_misses, 1);

        // Same (face_id, ligatures, text) as `run_a`, but every field NOT
        // covered by `RunKey` differs: style, font_weight, colors,
        // decorations, URL, blink, and col_start.
        let mut decorations = FontDecorationFlags::empty();
        decorations.insert(FontDecorations::Underline);
        let style_b = GlyphStyle::from_format(&FontWeight::Bold, decorations);
        let run_b = TextRun {
            col_start: 7,
            style: style_b,
            font_weight: FontWeight::Bold,
            colors: freminal_common::buffer_states::cursor::StateColors {
                color: freminal_common::colors::TerminalColor::Blue,
                ..Default::default()
            },
            font_decorations: decorations,
            url: Some(Arc::new(freminal_common::buffer_states::url::Url::new(
                None,
                "https://example.invalid".to_string(),
            ))),
            blink: BlinkState::Slow,
            concealment: Concealment::Visible,
            ..make_run("hi", 7, FaceId::PrimaryRegular)
        };

        let shaped_b =
            cache.shape_run_via_run_cache(&run_b, &fm, cell_w, LigatureShaping::Disabled);
        let stats = cache.stats();
        assert_eq!(
            stats.run_hits, 1,
            "same (face_id, ligatures, text) must hit the run cache"
        );
        assert_eq!(
            stats.run_misses, 1,
            "a run-cache hit must not call harfrust again"
        );

        // The hit must carry run_b's OWN metadata, never run_a's.
        assert_eq!(shaped_b.style, style_b);
        assert_eq!(shaped_b.font_weight, FontWeight::Bold);
        assert_eq!(
            shaped_b.colors.color,
            freminal_common::colors::TerminalColor::Blue
        );
        assert_eq!(shaped_b.font_decorations, decorations);
        assert_eq!(shaped_b.blink, BlinkState::Slow);
        assert_eq!(
            shaped_b.url.as_ref().map(|u| u.url.as_str()),
            Some("https://example.invalid")
        );
        assert_eq!(shaped_b.col_start, 7);

        // And the glyph position must be rebased to run_b's col_start (7),
        // never reused verbatim from run_a's col_start (0). Exact equality
        // is correct (not a tolerance): this is the identical
        // `(template_x_px + col_start) * cell_width` arithmetic performed
        // in `build_shaped_run_from_template`.
        let expected_x = 7.0 * cell_w;
        #[allow(clippy::float_cmp)]
        {
            assert_eq!(
                shaped_b.glyphs[0].x_px, expected_x,
                "glyph position must rebase to the new col_start"
            );
        }
    }

    // -- Differential regression: cached-hit output vs. uncached
    // `shape_single_run` output, field-by-field --
    //
    // These compare two independently-computed PRODUCTION outputs rather
    // than reimplementing any shaping math: `expected` always comes from
    // `shape_single_run` (the uncached path, never touches `RunCache`), and
    // `actual` always comes from a genuine run-cache HIT that rebases a
    // template originally built for a DIFFERENT run (different col_start
    // and, where noted, a different pixel `cell_width`). Exact equality
    // (`==`, not a tolerance) is correct here because both paths perform the
    // identical `(template_x_px + col_start) * cell_width` arithmetic in
    // `build_shaped_run_from_template` — any mismatch is a real defect.

    /// Assert two `ShapedGlyph`s are identical in every field.
    fn assert_glyph_fields_eq(actual: &ShapedGlyph, expected: &ShapedGlyph, ctx: &str) {
        assert_eq!(actual.glyph_id, expected.glyph_id, "{ctx}: glyph_id");
        assert_eq!(actual.x_px, expected.x_px, "{ctx}: x_px");
        assert_eq!(actual.y_offset, expected.y_offset, "{ctx}: y_offset");
        assert_eq!(actual.face_id, expected.face_id, "{ctx}: face_id");
        assert_eq!(actual.is_color, expected.is_color, "{ctx}: is_color");
        assert_eq!(actual.cell_width, expected.cell_width, "{ctx}: cell_width");
        assert_eq!(
            actual.source_char, expected.source_char,
            "{ctx}: source_char"
        );
    }

    /// Assert two `ShapedRun`s (produced via different code paths) are
    /// identical: every metadata field, and every glyph in order.
    fn assert_shaped_runs_eq(actual: &ShapedRun, expected: &ShapedRun, ctx: &str) {
        assert_eq!(actual.col_start, expected.col_start, "{ctx}: col_start");
        assert_eq!(actual.style, expected.style, "{ctx}: style");
        assert_eq!(
            actual.font_weight, expected.font_weight,
            "{ctx}: font_weight"
        );
        assert_eq!(
            actual.font_decorations, expected.font_decorations,
            "{ctx}: font_decorations"
        );
        assert_eq!(actual.colors, expected.colors, "{ctx}: colors");
        assert_eq!(actual.url, expected.url, "{ctx}: url");
        assert_eq!(actual.blink, expected.blink, "{ctx}: blink");
        assert_eq!(
            actual.glyphs.len(),
            expected.glyphs.len(),
            "{ctx}: glyph count"
        );
        for (i, (a, e)) in actual.glyphs.iter().zip(expected.glyphs.iter()).enumerate() {
            assert_glyph_fields_eq(a, e, &format!("{ctx}: glyph {i}"));
        }
    }

    #[test]
    fn run_cache_hit_matches_uncached_shape_for_ascii_at_nonzero_position() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();

        // Populate the cache from a run at one position and pixel cell width...
        let run_a = make_run("hello world", 2, FaceId::PrimaryRegular);
        let _ = cache.shape_run_via_run_cache(&run_a, &fm, 8.0, LigatureShaping::Disabled);

        // ...then hit it from a DIFFERENT run (same face/ligatures/text) at a
        // different col_start and a different (non-1.0) pixel cell_width.
        let run_b = make_run("hello world", 17, FaceId::PrimaryRegular);
        let cell_w_b = 13.5;
        let actual =
            cache.shape_run_via_run_cache(&run_b, &fm, cell_w_b, LigatureShaping::Disabled);
        assert_eq!(
            cache.stats().run_hits,
            1,
            "run_b must hit run_a's cached template"
        );

        let expected = shape_single_run(&run_b, &fm, cell_w_b, LigatureShaping::Disabled);
        assert_shaped_runs_eq(&actual, &expected, "ascii nonzero col_start/cell_width");
    }

    #[test]
    fn run_cache_hit_matches_uncached_shape_for_ligature_text() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();

        let run_a = make_run("->", 0, FaceId::PrimaryRegular);
        let _ = cache.shape_run_via_run_cache(&run_a, &fm, 10.0, LigatureShaping::Enabled);

        let run_b = make_run("->", 4, FaceId::PrimaryRegular);
        let cell_w_b = 12.0;
        let actual = cache.shape_run_via_run_cache(&run_b, &fm, cell_w_b, LigatureShaping::Enabled);
        assert_eq!(
            cache.stats().run_hits,
            1,
            "run_b must hit run_a's cached ligature template"
        );

        let expected = shape_single_run(&run_b, &fm, cell_w_b, LigatureShaping::Enabled);
        assert_shaped_runs_eq(&actual, &expected, "ligature text with ligatures enabled");
    }

    #[test]
    fn run_cache_hit_matches_uncached_shape_for_wide_unicode_text() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();

        // U+4E2D (中): a single wide CJK character, two columns. The
        // shared `make_run` helper assumes 1-wide chars, so build these
        // directly with the correct `char_widths`/`col_count`.
        let run_a = TextRun {
            char_widths: vec![2],
            col_count: 2,
            ..make_run("中", 3, FaceId::PrimaryRegular)
        };
        let _ = cache.shape_run_via_run_cache(&run_a, &fm, 9.0, LigatureShaping::Disabled);

        let run_b = TextRun {
            char_widths: vec![2],
            col_count: 2,
            ..make_run("中", 11, FaceId::PrimaryRegular)
        };
        let cell_w_b = 14.25;
        let actual =
            cache.shape_run_via_run_cache(&run_b, &fm, cell_w_b, LigatureShaping::Disabled);
        assert_eq!(
            cache.stats().run_hits,
            1,
            "run_b must hit run_a's cached wide-glyph template"
        );

        let expected = shape_single_run(&run_b, &fm, cell_w_b, LigatureShaping::Disabled);
        assert_shaped_runs_eq(&actual, &expected, "wide unicode cluster/cell widths");

        // Sanity: this genuinely exercises the wide-glyph path (not a
        // silent fallback to width 1).
        assert_eq!(expected.glyphs.len(), 1);
        assert_eq!(
            expected.glyphs[0].cell_width, 2,
            "wide char must occupy 2 cells"
        );
    }

    #[test]
    fn run_cache_quiet_lookups_do_not_evict_prior_generation() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let run = make_run("alpha", 0, FaceId::PrimaryRegular);

        // "Call 1": miss-bearing — rotates once, then shapes `run` into the
        // new current generation.
        cache.run_cache.rotate();
        let _ = cache.shape_run_via_run_cache(&run, &fm, 10.0, LigatureShaping::Disabled);
        assert_eq!(cache.stats().run_misses, 1);

        // "Call 2": quiet. A quiet `shape_visible` call never touches
        // `run_cache` at all (every line hits the line-level cache), so it
        // is modeled here by doing nothing — no `rotate()`, no lookup.

        // "Call 3": miss-bearing again. Because call 2 never rotated, `run`'s
        // template must still be reachable: it becomes `previous` when call
        // 3 rotates `current` (still holding it from call 1).
        cache.run_cache.rotate();
        let _ = cache.shape_run_via_run_cache(&run, &fm, 10.0, LigatureShaping::Disabled);
        let stats = cache.stats();
        assert_eq!(
            stats.run_hits, 1,
            "a generation must survive an intervening quiet call"
        );
        assert_eq!(stats.run_misses, 1);
    }

    #[test]
    fn run_cache_third_miss_bearing_generation_evicts_the_first() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let run = make_run("alpha", 0, FaceId::PrimaryRegular);
        let other = make_run("beta", 0, FaceId::PrimaryRegular);

        // Generation 1: shape `run`.
        cache.run_cache.rotate();
        let _ = cache.shape_run_via_run_cache(&run, &fm, 10.0, LigatureShaping::Disabled);

        // Generation 2: shape something else. `run` is not looked up here,
        // so it survives only as the (now) `previous` generation.
        cache.run_cache.rotate();
        let _ = cache.shape_run_via_run_cache(&other, &fm, 10.0, LigatureShaping::Disabled);

        // Generation 3: rotates again. Generation 1 (which held `run`) is now
        // neither `current` nor `previous` — bounded to two generations, it
        // must be gone.
        cache.run_cache.rotate();
        let _ = cache.shape_run_via_run_cache(&run, &fm, 10.0, LigatureShaping::Disabled);

        let stats = cache.stats();
        assert_eq!(
            stats.run_misses, 3,
            "generation 1's entry for `run` must be evicted by generation 3's rotation"
        );
        assert_eq!(stats.run_hits, 0);
    }

    #[test]
    fn run_cache_duplicate_runs_in_the_same_call_hit_the_current_generation() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let run_row1 = make_run("same text", 0, FaceId::PrimaryRegular);
        let run_row2 = make_run("same text", 0, FaceId::PrimaryRegular);

        cache.run_cache.rotate();
        let _ = cache.shape_run_via_run_cache(&run_row1, &fm, 10.0, LigatureShaping::Disabled);
        let _ = cache.shape_run_via_run_cache(&run_row2, &fm, 10.0, LigatureShaping::Disabled);

        let stats = cache.stats();
        assert_eq!(
            stats.run_hits, 1,
            "the second identical row must hit the first row's entry, \
             freshly inserted into the SAME call's current generation"
        );
        assert_eq!(stats.run_misses, 1);
    }

    #[test]
    fn clear_invalidates_run_cache() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let run = make_run("hello", 0, FaceId::PrimaryRegular);

        cache.run_cache.rotate();
        let _ = cache.shape_run_via_run_cache(&run, &fm, 10.0, LigatureShaping::Disabled);
        let _ = cache.shape_run_via_run_cache(&run, &fm, 10.0, LigatureShaping::Disabled);
        assert_eq!(cache.stats().run_hits, 1);

        cache.clear();

        // `clear()` must drop both run-cache generations, not
        // just the line cache — a font rebuild can reuse a `FaceId` for
        // entirely different font data.
        let _ = cache.shape_run_via_run_cache(&run, &fm, 10.0, LigatureShaping::Disabled);
        assert_eq!(
            cache.stats().run_misses,
            2,
            "clear() must invalidate cached run templates"
        );
    }

    #[test]
    fn reset_stats_preserves_run_cache_entries() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let run = make_run("hello", 0, FaceId::PrimaryRegular);

        cache.run_cache.rotate();
        let _ = cache.shape_run_via_run_cache(&run, &fm, 10.0, LigatureShaping::Disabled);
        assert_eq!(cache.stats().run_misses, 1);

        cache.reset_stats();
        assert_eq!(cache.stats(), ShapingCacheStats::default());

        // The cached template must still be there — reset_stats zeroes only
        // the tally, per its own contract (mirroring the line cache).
        let _ = cache.shape_run_via_run_cache(&run, &fm, 10.0, LigatureShaping::Disabled);
        let stats = cache.stats();
        assert_eq!(
            stats.run_hits, 1,
            "reset_stats must not clear cached run templates"
        );
        assert_eq!(stats.run_misses, 0);
    }

    fn collision_key<'a>(text: &'a str, widths: &'a [usize]) -> RunKey<'a> {
        RunKey {
            face_id: FaceId::PrimaryRegular,
            ligatures: LigatureShaping::Disabled,
            sizing: None,
            text,
            char_widths: widths,
        }
    }

    /// Two different runs stored under one explicit hash value must stay
    /// separate: candidates are matched by structural equality, in both
    /// generations and across a promotion.
    #[test]
    fn run_cache_hash_collision_keeps_entries_separate() {
        let mut cache = RunCache::default();
        let (key_a, key_b) = (collision_key("a", &[1]), collision_key("b", &[1]));
        let template_a: GlyphTemplate = Arc::from(Vec::new());
        let template_b: GlyphTemplate = Arc::from(Vec::new());
        cache.insert(7, &key_a, Arc::clone(&template_a));
        cache.insert(7, &key_b, Arc::clone(&template_b));

        let found_a = cache.get(7, &key_a).expect("a is cached");
        let found_b = cache.get(7, &key_b).expect("b is cached");
        assert!(Arc::ptr_eq(&found_a, &template_a));
        assert!(Arc::ptr_eq(&found_b, &template_b));
        assert!(
            cache.get(7, &collision_key("c", &[1])).is_none(),
            "a third identity under the same hash must miss"
        );

        // Promote one colliding entry; the other must stay reachable.
        cache.rotate();
        let promoted_b = cache.get(7, &key_b).expect("b is promoted");
        assert!(Arc::ptr_eq(&promoted_b, &template_b));
        assert_eq!(cache.current.len(), 1);
        let still_a = cache.get(7, &key_a).expect("a is still previous");
        assert!(Arc::ptr_eq(&still_a, &template_a));
        assert!(cache.previous.is_empty(), "promotion moves, not copies");
        assert_eq!(cache.current.len(), 2);

        // Entries promoted by move survive the next rotation.
        cache.rotate();
        assert!(cache.get(7, &key_b).is_some(), "b survives the rotation");
        assert!(cache.get(7, &key_a).is_some(), "a survives the rotation");
    }

    // -- Ligature-breaking conditions --

    #[test]
    fn color_change_mid_sequence_breaks_into_separate_runs() {
        // "->" where '-' is red and '>' is default — must be two separate runs
        // so no ligature can form across the color boundary.
        let mut fm = test_font_manager();
        let chars = vec![TChar::Ascii(b'-'), TChar::Ascii(b'>')];
        let tags = vec![
            make_colored_tag(0, 1, freminal_common::colors::TerminalColor::Red),
            make_tag(1, 2),
        ];

        let runs = segment_line(
            &chars,
            &natural_widths(&chars),
            &tags,
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        assert_eq!(runs.len(), 2, "color change must break the run");
        assert_eq!(runs[0].text, "-");
        assert_eq!(runs[1].text, ">");
    }

    #[test]
    fn style_change_mid_sequence_breaks_into_separate_runs() {
        // "->" where '-' is bold and '>' is normal — two separate runs.
        let mut fm = test_font_manager();
        let chars = vec![TChar::Ascii(b'-'), TChar::Ascii(b'>')];
        let tags = vec![make_bold_tag(0, 1), make_tag(1, 2)];

        let runs = segment_line(
            &chars,
            &natural_widths(&chars),
            &tags,
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        assert_eq!(runs.len(), 2, "style change must break the run");
        assert_eq!(runs[0].text, "-");
        assert_eq!(runs[1].text, ">");
    }

    #[test]
    fn line_boundary_prevents_cross_line_ligature() {
        // "-\n>" — the '-' and '>' are on different lines so they cannot ligate.
        let chars = vec![TChar::Ascii(b'-'), TChar::NewLine, TChar::Ascii(b'>')];
        let widths = natural_widths(&chars);
        let lines = split_into_lines(&chars, &widths, 0);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].0.len(), 1, "first line has just '-'");
        assert_eq!(lines[1].0.len(), 1, "second line has just '>'");
        // Each line is shaped independently, so no ligature can span them.
    }

    #[test]
    fn same_format_sequence_stays_in_one_run() {
        // "->" with same format — must stay in one run so ligature CAN form.
        let mut fm = test_font_manager();
        let chars = vec![TChar::Ascii(b'-'), TChar::Ascii(b'>')];
        let tags = vec![make_tag(0, 10)];

        let runs = segment_line(
            &chars,
            &natural_widths(&chars),
            &tags,
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        assert_eq!(runs.len(), 1, "same-format run should not be broken");
        assert_eq!(runs[0].text, "->");
    }

    #[test]
    fn background_color_change_breaks_run() {
        // "->" where '-' has a colored background and '>' has default — two runs.
        let mut fm = test_font_manager();
        let chars = vec![TChar::Ascii(b'-'), TChar::Ascii(b'>')];
        let tags = vec![
            FormatTag {
                start: 0,
                end: 1,
                colors: freminal_common::buffer_states::cursor::StateColors {
                    background_color: freminal_common::colors::TerminalColor::Blue,
                    ..Default::default()
                },
                ..FormatTag::default()
            },
            make_tag(1, 2),
        ];

        let runs = segment_line(
            &chars,
            &natural_widths(&chars),
            &tags,
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        assert_eq!(runs.len(), 2, "background color change must break the run");
    }

    /// A tag over `start..end` whose text is concealed.
    fn concealed_tag(start: usize, end: usize) -> FormatTag {
        let mut tag = make_tag(start, end);
        tag.attributes.set_concealment(Concealment::Concealed);
        tag
    }

    #[test]
    fn concealment_change_breaks_run_so_a_ligature_cannot_span_it() {
        // "->" with only '-' concealed: two runs, so the pair is shaped apart
        // and a ligature cannot draw the concealed half.
        let mut fm = test_font_manager();
        let chars = vec![TChar::Ascii(b'-'), TChar::Ascii(b'>')];
        let tags = vec![concealed_tag(0, 1), make_tag(1, 2)];

        let runs = segment_line(
            &chars,
            &natural_widths(&chars),
            &tags,
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        assert_eq!(runs.len(), 2, "concealment change must break the run");
        assert_eq!(runs[0].concealment, Concealment::Concealed);
        assert_eq!(runs[0].text, "-");
        assert_eq!(runs[1].concealment, Concealment::Visible);
        assert_eq!(runs[1].text, ">");
    }

    #[test]
    fn a_shaped_run_carries_its_concealment() {
        let mut fm = test_font_manager();
        let chars = vec![TChar::Ascii(b'a'), TChar::Ascii(b'b'), TChar::Ascii(b'c')];
        let widths = vec![1_u8; chars.len()];
        let tags = vec![make_tag(0, 1), concealed_tag(1, 2), make_tag(2, 3)];
        let epochs = vec![1];
        let line_widths = vec![LineWidth::Normal];
        let cell_width = f32::from(u16::try_from(fm.cell_width()).unwrap());
        let lines = ShapingCache::new().shape_visible(
            &VisibleContent {
                chars: &chars,
                widths: &widths,
                tags: &tags,
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &line_widths,
                row_keys: VisibleRowKeys::new(
                    freminal_common::buffer_states::row_number::RowNumber::ZERO,
                    &epochs,
                ),
            },
            &mut fm,
            cell_width,
            LigatureShaping::Disabled,
        );
        let states: Vec<(usize, Concealment)> = lines[0]
            .runs
            .iter()
            .map(|run| (run.col_start, run.concealment))
            .collect();
        assert_eq!(
            states,
            [
                (0, Concealment::Visible),
                (1, Concealment::Concealed),
                (2, Concealment::Visible)
            ]
        );
    }

    // -- Bundled-font ligature smoke test --

    /// Shape `text` as a single same-format ASCII run through the REAL bundled
    /// font and return the sequence of shaped glyph IDs.
    ///
    /// Unlike the `build_glyphs_*` tests (which feed synthetic `GlyphInfo`
    /// fixtures), this drives the actual shaping pipeline against the bundled
    /// default face, so it observes whether the font's `calt` table actually
    /// rewrites glyphs for ligating sequences.
    fn bundled_glyph_ids(text: &str, ligatures: LigatureShaping) -> Vec<u16> {
        let mut fm = test_font_manager();
        #[allow(clippy::cast_precision_loss)]
        let cell_w = fm.cell_width() as f32;

        let chars: Vec<TChar> = text.bytes().map(TChar::Ascii).collect();
        let tags = vec![make_tag(0, text.len())];

        let runs = segment_line(
            &chars,
            &natural_widths(&chars),
            &tags,
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        // A same-format ASCII run must stay a single run so a ligature can form.
        assert_eq!(runs.len(), 1, "`{text}` should be one run");

        let shaped = shape_runs(&runs, &fm, cell_w, ligatures);
        assert_eq!(shaped.len(), 1);
        shaped[0].glyphs.iter().map(|g| g.glyph_id).collect()
    }

    /// Regression guard: the bundled default font must actually form ligatures
    /// under `LigatureShaping::Enabled`.
    ///
    /// This is the test that would have caught the `MesloLGS`
    /// "ligature-feature-on-but-font-has-no-ligatures" bug that motivated the
    /// `CaskaydiaCove` swap. It loads the *real* bundled face and
    /// asserts that known ligating sequences are shaped to a *different* set of
    /// glyphs with ligatures on than with ligatures off.
    ///
    /// `CaskaydiaCove` (like `Cascadia Code`) implements its coding ligatures via
    /// `calt` chaining-contextual substitution into dedicated "ligature piece"
    /// glyphs rather than a many-to-one ligature collapse — so the glyph
    /// *count* is unchanged but the glyph *IDs* change. Asserting on
    /// "IDs differ" (not on specific IDs, which are font-version-specific, nor
    /// on glyph-count reduction, which this font does not do) is the
    /// non-brittle way to prove the feature fired.
    ///
    /// It fails if the bundled font is ever swapped back to a non-ligating face
    /// such as `MesloLGS`, or to the `CaskaydiaMono` variant (which strips
    /// `calt`): in those fonts the glyphs are identical regardless of the
    /// ligature mode.
    #[test]
    fn bundled_font_forms_ligatures() {
        for seq in ["->", "=>", "==="] {
            let with_lig = bundled_glyph_ids(seq, LigatureShaping::Enabled);
            let without_lig = bundled_glyph_ids(seq, LigatureShaping::Disabled);

            // The ligature feature must have changed the shaping output. If the
            // bundled font has no `calt` coverage (Meslo, CaskaydiaMono), the
            // two would be identical.
            assert_ne!(
                with_lig, without_lig,
                "`{seq}`: bundled font shaped to identical glyphs with \
                 ligatures ON ({with_lig:?}) and OFF ({without_lig:?}) — the \
                 `calt` feature did not fire. The bundled font may have lost \
                 its ligature coverage."
            );
        }
    }

    // --- cached-plan output-identity vs an uncached one-shot shape ---

    /// One shaped glyph's full identity: glyph id, source cluster, and the
    /// positional data (advances + offsets). Positions are included because
    /// `kern` is always force-enabled in the feature list, so a plan-caching
    /// regression could change advances/offsets without changing glyph ids —
    /// comparing ids alone would miss it.
    type GlyphIdentity = (u16, u32, i32, i32, i32, i32);

    /// Collect the full per-glyph identity (id, cluster, x/y advance, x/y
    /// offset) from a shaped `harfrust::Buffer`.
    fn glyph_identities(output: &harfrust::Buffer) -> Vec<GlyphIdentity> {
        let infos = output.glyph_infos();
        let positions = output.glyph_positions();
        infos
            .iter()
            .zip(positions.iter())
            .map(|(info, pos)| {
                (
                    u16::value_from(info.glyph_id).unwrap_or(0),
                    info.cluster,
                    pos.x_advance,
                    pos.y_advance,
                    pos.x_offset,
                    pos.y_offset,
                )
            })
            .collect()
    }

    /// Shape `text` as a single same-format run via an uncached, one-shot
    /// harfrust reference path — bypassing `FontManager`'s shaper/plan
    /// caches entirely by building the `Font` and `ShaperFont`
    /// directly from the raw bytes and letting harfrust compile a throwaway
    /// plan — for comparison against the cached `shape_cached` path.
    fn shape_uncached_reference(
        text: &str,
        face_id: FaceId,
        fm: &FontManager,
        ligatures: LigatureShaping,
    ) -> Vec<GlyphIdentity> {
        let bytes = fm.face_data(face_id).expect("face must be loaded");
        let index: u32 = fm
            .face_index(face_id)
            .and_then(|i| u32::value_from(i).ok())
            .expect("face index must be loaded and fit in u32");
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
        glyph_identities(&buffer)
    }

    /// Shape `text` through the cached `shape_cached` path (the same
    /// entry point `shape_single_run` uses in production), returning the
    /// same per-glyph identity sequence for comparison.
    fn shape_via_cached_path(
        text: &str,
        face_id: FaceId,
        fm: &FontManager,
        ligatures: LigatureShaping,
    ) -> Vec<GlyphIdentity> {
        let output = fm
            .shape_cached(face_id, ligatures, text)
            .expect("shape_cached must succeed for a loaded face");
        glyph_identities(&output)
    }

    /// Regression guard for the core claim of the plan cache: caching the
    /// `harfrust::Font` and the compiled `ShapePlan` and shaping with the cached
    /// plan must produce IDENTICAL output — glyph ids, source clusters, AND
    /// positional data (advances + offsets) — to an uncached one-shot shape
    /// (see `shape_uncached_reference`) for every kind of content the
    /// terminal renderer shapes: plain Latin text, ligating/contextual
    /// sequences, a CJK (wide) character, and an emoji (routed to a different
    /// face entirely). Positions are asserted because `kern` is always enabled,
    /// so a plan-caching regression could shift advances without touching
    /// glyph ids. If this test ever fails, the perf change altered
    /// rendering, which is the one thing it must never do.
    #[test]
    fn cached_plan_shape_matches_uncached_shape_for_mixed_content() {
        let fm = test_font_manager();

        let samples: &[(&str, FaceId, LigatureShaping)] = &[
            (
                "Hello, world!",
                FaceId::PrimaryRegular,
                LigatureShaping::Disabled,
            ),
            ("->", FaceId::PrimaryRegular, LigatureShaping::Enabled),
            ("!=", FaceId::PrimaryRegular, LigatureShaping::Enabled),
            ("中", FaceId::PrimaryRegular, LigatureShaping::Disabled),
        ];

        for &(text, face_id, ligatures) in samples {
            let uncached = shape_uncached_reference(text, face_id, &fm, ligatures);
            let cached = shape_via_cached_path(text, face_id, &fm, ligatures);
            assert_eq!(
                uncached, cached,
                "`{text}` ({ligatures:?}): cached-plan shape output \
                 must match the uncached one-shot shape output exactly"
            );
        }

        // Emoji routes to a different face (FaceId::Emoji) entirely — the
        // bundled Noto Color Emoji floor guarantees one is
        // always loaded, so this is deterministic across hosts.
        let uncached_emoji =
            shape_uncached_reference("😀", FaceId::Emoji, &fm, LigatureShaping::Disabled);
        let cached_emoji =
            shape_via_cached_path("😀", FaceId::Emoji, &fm, LigatureShaping::Disabled);
        assert_eq!(
            uncached_emoji, cached_emoji,
            "emoji: cached-plan shape output must match the uncached one-shot \
             shape output exactly"
        );
    }

    /// One golden corpus entry: the exact shaped output for `text` with
    /// ligatures OFF and ON.
    struct GoldenCase {
        text: &'static str,
        off: &'static [GlyphIdentity],
        on: &'static [GlyphIdentity],
    }

    /// Golden shaping output for the bundled `CaskaydiaCove` regular face.
    /// Tuples are `(glyph_id, cluster, x_advance, y_advance, x_offset,
    /// y_offset)`.
    const GOLDEN_BUNDLED_SHAPING: &[GoldenCase] = &[
        GoldenCase {
            text: "hello world",
            off: &[
                (76, 0, 1200, 0, 0, 0),
                (73, 1, 1200, 0, 0, 0),
                (80, 2, 1200, 0, 0, 0),
                (80, 3, 1200, 0, 0, 0),
                (83, 4, 1200, 0, 0, 0),
                (4, 5, 1200, 0, 0, 0),
                (91, 6, 1200, 0, 0, 0),
                (83, 7, 1200, 0, 0, 0),
                (86, 8, 1200, 0, 0, 0),
                (80, 9, 1200, 0, 0, 0),
                (72, 10, 1200, 0, 0, 0),
            ],
            on: &[
                (76, 0, 1200, 0, 0, 0),
                (73, 1, 1200, 0, 0, 0),
                (80, 2, 1200, 0, 0, 0),
                (80, 3, 1200, 0, 0, 0),
                (83, 4, 1200, 0, 0, 0),
                (4, 5, 1200, 0, 0, 0),
                (91, 6, 1200, 0, 0, 0),
                (83, 7, 1200, 0, 0, 0),
                (86, 8, 1200, 0, 0, 0),
                (80, 9, 1200, 0, 0, 0),
                (72, 10, 1200, 0, 0, 0),
            ],
        },
        GoldenCase {
            text: "->",
            off: &[(17, 0, 1200, 0, 0, 0), (34, 1, 1200, 0, 0, 0)],
            on: &[(13760, 0, 1200, 0, 0, 0), (14040, 1, 1200, 0, 0, 0)],
        },
        GoldenCase {
            text: "!=",
            off: &[(5, 0, 1200, 0, 0, 0), (33, 1, 1200, 0, 0, 0)],
            on: &[(13730, 0, 1200, 0, 0, 0), (14096, 1, 1200, 0, 0, 0)],
        },
        GoldenCase {
            text: "===",
            off: &[
                (33, 0, 1200, 0, 0, 0),
                (33, 1, 1200, 0, 0, 0),
                (33, 2, 1200, 0, 0, 0),
            ],
            on: &[
                (13977, 0, 1200, 0, 0, 0),
                (14096, 1, 1200, 0, 0, 0),
                (14096, 2, 1200, 0, 0, 0),
            ],
        },
        GoldenCase {
            text: "<=>",
            off: &[
                (32, 0, 1200, 0, 0, 0),
                (33, 1, 1200, 0, 0, 0),
                (34, 2, 1200, 0, 0, 0),
            ],
            on: &[
                (14046, 0, 1200, 0, 0, 0),
                (14026, 1, 1200, 0, 0, 0),
                (14034, 2, 1200, 0, 0, 0),
            ],
        },
        GoldenCase {
            text: "www",
            off: &[
                (91, 0, 1200, 0, 0, 0),
                (91, 1, 1200, 0, 0, 0),
                (91, 2, 1200, 0, 0, 0),
            ],
            on: &[
                (12848, 0, 1200, 0, 0, 0),
                (14096, 1, 1200, 0, 0, 0),
                (14096, 2, 1200, 0, 0, 0),
            ],
        },
        GoldenCase {
            text: "fn main() {}",
            off: &[
                (74, 0, 1200, 0, 0, 0),
                (82, 1, 1200, 0, 0, 0),
                (4, 2, 1200, 0, 0, 0),
                (81, 3, 1200, 0, 0, 0),
                (69, 4, 1200, 0, 0, 0),
                (77, 5, 1200, 0, 0, 0),
                (82, 6, 1200, 0, 0, 0),
                (12, 7, 1200, 0, 0, 0),
                (13, 8, 1200, 0, 0, 0),
                (4, 9, 1200, 0, 0, 0),
                (95, 10, 1200, 0, 0, 0),
                (97, 11, 1200, 0, 0, 0),
            ],
            on: &[
                (74, 0, 1200, 0, 0, 0),
                (82, 1, 1200, 0, 0, 0),
                (4, 2, 1200, 0, 0, 0),
                (81, 3, 1200, 0, 0, 0),
                (69, 4, 1200, 0, 0, 0),
                (77, 5, 1200, 0, 0, 0),
                (82, 6, 1200, 0, 0, 0),
                (12, 7, 1200, 0, 0, 0),
                (13, 8, 1200, 0, 0, 0),
                (4, 9, 1200, 0, 0, 0),
                (95, 10, 1200, 0, 0, 0),
                (97, 11, 1200, 0, 0, 0),
            ],
        },
        GoldenCase {
            text: "|>",
            off: &[(96, 0, 1200, 0, 0, 0), (34, 1, 1200, 0, 0, 0)],
            on: &[(13971, 0, 1200, 0, 0, 0), (14096, 1, 1200, 0, 0, 0)],
        },
        GoldenCase {
            text: "/**/",
            off: &[
                (19, 0, 1200, 0, 0, 0),
                (14, 1, 1200, 0, 0, 0),
                (14, 2, 1200, 0, 0, 0),
                (19, 3, 1200, 0, 0, 0),
            ],
            on: &[
                (19, 0, 1200, 0, 0, 0),
                (14, 1, 1200, 0, 0, 0),
                (14, 2, 1200, 0, 0, 0),
                (19, 3, 1200, 0, 0, 0),
            ],
        },
        GoldenCase {
            text: "e\u{301}",
            off: &[(172, 0, 1200, 0, 0, 0)],
            on: &[(172, 0, 1200, 0, 0, 0)],
        },
        GoldenCase {
            text: "a\u{308}",
            off: &[(167, 0, 1200, 0, 0, 0)],
            on: &[(167, 0, 1200, 0, 0, 0)],
        },
        GoldenCase {
            text: "x\u{301}",
            off: &[(92, 0, 1200, 0, 0, 0), (410, 0, 0, 0, -1140, 0)],
            on: &[(92, 0, 1200, 0, 0, 0), (410, 0, 0, 0, -1140, 0)],
        },
    ];

    /// Golden regression test: pins the full shaped output (glyph id, cluster,
    /// advances and offsets, for every glyph) of the production
    /// `FontManager::shape_cached` path against the bundled regular face, with
    /// ligatures off and on.
    ///
    /// The literals were captured from rustybuzz 0.20.1 before the harfrust
    /// migration. Any change to these numbers means shaping output
    /// changed and must be explained, not re-pinned.
    ///
    /// The corpus covers plain Latin, ligating/contextual sequences (`calt`),
    /// precomposed combining sequences (`e` + U+0301, `a` + U+0308), and one
    /// combining mark with no precomposed form (`x` + U+0301) so that mark
    /// positioning (`x_offset`) is pinned too.
    #[test]
    fn golden_bundled_shaping_output_is_pinned() {
        // `Config::default()` has no user font family, so the primary regular
        // face is the bundled CaskaydiaCove regardless of installed fonts.
        let fm = test_font_manager();
        assert_eq!(
            fm.face_data(FaceId::PrimaryRegular),
            Some(crate::gui::font_manager::bundled_regular_font_bytes()),
            "PrimaryRegular must be the bundled CaskaydiaCove face"
        );

        // The combining-mark cases are only meaningful if the face covers them.
        let charmap = fm
            .swash_font_ref(FaceId::PrimaryRegular)
            .expect("bundled face must be loaded")
            .charmap();
        assert_ne!(charmap.map('\u{301}'), 0, "bundled face must cover U+0301");
        assert_ne!(charmap.map('\u{308}'), 0, "bundled face must cover U+0308");

        for case in GOLDEN_BUNDLED_SHAPING {
            for (ligatures, expected) in [
                (LigatureShaping::Disabled, case.off),
                (LigatureShaping::Enabled, case.on),
            ] {
                let actual =
                    shape_via_cached_path(case.text, FaceId::PrimaryRegular, &fm, ligatures);
                assert_eq!(
                    actual.as_slice(),
                    expected,
                    "`{:?}` ({ligatures:?}): shaped output no longer matches the \
                     pinned golden values",
                    case.text
                );
            }
        }

        // Sanity: the ligature path must actually be exercised by the bundled
        // font, otherwise the `on` column pins nothing interesting.
        let ligature_changed = ["->", "!=", "==="].iter().any(|text| {
            shape_via_cached_path(text, FaceId::PrimaryRegular, &fm, LigatureShaping::Enabled)
                != shape_via_cached_path(
                    text,
                    FaceId::PrimaryRegular,
                    &fm,
                    LigatureShaping::Disabled,
                )
        });
        assert!(
            ligature_changed,
            "ligatures ON must change the shaping of at least one of `->`, `!=`, `===`"
        );
    }

    /// One extended golden corpus entry: like [`GoldenCase`], but for an
    /// explicit bundled face.
    struct ExtendedGoldenCase {
        face: FaceId,
        text: &'static str,
        off: &'static [GlyphIdentity],
        on: &'static [GlyphIdentity],
    }

    /// Golden shaping output across every bundled face and a wider script
    /// range than [`GOLDEN_BUNDLED_SHAPING`]: bold, italic and bold-italic
    /// `CaskaydiaCove`, the bundled Noto Color Emoji face (ZWJ, VS16, flags,
    /// skin tones, keycaps), and non-Latin scripts (CJK, Hebrew, Arabic,
    /// Devanagari) plus variation selector, empty, space and tab inputs on
    /// the regular face. Tuples are `(glyph_id, cluster, x_advance,
    /// y_advance, x_offset, y_offset)`.
    ///
    /// The bundled faces carry no CJK coverage, so the CJK entry shapes to
    /// `.notdef` (glyph 0); that still pins cluster and advance behaviour.
    ///
    /// Values captured from rustybuzz 0.20.1 at commit 602af317 (the
    /// pre-migration tree) as a migration check. A difference
    /// means harfrust shapes differently and must be explained, not
    /// re-pinned.
    const GOLDEN_BUNDLED_SHAPING_EXTENDED: &[ExtendedGoldenCase] = &[
        ExtendedGoldenCase {
            face: FaceId::PrimaryBold,
            text: "hello world",
            off: &[
                (76, 0, 1200, 0, 0, 0),
                (73, 1, 1200, 0, 0, 0),
                (80, 2, 1200, 0, 0, 0),
                (80, 3, 1200, 0, 0, 0),
                (83, 4, 1200, 0, 0, 0),
                (4, 5, 1200, 0, 0, 0),
                (91, 6, 1200, 0, 0, 0),
                (83, 7, 1200, 0, 0, 0),
                (86, 8, 1200, 0, 0, 0),
                (80, 9, 1200, 0, 0, 0),
                (72, 10, 1200, 0, 0, 0),
            ],
            on: &[
                (76, 0, 1200, 0, 0, 0),
                (73, 1, 1200, 0, 0, 0),
                (80, 2, 1200, 0, 0, 0),
                (80, 3, 1200, 0, 0, 0),
                (83, 4, 1200, 0, 0, 0),
                (4, 5, 1200, 0, 0, 0),
                (91, 6, 1200, 0, 0, 0),
                (83, 7, 1200, 0, 0, 0),
                (86, 8, 1200, 0, 0, 0),
                (80, 9, 1200, 0, 0, 0),
                (72, 10, 1200, 0, 0, 0),
            ],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryBold,
            text: "->",
            off: &[(17, 0, 1200, 0, 0, 0), (34, 1, 1200, 0, 0, 0)],
            on: &[(13760, 0, 1200, 0, 0, 0), (14040, 1, 1200, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryBold,
            text: "!=",
            off: &[(5, 0, 1200, 0, 0, 0), (33, 1, 1200, 0, 0, 0)],
            on: &[(13730, 0, 1200, 0, 0, 0), (14096, 1, 1200, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryBold,
            text: "===",
            off: &[
                (33, 0, 1200, 0, 0, 0),
                (33, 1, 1200, 0, 0, 0),
                (33, 2, 1200, 0, 0, 0),
            ],
            on: &[
                (13977, 0, 1200, 0, 0, 0),
                (14096, 1, 1200, 0, 0, 0),
                (14096, 2, 1200, 0, 0, 0),
            ],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryBold,
            text: "fn main() {}",
            off: &[
                (74, 0, 1200, 0, 0, 0),
                (82, 1, 1200, 0, 0, 0),
                (4, 2, 1200, 0, 0, 0),
                (81, 3, 1200, 0, 0, 0),
                (69, 4, 1200, 0, 0, 0),
                (77, 5, 1200, 0, 0, 0),
                (82, 6, 1200, 0, 0, 0),
                (12, 7, 1200, 0, 0, 0),
                (13, 8, 1200, 0, 0, 0),
                (4, 9, 1200, 0, 0, 0),
                (95, 10, 1200, 0, 0, 0),
                (97, 11, 1200, 0, 0, 0),
            ],
            on: &[
                (74, 0, 1200, 0, 0, 0),
                (82, 1, 1200, 0, 0, 0),
                (4, 2, 1200, 0, 0, 0),
                (81, 3, 1200, 0, 0, 0),
                (69, 4, 1200, 0, 0, 0),
                (77, 5, 1200, 0, 0, 0),
                (82, 6, 1200, 0, 0, 0),
                (12, 7, 1200, 0, 0, 0),
                (13, 8, 1200, 0, 0, 0),
                (4, 9, 1200, 0, 0, 0),
                (95, 10, 1200, 0, 0, 0),
                (97, 11, 1200, 0, 0, 0),
            ],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryBold,
            text: "x\u{301}",
            off: &[(92, 0, 1200, 0, 0, 0), (410, 0, 0, 0, -1139, 0)],
            on: &[(92, 0, 1200, 0, 0, 0), (410, 0, 0, 0, -1139, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryItalic,
            text: "hello world",
            off: &[
                (76, 0, 1200, 0, 0, 0),
                (73, 1, 1200, 0, 0, 0),
                (80, 2, 1200, 0, 0, 0),
                (80, 3, 1200, 0, 0, 0),
                (83, 4, 1200, 0, 0, 0),
                (4, 5, 1200, 0, 0, 0),
                (91, 6, 1200, 0, 0, 0),
                (83, 7, 1200, 0, 0, 0),
                (86, 8, 1200, 0, 0, 0),
                (80, 9, 1200, 0, 0, 0),
                (72, 10, 1200, 0, 0, 0),
            ],
            on: &[
                (76, 0, 1200, 0, 0, 0),
                (73, 1, 1200, 0, 0, 0),
                (80, 2, 1200, 0, 0, 0),
                (80, 3, 1200, 0, 0, 0),
                (83, 4, 1200, 0, 0, 0),
                (4, 5, 1200, 0, 0, 0),
                (91, 6, 1200, 0, 0, 0),
                (83, 7, 1200, 0, 0, 0),
                (86, 8, 1200, 0, 0, 0),
                (80, 9, 1200, 0, 0, 0),
                (72, 10, 1200, 0, 0, 0),
            ],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryItalic,
            text: "->",
            off: &[(17, 0, 1200, 0, 0, 0), (34, 1, 1200, 0, 0, 0)],
            on: &[(12602, 0, 1200, 0, 0, 0), (12881, 1, 1200, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryItalic,
            text: "!=",
            off: &[(5, 0, 1200, 0, 0, 0), (33, 1, 1200, 0, 0, 0)],
            on: &[(12572, 0, 1200, 0, 0, 0), (13466, 1, 1200, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryItalic,
            text: "===",
            off: &[
                (33, 0, 1200, 0, 0, 0),
                (33, 1, 1200, 0, 0, 0),
                (33, 2, 1200, 0, 0, 0),
            ],
            on: &[
                (12818, 0, 1200, 0, 0, 0),
                (13466, 1, 1200, 0, 0, 0),
                (13466, 2, 1200, 0, 0, 0),
            ],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryItalic,
            text: "fn main() {}",
            off: &[
                (74, 0, 1200, 0, 0, 0),
                (82, 1, 1200, 0, 0, 0),
                (4, 2, 1200, 0, 0, 0),
                (81, 3, 1200, 0, 0, 0),
                (69, 4, 1200, 0, 0, 0),
                (77, 5, 1200, 0, 0, 0),
                (82, 6, 1200, 0, 0, 0),
                (12, 7, 1200, 0, 0, 0),
                (13, 8, 1200, 0, 0, 0),
                (4, 9, 1200, 0, 0, 0),
                (95, 10, 1200, 0, 0, 0),
                (97, 11, 1200, 0, 0, 0),
            ],
            on: &[
                (74, 0, 1200, 0, 0, 0),
                (82, 1, 1200, 0, 0, 0),
                (4, 2, 1200, 0, 0, 0),
                (81, 3, 1200, 0, 0, 0),
                (69, 4, 1200, 0, 0, 0),
                (77, 5, 1200, 0, 0, 0),
                (82, 6, 1200, 0, 0, 0),
                (12, 7, 1200, 0, 0, 0),
                (13, 8, 1200, 0, 0, 0),
                (4, 9, 1200, 0, 0, 0),
                (95, 10, 1200, 0, 0, 0),
                (97, 11, 1200, 0, 0, 0),
            ],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryItalic,
            text: "x\u{301}",
            off: &[(92, 0, 1200, 0, 0, 0), (410, 0, 0, 0, -1200, 0)],
            on: &[(92, 0, 1200, 0, 0, 0), (410, 0, 0, 0, -1200, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryBoldItalic,
            text: "hello world",
            off: &[
                (76, 0, 1200, 0, 0, 0),
                (73, 1, 1200, 0, 0, 0),
                (80, 2, 1200, 0, 0, 0),
                (80, 3, 1200, 0, 0, 0),
                (83, 4, 1200, 0, 0, 0),
                (4, 5, 1200, 0, 0, 0),
                (91, 6, 1200, 0, 0, 0),
                (83, 7, 1200, 0, 0, 0),
                (86, 8, 1200, 0, 0, 0),
                (80, 9, 1200, 0, 0, 0),
                (72, 10, 1200, 0, 0, 0),
            ],
            on: &[
                (76, 0, 1200, 0, 0, 0),
                (73, 1, 1200, 0, 0, 0),
                (80, 2, 1200, 0, 0, 0),
                (80, 3, 1200, 0, 0, 0),
                (83, 4, 1200, 0, 0, 0),
                (4, 5, 1200, 0, 0, 0),
                (91, 6, 1200, 0, 0, 0),
                (83, 7, 1200, 0, 0, 0),
                (86, 8, 1200, 0, 0, 0),
                (80, 9, 1200, 0, 0, 0),
                (72, 10, 1200, 0, 0, 0),
            ],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryBoldItalic,
            text: "->",
            off: &[(17, 0, 1200, 0, 0, 0), (34, 1, 1200, 0, 0, 0)],
            on: &[(12602, 0, 1200, 0, 0, 0), (12881, 1, 1200, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryBoldItalic,
            text: "!=",
            off: &[(5, 0, 1200, 0, 0, 0), (33, 1, 1200, 0, 0, 0)],
            on: &[(12572, 0, 1200, 0, 0, 0), (13466, 1, 1200, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryBoldItalic,
            text: "===",
            off: &[
                (33, 0, 1200, 0, 0, 0),
                (33, 1, 1200, 0, 0, 0),
                (33, 2, 1200, 0, 0, 0),
            ],
            on: &[
                (12818, 0, 1200, 0, 0, 0),
                (13466, 1, 1200, 0, 0, 0),
                (13466, 2, 1200, 0, 0, 0),
            ],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryBoldItalic,
            text: "fn main() {}",
            off: &[
                (74, 0, 1200, 0, 0, 0),
                (82, 1, 1200, 0, 0, 0),
                (4, 2, 1200, 0, 0, 0),
                (81, 3, 1200, 0, 0, 0),
                (69, 4, 1200, 0, 0, 0),
                (77, 5, 1200, 0, 0, 0),
                (82, 6, 1200, 0, 0, 0),
                (12, 7, 1200, 0, 0, 0),
                (13, 8, 1200, 0, 0, 0),
                (4, 9, 1200, 0, 0, 0),
                (95, 10, 1200, 0, 0, 0),
                (97, 11, 1200, 0, 0, 0),
            ],
            on: &[
                (74, 0, 1200, 0, 0, 0),
                (82, 1, 1200, 0, 0, 0),
                (4, 2, 1200, 0, 0, 0),
                (81, 3, 1200, 0, 0, 0),
                (69, 4, 1200, 0, 0, 0),
                (77, 5, 1200, 0, 0, 0),
                (82, 6, 1200, 0, 0, 0),
                (12, 7, 1200, 0, 0, 0),
                (13, 8, 1200, 0, 0, 0),
                (4, 9, 1200, 0, 0, 0),
                (95, 10, 1200, 0, 0, 0),
                (97, 11, 1200, 0, 0, 0),
            ],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryBoldItalic,
            text: "x\u{301}",
            off: &[(92, 0, 1200, 0, 0, 0), (410, 0, 0, 0, -1200, 0)],
            on: &[(92, 0, 1200, 0, 0, 0), (410, 0, 0, 0, -1200, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::Emoji,
            text: "\u{1F600}",
            off: &[(883, 0, 2550, 0, 0, 0)],
            on: &[(883, 0, 2550, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::Emoji,
            text: "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
            off: &[(2022, 0, 2550, 0, 0, 0)],
            on: &[(2022, 0, 2550, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::Emoji,
            text: "\u{2764}\u{FE0F}",
            off: &[(168, 0, 2550, 0, 0, 0)],
            on: &[(168, 0, 2550, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::Emoji,
            text: "\u{1F1FA}\u{1F1F8}",
            off: &[(1772, 0, 2550, 0, 0, 0)],
            on: &[(1772, 0, 2550, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::Emoji,
            text: "\u{1F44D}\u{1F3FD}",
            off: &[(1969, 0, 2550, 0, 0, 0)],
            on: &[(1969, 0, 2550, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::Emoji,
            text: "1\u{FE0F}\u{20E3}",
            off: &[(1485, 0, 2550, 0, 0, 0)],
            on: &[(1485, 0, 2550, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryRegular,
            text: "\u{4E2D}\u{6587}",
            off: &[(0, 0, 1200, 0, 0, 0), (0, 3, 1200, 0, 0, 0)],
            on: &[(0, 0, 1200, 0, 0, 0), (0, 3, 1200, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryRegular,
            text: "\u{5E9}\u{5DC}\u{5D5}\u{5DD}",
            off: &[
                (661, 6, 1200, 0, 0, 0),
                (653, 4, 1200, 0, 0, 0),
                (660, 2, 1200, 0, 0, 0),
                (673, 0, 1200, 0, 0, 0),
            ],
            on: &[
                (661, 6, 1200, 0, 0, 0),
                (653, 4, 1200, 0, 0, 0),
                (660, 2, 1200, 0, 0, 0),
                (673, 0, 1200, 0, 0, 0),
            ],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryRegular,
            text: "\u{645}\u{631}\u{62D}\u{628}\u{627}",
            off: &[
                (12872, 8, 1200, 0, 0, 0),
                (12909, 6, 1200, 0, 0, 0),
                (13048, 4, 1200, 0, 0, 0),
                (13094, 2, 1200, 0, 0, 0),
                (13354, 0, 1200, 0, 0, 0),
            ],
            on: &[
                (12872, 8, 1200, 0, 0, 0),
                (12909, 6, 1200, 0, 0, 0),
                (13048, 4, 1200, 0, 0, 0),
                (13094, 2, 1200, 0, 0, 0),
                (13354, 0, 1200, 0, 0, 0),
            ],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryRegular,
            text: "\u{928}\u{92E}\u{938}\u{94D}\u{924}\u{947}",
            off: &[
                (0, 0, 1200, 0, 0, 0),
                (0, 3, 1200, 0, 0, 0),
                (0, 6, 1200, 0, 0, 0),
                (0, 6, 1200, 0, 0, 0),
                (0, 12, 1200, 0, 0, 0),
                (0, 12, 1200, 0, 0, 0),
            ],
            on: &[
                (0, 0, 1200, 0, 0, 0),
                (0, 3, 1200, 0, 0, 0),
                (0, 6, 1200, 0, 0, 0),
                (0, 6, 1200, 0, 0, 0),
                (0, 12, 1200, 0, 0, 0),
                (0, 12, 1200, 0, 0, 0),
            ],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryRegular,
            text: "a\u{FE0E}",
            off: &[(69, 0, 1200, 0, 0, 0), (4, 0, 0, 0, 0, 0)],
            on: &[(69, 0, 1200, 0, 0, 0), (4, 0, 0, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryRegular,
            text: "",
            off: &[],
            on: &[],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryRegular,
            text: "  ",
            off: &[(4, 0, 1200, 0, 0, 0), (4, 1, 1200, 0, 0, 0)],
            on: &[(4, 0, 1200, 0, 0, 0), (4, 1, 1200, 0, 0, 0)],
        },
        ExtendedGoldenCase {
            face: FaceId::PrimaryRegular,
            text: "\t",
            off: &[(0, 0, 1200, 0, 0, 0)],
            on: &[(0, 0, 1200, 0, 0, 0)],
        },
    ];

    /// Pins the full shaped output of the production `shape_cached` path for
    /// every bundled face (see [`GOLDEN_BUNDLED_SHAPING_EXTENDED`]), with
    /// ligatures off and on.
    #[test]
    fn golden_extended_bundled_shaping_matches_rustybuzz() {
        // `Config::default()` has no user font family, so every primary face
        // is the bundled CaskaydiaCove and the emoji face is the bundled Noto
        // Color Emoji, regardless of installed fonts.
        let fm = test_font_manager();
        for face in [
            FaceId::PrimaryRegular,
            FaceId::PrimaryBold,
            FaceId::PrimaryItalic,
            FaceId::PrimaryBoldItalic,
            FaceId::Emoji,
        ] {
            let bundled = crate::gui::font_manager::bundled_face_bytes(face);
            assert!(bundled.is_some(), "{face:?} must have bundled font bytes");
            assert_eq!(
                fm.face_data(face),
                bundled,
                "{face:?} must be the bundled face"
            );
        }

        // The CJK case is pinned as `.notdef`; make that premise explicit.
        let charmap = fm
            .swash_font_ref(FaceId::PrimaryRegular)
            .expect("bundled face must be loaded")
            .charmap();
        assert_eq!(
            charmap.map('\u{4E2D}'),
            0,
            "bundled regular face is expected to have no CJK coverage"
        );

        for case in GOLDEN_BUNDLED_SHAPING_EXTENDED {
            for (ligatures, expected) in [
                (LigatureShaping::Disabled, case.off),
                (LigatureShaping::Enabled, case.on),
            ] {
                let actual = shape_via_cached_path(case.text, case.face, &fm, ligatures);
                assert_eq!(
                    actual.as_slice(),
                    expected,
                    "{:?} `{:?}` ({ligatures:?}): shaped output differs from the \
                     rustybuzz 0.20.1 reference",
                    case.face,
                    case.text
                );
            }
        }
    }

    /// A Unicode placeholder cell, with or without marks and whether its text
    /// is inline or in the cluster table, shapes as a space of its own width:
    /// the neighbours keep their columns and no glyph is drawn for it.
    #[test]
    fn a_placeholder_cell_shapes_as_a_blank_of_the_same_width() {
        let mut fm = test_font_manager();
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        let mut table = ClusterTable::new();
        let tags = vec![make_tag(0, 3)];
        let widths: Vec<u8> = vec![1, 1, 1];

        let shape = |middle: TChar, table: &ClusterTable, fm: &mut FontManager| {
            let chars = vec![TChar::Ascii(b'a'), middle, TChar::Ascii(b'b')];
            let mut cache = ShapingCache::new();
            let lines = cache.shape_visible(
                &VisibleContent {
                    chars: &chars,
                    widths: &widths,
                    tags: &tags,
                    clusters: table,
                    term_width: 80,
                    line_widths: &[],
                    row_keys: VisibleRowKeys::none(),
                },
                fm,
                cell_w,
                LigatureShaping::Disabled,
            );
            lines[0]
                .runs
                .iter()
                .flat_map(|run| run.glyphs.iter())
                .map(|g| (g.glyph_id, g.x_px.to_bits(), g.cell_width, g.face_id))
                .collect::<Vec<_>>()
        };

        let blank = shape(TChar::Space, &table, &mut fm);
        assert_eq!(blank.len(), 3, "the blank keeps its own glyph slot");

        // Inline: the placeholder alone, then with two marks (10 bytes).
        for text in ["\u{10EEEE}", "\u{10EEEE}\u{0305}\u{030D}"] {
            let cell = TChar::from_cluster(text, &mut table);
            assert!(is_placeholder_cell(&cell, &table));
            assert_eq!(
                shape(cell, &table, &mut fm),
                blank,
                "{text:?} must shape like a blank"
            );
        }

        // In the cluster table: three four-byte marks make 16 bytes.
        let long = TChar::from_cluster("\u{10EEEE}\u{1D242}\u{1D243}\u{1D244}", &mut table);
        assert!(matches!(long, TChar::Cluster(_)));
        assert!(is_placeholder_cell(&long, &table));
        assert_eq!(shape(long, &table, &mut fm), blank);
    }

    /// Only a cluster that starts with U+10EEEE is a placeholder: the same
    /// private-use character after a base is part of that base's text, and
    /// other text is untouched.
    #[test]
    fn only_a_cluster_starting_with_the_placeholder_character_is_blank() {
        let mut table = ClusterTable::new();
        let after_base = TChar::from_cluster("a\u{10EEEE}", &mut table);
        let other = TChar::from_cluster("\u{00E9}", &mut table);
        assert!(!is_placeholder_cell(&after_base, &table));
        assert!(!is_placeholder_cell(&other, &table));
        assert!(!is_placeholder_cell(&TChar::Ascii(b'a'), &table));
        assert!(!is_placeholder_cell(&TChar::Space, &table));
        assert_eq!(tchar_to_char(&other, &table), '\u{00E9}');
    }

    /// Every kind of cell through both per-cell functions: the text a cell adds
    /// to a run and the widths recorded for it, for ASCII, a space, a newline,
    /// wide CJK text, an accented cluster, a Unicode placeholder (with marks,
    /// inline and in the cluster table) and an unresolvable cluster.
    #[test]
    fn cells_of_every_kind_push_the_same_text_and_widths_as_their_first_char() {
        // Each check: the cell, its cluster lookup, the first char, the text
        // pushed and the widths pushed for a stored width of 2.
        fn check(
            cell: &TChar,
            clusters: &impl ClusterLookup,
            first: char,
            text: &str,
            widths: &[usize],
        ) {
            assert_eq!(tchar_to_char(cell, clusters), first, "{cell:?}");
            let (mut got_text, mut got_widths) = (String::new(), Vec::new());
            push_cell_to_run(&mut got_text, &mut got_widths, cell, 2, clusters);
            assert_eq!(got_text, text, "{cell:?}");
            assert_eq!(got_widths, widths, "{cell:?}");
        }

        let mut table = ClusterTable::new();
        let accented = TChar::from_cluster("e\u{0301}", &mut table);
        let placeholder = TChar::from_cluster("\u{10EEEE}\u{0305}\u{030D}", &mut table);
        let long_placeholder =
            TChar::from_cluster("\u{10EEEE}\u{1D242}\u{1D243}\u{1D244}", &mut table);
        assert!(matches!(long_placeholder, TChar::Cluster(_)));
        let unresolvable = TChar::from_cluster(
            "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}",
            &mut table,
        );
        assert!(matches!(unresolvable, TChar::Cluster(_)));

        check(&TChar::Ascii(b'a'), &table, 'a', "a", &[2]);
        check(&TChar::Space, &table, ' ', " ", &[2]);
        check(&TChar::NewLine, &table, '\n', "\n", &[2]);
        check(&TChar::from('中'), &table, '中', "中", &[2]);
        check(&accented, &table, 'e', "e\u{0301}", &[2, 0]);
        check(&placeholder, &table, ' ', " ", &[2]);
        check(&long_placeholder, &table, ' ', " ", &[2]);
        check(
            &unresolvable,
            &ClusterTableView::default(),
            '\u{FFFD}',
            "\u{FFFD}",
            &[2],
        );
    }

    /// A grapheme of more than 14 bytes is a `Cluster`; shaping must see its
    /// first scalar exactly as it does for an inline `Utf8` grapheme.
    #[test]
    fn tchar_to_char_reads_first_scalar_of_a_cluster() {
        let mut table = ClusterTable::new();
        let cluster = TChar::from_cluster(
            "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}",
            &mut table,
        );
        assert!(matches!(cluster, TChar::Cluster(_)));
        assert_eq!(tchar_to_char(&cluster, &table), 'e');
        assert_eq!(
            tchar_to_char(&cluster, &ClusterTableView::default()),
            '\u{FFFD}',
            "an unresolvable cluster shapes as the replacement character"
        );
    }

    /// Line hashes are cache keys: two lines differing only in the contents of
    /// a `Cluster` cell must not collide.
    #[test]
    fn hash_line_distinguishes_cluster_contents() {
        let mut table = ClusterTable::new();
        let a = TChar::from_cluster(
            "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}",
            &mut table,
        );
        let b = TChar::from_cluster(
            "e\u{0302}\u{0302}\u{0302}\u{0302}\u{0302}\u{0302}\u{0302}",
            &mut table,
        );
        assert!(matches!(a, TChar::Cluster(_)) && matches!(b, TChar::Cluster(_)));
        let same_as_a = a;
        let hash_a = hash_line(std::slice::from_ref(&a), &[1], &[], &table, 0);
        assert_ne!(
            hash_a,
            hash_line(std::slice::from_ref(&b), &[1], &[], &table, 0)
        );
        assert_eq!(
            hash_a,
            hash_line(std::slice::from_ref(&same_as_a), &[1], &[], &table, 0)
        );
    }

    /// The same id naming different text in two tables must hash differently:
    /// the hash covers the text, never the id.
    #[test]
    fn hash_line_hashes_cluster_text_not_the_id() {
        let mut first = ClusterTable::new();
        let mut second = ClusterTable::new();
        let in_first = TChar::from_cluster(
            "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}",
            &mut first,
        );
        let in_second = TChar::from_cluster(
            "e\u{0302}\u{0302}\u{0302}\u{0302}\u{0302}\u{0302}\u{0302}",
            &mut second,
        );
        assert_eq!(in_first, in_second, "both are id 0 of their own table");
        assert_ne!(
            hash_line(std::slice::from_ref(&in_first), &[1], &[], &first, 0),
            hash_line(std::slice::from_ref(&in_second), &[1], &[], &second, 0)
        );
    }

    // -- the line hash key --
    //
    // The line hash is a cache key and is never persisted, so only these
    // properties matter: different content gets different keys, equal content
    // gets equal keys however it was produced, and (as a pin on the current
    // scheme) the key of one mixed line.

    /// The text of `s` as `TChar`s: ASCII as `Ascii`/`Space`, anything else as
    /// `Utf8`.
    fn chars_of(s: &str) -> Vec<TChar> {
        s.chars()
            .map(|c| {
                if c == ' ' {
                    TChar::Space
                } else {
                    TChar::from(c)
                }
            })
            .collect()
    }

    /// The key of `chars` with one column per character, no tag, offset 0.
    fn plain_key(chars: &[TChar]) -> u64 {
        hash_line(chars, &vec![1; chars.len()], &[], &ClusterTable::new(), 0)
    }

    /// Lines that differ only in where the ASCII runs begin and end, in a
    /// single character, in widths, in a tag, or in the starting offset all get
    /// different keys.
    #[test]
    fn hash_line_keys_differ_when_the_line_differs() {
        let table = ClusterTable::new();
        let base = chars_of("ab\u{00E9}c");
        let widths = [1u8; 4];
        let tags = [make_tag(0, 4), make_bold_tag(4, 8)];

        let mut keys: Vec<(&str, u64)> = vec![
            ("base", hash_line(&base, &widths, &tags, &table, 0)),
            // The run boundary moves across the non-ASCII character.
            (
                "boundary moved",
                hash_line(&chars_of("a\u{00E9}bc"), &widths, &tags, &table, 0),
            ),
            // A space where the non-ASCII character was, and the space moved.
            (
                "space instead",
                hash_line(&chars_of("ab c"), &widths, &tags, &table, 0),
            ),
            (
                "space moved",
                hash_line(&chars_of("a bc"), &widths, &tags, &table, 0),
            ),
            // Same text without the non-ASCII character.
            (
                "one run",
                hash_line(&chars_of("abc"), &[1u8; 3], &tags, &table, 0),
            ),
            // Single characters.
            (
                "single a",
                hash_line(&chars_of("a"), &[1], &tags, &table, 0),
            ),
            (
                "single b",
                hash_line(&chars_of("b"), &[1], &tags, &table, 0),
            ),
            // Widths, tags and offset, with the text of `base`.
            ("wider", hash_line(&base, &[1, 1, 2, 1], &tags, &table, 0)),
            (
                "other tag",
                hash_line(&base, &widths, &[make_bold_tag(0, 4)], &table, 0),
            ),
            ("no tag", hash_line(&base, &widths, &[], &table, 0)),
            ("later offset", hash_line(&base, &widths, &tags, &table, 4)),
        ];
        keys.sort_by_key(|&(_, key)| key);
        for pair in keys.windows(2) {
            assert_ne!(
                pair[0].1, pair[1].1,
                "{} and {} share a key",
                pair[0].0, pair[1].0
            );
        }
    }

    /// A hasher that keeps each write, so a test can read what was fed to it.
    #[derive(Default)]
    struct Recorder {
        writes: Vec<Vec<u8>>,
    }

    impl Hasher for Recorder {
        fn write(&mut self, bytes: &[u8]) {
            self.writes.push(bytes.to_vec());
        }

        fn finish(&self) -> u64 {
            0
        }
    }

    /// An ASCII run is fed as a discriminant byte, then the length of the
    /// whole run, then its bytes in chunks of at most the buffer size, every
    /// chunk but the last full: the encoding states how many bytes follow
    /// before it writes them, so no run can be read as part of what comes
    /// after it.
    #[test]
    fn an_ascii_run_is_written_length_first_then_its_bytes_in_chunks() {
        for len in [1usize, 2, 63, 64, 65, 128, 129, 200] {
            let bytes: Vec<u8> = (0..len)
                .map(|i| b'a' + u8::try_from(i % 26).unwrap_or(0))
                .collect();
            let run: Vec<TChar> = bytes.iter().copied().map(TChar::Ascii).collect();
            let writes = hash_ascii_run(&run, Recorder::default()).writes;

            assert_eq!(
                writes.first(),
                Some(&vec![0u8]),
                "run of {len}: discriminant"
            );
            assert_eq!(
                writes.get(1),
                Some(&len.to_ne_bytes().to_vec()),
                "run of {len}: the whole run's length comes before its bytes"
            );
            let chunks = writes.get(2..).unwrap_or_default();
            assert_eq!(
                chunks.concat(),
                bytes,
                "run of {len}: the chunks are the run's bytes in order"
            );
            let (last, full) = chunks.split_last().expect("a run has at least one chunk");
            assert!(
                full.iter().all(|chunk| chunk.len() == ASCII_RUN_CHUNK),
                "run of {len}: every chunk but the last is full"
            );
            assert!(
                (1..=ASCII_RUN_CHUNK).contains(&last.len()),
                "run of {len}: the last chunk is not empty and not over-long"
            );
        }
    }

    /// Runs around the buffer size: lengths 63, 64, 65, 128 and 129 are all
    /// different keys, and so are runs that differ only in a byte past a
    /// chunk boundary or in the last byte of a partial chunk.
    #[test]
    fn hash_line_keys_differ_across_chunk_boundaries() {
        let run = |len: usize, byte: u8| -> Vec<TChar> { vec![TChar::Ascii(byte); len] };
        let mut keys = Vec::new();
        for len in [1, 2, 63, 64, 65, 127, 128, 129, 200] {
            keys.push((format!("{len} x"), plain_key(&run(len, b'x'))));
        }
        for (len, at) in [(65, 64), (65, 63), (129, 128), (129, 64), (200, 199)] {
            let mut line = run(len, b'x');
            line[at] = TChar::Ascii(b'y');
            keys.push((format!("{len} with y at {at}"), plain_key(&line)));
        }
        keys.sort_by_key(|(_, key)| *key);
        for pair in keys.windows(2) {
            assert_ne!(
                pair[0].1, pair[1].1,
                "{} and {} share a key",
                pair[0].0, pair[1].0
            );
        }
    }

    /// Equal content gives an equal key however the line was produced: from a
    /// string or pushed byte by byte, as a slice of a longer line, with runs
    /// shorter than, equal to and longer than the stack buffer (crossing one
    /// or more chunk boundaries), and with the other variants between runs.
    #[test]
    fn hash_line_key_depends_only_on_content() {
        let mut table = ClusterTable::new();
        let cluster = TChar::from_cluster(
            "a\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}",
            &mut table,
        );
        for len in [0usize, 1, 5, 63, 64, 65, 128, 129, 300] {
            let text: String = (0..len)
                .map(|i| char::from(b'a' + u8::try_from(i % 26).unwrap_or(0)))
                .collect();

            let from_str = chars_of(&text);
            let mut pushed = Vec::new();
            for byte in text.bytes() {
                pushed.push(TChar::Ascii(byte));
            }
            let widths = vec![1u8; len];
            assert_eq!(
                hash_line(&from_str, &widths, &[], &table, 0),
                hash_line(&pushed, &widths, &[], &table, 0),
                "run of {len}: built two ways"
            );

            // The same run as a slice of a longer line.
            let mut longer = vec![TChar::Space, TChar::from('\u{00E9}')];
            longer.extend_from_slice(&pushed);
            longer.push(TChar::NewLine);
            let sliced = &longer[2..2 + len];
            assert_eq!(
                hash_line(sliced, &widths, &[], &table, 0),
                hash_line(&from_str, &widths, &[], &table, 0),
                "run of {len}: as a slice"
            );

            // Runs between the other variants, built independently.
            let mixed = |run: &[TChar]| -> Vec<TChar> {
                let mut line = vec![TChar::from('\u{4E2D}'), TChar::Space];
                line.extend_from_slice(run);
                line.extend([cluster, TChar::NewLine]);
                line.extend_from_slice(run);
                line
            };
            let one = mixed(&from_str);
            let other = mixed(&pushed);
            let mixed_widths = vec![1u8; one.len()];
            assert_eq!(
                hash_line(&one, &mixed_widths, &[], &table, 0),
                hash_line(&other, &mixed_widths, &[], &table, 0),
                "run of {len}: between other variants"
            );
        }
    }

    /// The key of a line that mixes every `TChar` variant, with widths and
    /// tags, pins the current scheme (one length-prefixed write per ASCII
    /// run). Keys are never persisted, so a deliberate change of the scheme
    /// replaces this constant; an accidental one fails it. (`FxHasher` is
    /// unseeded and the lengths hashed are `usize`, so the value is fixed for
    /// 64-bit targets.)
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn hash_line_key_pins_the_current_scheme() {
        let mut table = ClusterTable::new();
        let cluster = TChar::from_cluster(
            "a\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}",
            &mut table,
        );
        assert!(matches!(cluster, TChar::Cluster(_)));
        let chars = [
            TChar::Ascii(b'h'),
            TChar::Ascii(b'i'),
            TChar::Space,
            TChar::from('\u{00E9}'),
            TChar::from('\u{4E2D}'),
            cluster,
            TChar::Space,
            TChar::Ascii(b'~'),
            TChar::NewLine,
            TChar::Ascii(b'z'),
        ];
        let widths = [1, 1, 1, 1, 2, 1, 1, 1, 0, 1];
        let tags = [make_tag(0, 4), make_bold_tag(4, 10)];
        assert_eq!(
            hash_line(&chars, &widths, &tags, &table, 0),
            118_608_728_224_095_383,
            "the line hash key changed"
        );
        // A line that starts partway through the tags.
        assert_eq!(
            hash_line(&chars[4..], &widths[4..], &tags, &table, 4),
            16_849_087_469_419_126_945,
            "the offset line hash key changed"
        );
    }
}

/// The shaping cache's hit rate on the four workloads that
/// decide whether a run-level cache is worthwhile.
///
/// These are a **measurement**, kept as tests so the numbers cannot rot
/// silently the way the 2026-07-29 pointer-motion table did. Each asserts
/// the structural finding rather than a timing, so they are deterministic
/// and platform-independent.
///
/// The headline results are recorded in `Documents/DESIGN_DECISIONS.md`,
/// "Damage Model" / "Shaping: run-level cache".
#[cfg(test)]
mod shaping_cache_hit_rate {
    use super::{FormatTag, ShapingCache, ShapingCacheStats, VisibleContent, VisibleRowKeys};
    use crate::gui::font_manager::FontManager;
    use crate::gui::ligature_shaping::LigatureShaping;
    use crate::gui::test_support::natural_widths;
    use freminal_common::buffer_states::cluster_table::ClusterTableView;
    use freminal_common::buffer_states::tchar::TChar;
    use freminal_common::config::Config;

    /// A `width` x `height` grid of newline-separated ASCII, generated from
    /// cell coordinates so every row is distinct and the content is
    /// reproducible (the same property `SyntheticFrame` relies on in the
    /// GL call-recording harness — no randomness, so a hit count is exact).
    /// No trailing newline: `split_into_lines` would read one as a final
    /// empty line, giving `height + 1` lines and quietly shifting every hit
    /// count in this module by one.
    fn grid_chars(width: usize, height: usize) -> Vec<TChar> {
        let mut out = Vec::with_capacity((width + 1) * height);
        for row in 0..height {
            if row > 0 {
                out.push(TChar::NewLine);
            }
            for col in 0..width {
                let b = b'a' + u8::try_from((row * 7 + col * 3) % 26).unwrap_or(0);
                out.push(TChar::Ascii(b));
            }
        }
        out
    }

    /// Drive one frame through a cache and return that frame's tally alone.
    fn frame(
        cache: &mut ShapingCache,
        fm: &mut FontManager,
        chars: &[TChar],
        width: usize,
    ) -> ShapingCacheStats {
        let tags = vec![FormatTag {
            start: 0,
            end: chars.len(),
            ..FormatTag::default()
        }];
        cache.reset_stats();
        #[allow(clippy::cast_precision_loss)]
        let cell_w = fm.cell_width() as f32;
        let _ = cache.shape_visible(
            &VisibleContent {
                chars,
                widths: &natural_widths(chars),
                tags: &tags,
                clusters: &ClusterTableView::default(),
                term_width: width,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            fm,
            cell_w,
            LigatureShaping::Disabled,
        );
        cache.stats()
    }

    fn fixture() -> (FontManager, ShapingCache) {
        (
            FontManager::new_for_tests(&Config::default(), 1.0).unwrap(),
            ShapingCache::new(),
        )
    }

    /// A full-screen redraw of **identical** content costs nothing.
    ///
    /// This is the workload the damage model exists for: a TUI that
    /// rewrites unchanged bytes every tick. The shaping stage already
    /// handles it correctly, which is a genuine finding — it means shaping
    /// is *not* where that workload's cost lives.
    #[test]
    fn identical_full_screen_redraw_is_a_total_hit() {
        let (mut fm, mut cache) = fixture();
        let chars = grid_chars(80, 24);

        let cold = frame(&mut cache, &mut fm, &chars, 80);
        assert_eq!(cold.hits, 0, "the first frame cannot hit");
        assert_eq!(cold.misses, 24);

        let warm = frame(&mut cache, &mut fm, &chars, 80);
        assert_eq!(warm.misses, 0, "an identical redraw must re-shape nothing");
        assert_eq!(warm.hit_rate(), Some(1.0));

        // A 100%-line-hit call never touches the run cache at
        // all (a line hit reuses the whole `Arc<ShapedLine>`, runs included).
        // This is the fact that keeps a run cache from being justified on this
        // workload — the run cache has nothing to contribute here because
        // the line cache already handles it perfectly.
        assert_eq!(warm.run_hits, 0);
        assert_eq!(warm.run_misses, 0);
        assert_eq!(warm.run_hit_rate(), None);
    }

    /// A single-character edit re-shapes exactly one row.
    ///
    /// Note what this does *not* say. The row is the granule: one changed
    /// character re-shapes every run on its line, which a run-level cache addresses. But it does not spill into neighbouring rows.
    #[test]
    fn a_single_character_edit_reshapes_exactly_one_row() {
        let (mut fm, mut cache) = fixture();
        let chars = grid_chars(80, 24);
        let _ = frame(&mut cache, &mut fm, &chars, 80);

        let mut edited = chars.clone();
        let target = edited
            .iter()
            .position(|c| matches!(c, TChar::Ascii(_)))
            .expect("an ascii cell");
        edited[target] = TChar::Ascii(b'#');

        let after = frame(&mut cache, &mut fm, &edited, 80);
        assert_eq!(after.misses, 1, "exactly the edited row re-shapes");
        assert_eq!(after.hits, 23);
    }

    /// **A scroll by one line still misses the LINE cache completely, but
    /// the run cache now reuses all 23 unchanged rows.**
    ///
    /// This is the inverted form of the original
    /// `a_scroll_by_one_line_hits_nothing`, which pinned the pre-run-cache
    /// defect as a regression guard. `ShapingCache`'s LINE cache is still keyed by line index —
    /// unchanged — so scrolling by one row still shifts
    /// every line's content into a different slot and every line still
    /// misses at that layer (asserted below, exactly as before). But this
    /// grid fixture's uniform single-tag format puts every row in exactly
    /// one run, so at the RUN layer the 23 rows that are byte-identical to a
    /// row shaped a moment ago (just at a different line index and thus a
    /// different `RunKey`-irrelevant position) now hit the
    /// content-addressed run cache instead of paying a fresh `harfrust`
    /// call. Only the one genuinely new bottom row misses.
    #[test]
    fn a_scroll_by_one_line_reuses_unchanged_runs() {
        let (mut fm, mut cache) = fixture();
        let chars = grid_chars(80, 25);

        // Frame 1: rows 0..24 of the content.
        let top = grid_chars_window(&chars, 0, 24);
        let _ = frame(&mut cache, &mut fm, &top, 80);

        // Frame 2: rows 1..25 — a one-line scroll. 23 of these 24 lines were
        // shaped a moment ago, at a different index.
        let scrolled = grid_chars_window(&chars, 1, 24);
        let after = frame(&mut cache, &mut fm, &scrolled, 80);

        assert_eq!(
            after.hits, 0,
            "the LINE cache is still keyed by index, so it still misses every line"
        );
        assert_eq!(after.misses, 24);
        assert_eq!(after.hit_rate(), Some(0.0));

        assert_eq!(
            after.run_hits, 23,
            "the RUN cache is content-addressed, so the 23 rows byte-identical \
             to a row shaped a moment ago (at a different line index) must hit"
        );
        assert_eq!(
            after.run_misses, 1,
            "only the genuinely new bottom row should miss the run cache"
        );
        assert_eq!(after.run_hit_rate(), Some(23.0 / 24.0));
    }

    /// Steady typing: one row changes per frame, the rest hit.
    #[test]
    fn steady_typing_hits_every_row_but_the_one_being_typed_on() {
        let (mut fm, mut cache) = fixture();
        let mut chars = grid_chars(80, 24);
        let _ = frame(&mut cache, &mut fm, &chars, 80);

        // Type five characters into the last row, one per frame.
        let last_row_start = chars
            .iter()
            .enumerate()
            .filter(|(_, c)| matches!(c, TChar::NewLine))
            .map(|(i, _)| i)
            .nth(22)
            .expect("row boundary")
            + 1;

        let mut totals = ShapingCacheStats::default();
        for k in 0..5 {
            chars[last_row_start + k] = TChar::Ascii(b'z');
            let s = frame(&mut cache, &mut fm, &chars, 80);
            totals.hits += s.hits;
            totals.misses += s.misses;
        }

        assert_eq!(totals.misses, 5, "one row re-shapes per keystroke");
        assert_eq!(totals.hits, 5 * 23);
    }

    /// Take `count` lines starting at line `from` out of a newline-separated
    /// char grid, as its own newline-separated grid.
    fn grid_chars_window(chars: &[TChar], from: usize, count: usize) -> Vec<TChar> {
        let mut out = Vec::new();
        for (i, line) in chars
            .split(|c| matches!(c, TChar::NewLine))
            .skip(from)
            .take(count)
            .enumerate()
        {
            // No trailing newline, for the same reason `grid_chars` omits it.
            if i > 0 {
                out.push(TChar::NewLine);
            }
            out.extend_from_slice(line);
        }
        out
    }
}

/// Cells that hold several code points (a base with combining marks, vowel
/// signs, a ZWJ sequence): they reach the shaper whole, take exactly their
/// cell's columns, and their glyphs are placed where the font puts them.
#[cfg(test)]
mod cell_cluster_shaping {
    use super::*;
    use crate::gui::test_support::{natural_widths, test_font_manager, text_run};
    use freminal_common::buffer_states::cluster_table::{ClusterTable, ClusterTableView};

    /// Cells of the kinds the shaper must see in full, by description.
    const CLUSTER_CELLS: [(&str, &str); 6] = [
        ("latin acute", "e\u{0301}"),
        ("devanagari vowel sign", "\u{0915}\u{093F}"),
        ("thai vowel sign", "\u{0E01}\u{0E34}"),
        ("hebrew point", "\u{05E9}\u{05BC}"),
        (
            "zwj family emoji",
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}",
        ),
        ("prepend then letter", "\u{0600}a"),
    ];

    /// The [`CLUSTER_CELLS`] entries whose glyph *count* is stable across
    /// hosts, for [`real_shaping_places_each_glyph_where_the_shaper_puts_it`]:
    /// Latin, the ZWJ emoji sequence and the Arabic prepend case are either
    /// drawn from the bundled font or resolve through the font-fallback chain
    /// the same way everywhere. The three complex-script entries (Thai,
    /// Devanagari, Hebrew vowel signs/points) are left out: which font on the
    /// host covers those scripts is not controlled, and a font that gives the
    /// mark a spacing advance instead of a zero-advance mark attachment moves
    /// its glyph outside the cell's one-column span, where the grid-confinement
    /// rule in `build_shaped_glyphs` legitimately drops it — a real
    /// per-host difference in glyph count, not a test bug. Those three are
    /// pinned to their own subset font instead, in
    /// `script_fonts_place_each_cluster_where_the_shaper_puts_it`.
    const GLYPH_PLACEMENT_CELLS: [(&str, &str); 3] =
        [CLUSTER_CELLS[0], CLUSTER_CELLS[4], CLUSTER_CELLS[5]];

    fn cell_px(fm: &FontManager) -> f32 {
        fm.cell_width().approx_as::<f32>().unwrap()
    }

    fn one_tag() -> Vec<FormatTag> {
        vec![FormatTag {
            start: 0,
            end: 100,
            ..FormatTag::default()
        }]
    }

    /// `Ascii x`, the cell, `Ascii y`: the ASCII neighbours show the cell
    /// does not disturb the columns around it.
    fn framed(cell: &str, table: &mut ClusterTable) -> Vec<TChar> {
        vec![
            TChar::Ascii(b'x'),
            TChar::from_cluster(cell, table),
            TChar::Ascii(b'y'),
        ]
    }

    fn shape_line(
        fm: &mut FontManager,
        chars: &[TChar],
        widths: &[u8],
        table: &ClusterTable,
    ) -> Arc<ShapedLine> {
        let cell_w = cell_px(fm);
        let mut cache = ShapingCache::new();
        let mut lines = cache.shape_visible(
            &VisibleContent {
                chars,
                widths,
                tags: &one_tag(),
                clusters: table,
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            fm,
            cell_w,
            LigatureShaping::Disabled,
        );
        assert_eq!(lines.len(), 1);
        lines.remove(0)
    }

    // -- run text and widths --

    #[test]
    fn every_code_point_of_a_cell_reaches_the_run_text() {
        let mut fm = test_font_manager();
        for (name, cell) in CLUSTER_CELLS {
            let mut table = ClusterTable::new();
            let chars = framed(cell, &mut table);
            let widths = natural_widths(&chars);
            let runs = segment_line(&chars, &widths, &one_tag(), &table, 0, 80, &mut fm);

            let text: String = runs.iter().map(|r| r.text.as_str()).collect();
            assert_eq!(text, format!("x{cell}y"), "{name}: run text");

            let columns: usize = widths.iter().map(|&w| usize::from(w)).sum();
            let run_columns: usize = runs.iter().map(|r| r.col_count).sum();
            let width_sum: usize = runs.iter().flat_map(|r| r.char_widths.iter()).sum();
            assert_eq!(run_columns, columns, "{name}: run columns");
            assert_eq!(width_sum, columns, "{name}: widths sum to the columns");
            for run in &runs {
                assert_eq!(
                    run.char_widths.iter().sum::<usize>(),
                    run.col_count,
                    "{name}: a run's widths sum to its columns"
                );
            }
            let zero_widths = runs
                .iter()
                .flat_map(|r| r.char_widths.iter())
                .filter(|&&w| w == 0)
                .count();
            assert_eq!(
                zero_widths,
                cell.chars().count() - 1,
                "{name}: every code point after the cell's first has width 0"
            );
        }
    }

    #[test]
    fn a_cell_alone_carries_its_width_on_its_first_code_point() {
        let mut fm = test_font_manager();
        for (name, cell) in CLUSTER_CELLS {
            let mut table = ClusterTable::new();
            let chars = vec![TChar::from_cluster(cell, &mut table)];
            let widths = natural_widths(&chars);
            let runs = segment_line(&chars, &widths, &one_tag(), &table, 0, 80, &mut fm);
            assert_eq!(runs.len(), 1, "{name}: one cell is one run");
            assert_eq!(runs[0].text, cell, "{name}");
            let mut expected = vec![usize::from(widths[0])];
            expected.extend(std::iter::repeat_n(0, cell.chars().count() - 1));
            assert_eq!(runs[0].char_widths, expected, "{name}");
            assert_eq!(runs[0].col_count, usize::from(widths[0]), "{name}");
        }
    }

    #[test]
    fn a_cluster_table_cell_reaches_the_run_text_whole() {
        let mut fm = test_font_manager();
        let mut table = ClusterTable::new();
        let cell = "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}";
        let chars = vec![TChar::from_cluster(cell, &mut table)];
        assert!(matches!(chars[0], TChar::Cluster(_)));
        let runs = segment_line(
            &chars,
            &natural_widths(&chars),
            &one_tag(),
            &table,
            0,
            80,
            &mut fm,
        );
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].text, cell);
        assert_eq!(runs[0].char_widths, [1, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn an_unresolvable_cluster_cell_is_one_replacement_character_in_its_columns() {
        let mut fm = test_font_manager();
        let mut table = ClusterTable::new();
        let cell = "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}";
        let chars = vec![TChar::from_cluster(cell, &mut table)];
        let runs = segment_line(
            &chars,
            &[1],
            &one_tag(),
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        assert_eq!(runs[0].text, "\u{FFFD}");
        assert_eq!(runs[0].char_widths, [1]);
    }

    /// The face is chosen by the cell's first code point only: a Devanagari
    /// sign on a Latin base does not split the run or move the cell to
    /// another face.
    #[test]
    fn the_first_code_point_picks_the_face_for_the_whole_cell() {
        let mut fm = test_font_manager();
        let mut table = ClusterTable::new();
        let chars = framed("a\u{0915}", &mut table);
        let runs = segment_line(
            &chars,
            &natural_widths(&chars),
            &one_tag(),
            &table,
            0,
            80,
            &mut fm,
        );
        assert_eq!(runs.len(), 1, "the mark's script does not split the run");
        assert_eq!(runs[0].text, "xa\u{0915}y");
        assert_eq!(runs[0].char_widths, [1, 1, 0, 1]);
    }

    // -- unchanged single-code-point lines --

    /// A line of single-code-point cells (ASCII and a wide character) produces
    /// the run text, widths and glyph columns it always did: one glyph per
    /// cell on the grid, no offsets, the source character kept.
    #[test]
    fn single_code_point_cells_are_laid_out_on_the_grid_without_offsets() {
        let mut fm = test_font_manager();
        let cell_w = cell_px(&fm);
        let chars = vec![
            TChar::Ascii(b'a'),
            TChar::Ascii(b'b'),
            TChar::from('中'),
            TChar::Ascii(b'c'),
        ];
        let widths = natural_widths(&chars);
        assert_eq!(widths, [1, 1, 2, 1]);

        let runs = segment_line(
            &chars,
            &widths,
            &one_tag(),
            &ClusterTableView::default(),
            0,
            80,
            &mut fm,
        );
        assert_eq!(
            runs.iter().map(|r| r.text.as_str()).collect::<String>(),
            "ab中c"
        );
        let all_widths: Vec<usize> = runs
            .iter()
            .flat_map(|r| r.char_widths.iter().copied())
            .collect();
        assert_eq!(all_widths, [1, 1, 2, 1]);

        let line = shape_line(&mut fm, &chars, &widths, &ClusterTable::new());
        let glyphs: Vec<&ShapedGlyph> = line.runs.iter().flat_map(|r| r.glyphs.iter()).collect();
        assert_eq!(glyphs.len(), 4, "one glyph per cell");
        let mut column = 0.0_f32;
        for (g, (width, source)) in glyphs.iter().zip([(1, 'a'), (1, 'b'), (2, '中'), (1, 'c')]) {
            let expected_x = column * cell_w;
            assert_eq!(g.cell_width, width);
            assert_eq!(g.source_char, source);
            assert!(
                (g.x_px - expected_x).abs() < f32::EPSILON,
                "glyph for {source:?} on the grid: x {} expected {expected_x}",
                g.x_px
            );
            assert!(g.y_offset.abs() < f32::EPSILON, "no vertical offset");
            column += width.approx_as::<f32>().unwrap();
        }
    }

    // -- the real shaper --

    /// Through the real shaper and the bundled fonts: every kind of cell takes
    /// exactly its columns, and each glyph of a multi-glyph cell sits where
    /// the shaper put it (the cell origin plus the advances before it plus its
    /// offset). Whether a given face has the glyphs does not matter: the
    /// expected positions are read from the shaper's own output for the face
    /// the glyphs resolved to.
    #[test]
    fn real_shaping_places_each_glyph_where_the_shaper_puts_it() {
        let mut fm = test_font_manager();
        let ppem = fm.rasterization_ppem();
        let stacked = ("stacked acutes", "e\u{0301}\u{0301}");
        for (name, cell) in GLYPH_PLACEMENT_CELLS
            .into_iter()
            .chain(std::iter::once(stacked))
        {
            let mut table = ClusterTable::new();
            let chars = vec![TChar::from_cluster(cell, &mut table)];
            let widths = natural_widths(&chars);
            let columns = usize::from(widths[0]);
            let line = shape_line(&mut fm, &chars, &widths, &table);
            let glyphs: Vec<&ShapedGlyph> =
                line.runs.iter().flat_map(|r| r.glyphs.iter()).collect();
            assert!(!glyphs.is_empty(), "{name}: shaped to glyphs");
            assert_eq!(
                glyphs.iter().map(|g| g.cell_width).sum::<usize>(),
                columns,
                "{name}: the glyphs take exactly the cell's columns"
            );

            let face_id = glyphs[0].face_id;
            if glyphs[0].is_color {
                // A colour cell draws its first glyph only, whether or not
                // the face fuses the sequence.
                assert_eq!(glyphs.len(), 1, "{name}: one colour glyph per cell");
                assert_eq!(glyphs[0].cell_width, columns, "{name}");
                assert!(glyphs[0].x_px.abs() < f32::EPSILON, "{name}");
                continue;
            }
            let Some(output) = fm.shape_cached(face_id, LigatureShaping::Disabled, cell) else {
                continue;
            };
            let positions = output.glyph_positions();
            assert_eq!(glyphs.len(), positions.len(), "{name}: one glyph each");
            if glyphs.len() == 1 {
                assert!(glyphs[0].x_px.abs() < f32::EPSILON, "{name}: on the grid");
                assert!(glyphs[0].y_offset.abs() < f32::EPSILON, "{name}");
                continue;
            }
            let upem = fm
                .swash_font_ref(face_id)
                .map(|f| f.metrics(&[]).units_per_em)
                .filter(|&u| u != 0)
                .map_or(1.0, f32::from);
            let mut pen = 0_i32;
            for (k, (g, p)) in glyphs.iter().zip(positions).enumerate() {
                let expected_x = (pen + p.x_offset).approx_as::<f32>().unwrap() / upem * ppem;
                let expected_y = p.y_offset.approx_as::<f32>().unwrap() / upem * ppem;
                assert!(
                    (g.x_px - expected_x).abs() < 1e-3,
                    "{name}: glyph {k} x {} expected {expected_x}",
                    g.x_px
                );
                assert!(
                    (g.y_offset - expected_y).abs() < 1e-3,
                    "{name}: glyph {k} y {} expected {expected_y}",
                    g.y_offset
                );
                assert_eq!(g.cell_width, if k == 0 { columns } else { 0 }, "{name}");
                pen += p.x_advance;
            }
        }
    }

    /// Two stacked acutes have no precomposed glyph: the bundled font shapes
    /// them as a base plus marks, so the multi-glyph placement path is
    /// exercised by a real font and not only by synthetic shaper output.
    #[test]
    fn stacked_marks_shape_to_several_glyphs_in_one_cell() {
        let mut fm = test_font_manager();
        let mut table = ClusterTable::new();
        let chars = vec![TChar::from_cluster("e\u{0301}\u{0301}", &mut table)];
        let line = shape_line(&mut fm, &chars, &[1], &table);
        let glyphs: Vec<&ShapedGlyph> = line.runs.iter().flat_map(|r| r.glyphs.iter()).collect();
        assert!(glyphs.len() > 1, "base and marks stay separate glyphs");
        assert_eq!(glyphs[0].cell_width, 1);
        assert!(glyphs[1..].iter().all(|g| g.cell_width == 0));
    }

    /// Subset Noto Sans fonts (test data only, never part of the shipped
    /// binary): each holds just the code points of one cluster below, with
    /// its layout tables, so these clusters shape the same on every host.
    const NOTO_SANS_THAI: &[u8] =
        include_bytes!("../../tests/data/fonts/NotoSansThai/NotoSansThai-Subset.ttf");
    const NOTO_SANS_DEVANAGARI: &[u8] =
        include_bytes!("../../tests/data/fonts/NotoSansDevanagari/NotoSansDevanagari-Subset.ttf");
    const NOTO_SANS_HEBREW: &[u8] =
        include_bytes!("../../tests/data/fonts/NotoSansHebrew/NotoSansHebrew-Subset.ttf");

    /// Thai, Devanagari and Hebrew clusters through their own fonts, on every
    /// host: the cell shapes to the expected number of glyphs, each glyph sits
    /// where the shaper puts it (cell origin plus the advances before it plus
    /// its offset), and every glyph stays inside the cell's columns.
    #[test]
    fn script_fonts_place_each_cluster_where_the_shaper_puts_it() {
        // (name, font, cell text, glyphs the font shapes the cell to)
        let cases: [(&str, &'static [u8], &str, usize); 3] = [
            ("thai vowel sign", NOTO_SANS_THAI, "\u{0E01}\u{0E34}", 2),
            (
                "devanagari vowel sign",
                NOTO_SANS_DEVANAGARI,
                "\u{0915}\u{093F}",
                2,
            ),
            ("hebrew point", NOTO_SANS_HEBREW, "\u{05E9}\u{05BC}", 2),
        ];
        let style = GlyphStyle::from_format(&FontWeight::Normal, FontDecorationFlags::empty());
        for (name, font, cell, expected_glyphs) in cases {
            let mut fm = test_font_manager();
            let ppem = fm.rasterization_ppem();
            let cell_w = cell_px(&fm);
            let codepoints: Vec<char> = cell.chars().collect();
            let face_id = fm
                .register_test_face(font, &codepoints, style)
                .unwrap_or_else(|| panic!("{name}: the fixture font parses"));

            let mut table = ClusterTable::new();
            let chars = vec![TChar::from_cluster(cell, &mut table)];
            let widths = natural_widths(&chars);
            let columns = usize::from(widths[0]);
            let line = shape_line(&mut fm, &chars, &widths, &table);
            let glyphs: Vec<&ShapedGlyph> =
                line.runs.iter().flat_map(|r| r.glyphs.iter()).collect();

            assert!(
                glyphs.iter().all(|g| g.face_id == face_id),
                "{name}: shaped in the fixture face, not a host font"
            );
            assert_eq!(glyphs.len(), expected_glyphs, "{name}: glyph count");
            assert_eq!(
                glyphs.iter().map(|g| g.cell_width).sum::<usize>(),
                columns,
                "{name}: the glyphs take exactly the cell's columns"
            );
            assert_eq!(
                glyphs[0].cell_width, columns,
                "{name}: first glyph owns the cell"
            );

            let output = fm
                .shape_cached(face_id, LigatureShaping::Disabled, cell)
                .unwrap_or_else(|| panic!("{name}: the fixture face shapes"));
            let positions = output.glyph_positions();
            assert_eq!(
                positions.len(),
                expected_glyphs,
                "{name}: shaper glyph count"
            );
            let upem = f32::from(
                fm.units_per_em(face_id)
                    .unwrap_or_else(|| panic!("{name}: units per em")),
            );
            let span_px = columns.approx_as::<f32>().unwrap() * cell_w;
            let mut pen = 0_i32;
            for (k, (g, p)) in glyphs.iter().zip(positions).enumerate() {
                let expected_x = (pen + p.x_offset).approx_as::<f32>().unwrap() / upem * ppem;
                let expected_y = p.y_offset.approx_as::<f32>().unwrap() / upem * ppem;
                assert!(
                    (g.x_px - expected_x).abs() < 1e-3,
                    "{name}: glyph {k} x {} expected {expected_x}",
                    g.x_px
                );
                assert!(
                    (g.y_offset - expected_y).abs() < 1e-3,
                    "{name}: glyph {k} y {} expected {expected_y}",
                    g.y_offset
                );
                assert!(
                    g.x_px < span_px,
                    "{name}: glyph {k} starts at {} inside the {span_px}px cell",
                    g.x_px
                );
                pen += p.x_advance;
            }
        }
    }

    // -- cache keys --

    /// Two cells that share their first code point hash differently, whether
    /// held inline or in the cluster table.
    #[test]
    fn line_hash_distinguishes_cells_that_share_a_first_code_point() {
        let table = ClusterTable::new();
        let acute = TChar::from_cluster("e\u{0301}", &mut ClusterTable::new());
        let circumflex = TChar::from_cluster("e\u{0302}", &mut ClusterTable::new());
        assert!(matches!(acute, TChar::Utf8(..)));
        assert_ne!(
            hash_line(std::slice::from_ref(&acute), &[1], &[], &table, 0),
            hash_line(std::slice::from_ref(&circumflex), &[1], &[], &table, 0)
        );
        let plain = TChar::Ascii(b'e');
        assert_ne!(
            hash_line(std::slice::from_ref(&plain), &[1], &[], &table, 0),
            hash_line(std::slice::from_ref(&acute), &[1], &[], &table, 0),
            "a base alone differs from the same base with a mark"
        );
    }

    /// Re-shaping a row whose cell changed only in its marks is a line-cache
    /// miss and a run-cache miss: the second row must not reuse the first
    /// row's glyphs.
    #[test]
    fn changing_only_a_cells_mark_reshapes_the_row() {
        let mut fm = test_font_manager();
        let cell_w = cell_px(&fm);
        let mut cache = ShapingCache::new();
        let table = ClusterTable::new();
        let mut shape = |cell: &str| {
            let chars = vec![TChar::from_cluster(cell, &mut ClusterTable::new())];
            cache.shape_visible(
                &VisibleContent {
                    chars: &chars,
                    widths: &[1],
                    tags: &one_tag(),
                    clusters: &table,
                    term_width: 80,
                    line_widths: &[],
                    row_keys: VisibleRowKeys::none(),
                },
                &mut fm,
                cell_w,
                LigatureShaping::Disabled,
            )
        };
        let first = shape("e\u{0301}");
        let second = shape("e\u{0302}");
        assert_ne!(
            first[0].runs[0].glyphs[0].glyph_id, second[0].runs[0].glyphs[0].glyph_id,
            "the two cells shape to different glyphs"
        );
        let stats = cache.stats();
        assert_eq!(stats.hits, 0);
        assert_eq!(stats.misses, 2);
        assert_eq!(stats.run_misses, 2);
    }

    /// The same text laid out as one cell with a mark and as two cells has
    /// different widths and so different run-cache keys.
    #[test]
    fn run_cache_key_separates_one_cell_from_two() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let one_cell = TextRun {
            char_widths: vec![1, 0],
            ..text_run("e\u{0301}", &[1, 0])
        };
        let two_cells = TextRun {
            char_widths: vec![1, 1],
            col_count: 2,
            ..text_run("e\u{0301}", &[1, 0])
        };
        let a = cache.shape_run_via_run_cache(&one_cell, &fm, 10.0, LigatureShaping::Disabled);
        let b = cache.shape_run_via_run_cache(&two_cells, &fm, 10.0, LigatureShaping::Disabled);
        assert_eq!(cache.stats().run_misses, 2, "two keys, two shapes");
        assert_eq!(a.glyphs.iter().map(|g| g.cell_width).sum::<usize>(), 1);
        assert_eq!(b.glyphs.iter().map(|g| g.cell_width).sum::<usize>(), 2);
    }
}

/// The line cache's two ways of recognising an unchanged line: by the content
/// key its caller gave it, and by hashing its characters.
#[cfg(test)]
mod keyed_lookup {
    use super::{ShapingCache, VisibleContent, VisibleRowKeys};
    use crate::gui::font_manager::FontManager;
    use crate::gui::ligature_shaping::LigatureShaping;
    use crate::gui::test_support::{natural_widths, test_font_manager};
    use freminal_common::buffer_states::cluster_table::ClusterTableView;
    use freminal_common::buffer_states::format_tag::FormatTag;
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_common::buffer_states::tchar::TChar;

    /// `rows` as the newline-separated characters `shape_visible` takes.
    fn screen(rows: &[&str]) -> Vec<TChar> {
        let mut out = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                out.push(TChar::NewLine);
            }
            out.extend(row.bytes().map(TChar::Ascii));
        }
        out
    }

    fn shape(
        cache: &mut ShapingCache,
        fm: &mut FontManager,
        chars: &[TChar],
        keys: VisibleRowKeys<'_>,
    ) -> Vec<std::sync::Arc<super::ShapedLine>> {
        let tags = [FormatTag {
            start: 0,
            end: chars.len(),
            ..FormatTag::default()
        }];
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        cache.shape_visible(
            &VisibleContent {
                chars,
                widths: &natural_widths(chars),
                tags: &tags,
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: keys,
            },
            fm,
            cell_w,
            LigatureShaping::Disabled,
        )
    }

    const ROWS: [&str; 3] = ["alpha", "bravo", "charlie"];

    /// A line whose key matches is reused without looking at its characters:
    /// handed different characters under the same keys, the cache returns the
    /// line it already holds. That is the whole saving, and why a key must
    /// never be reused for other content.
    #[test]
    fn a_matching_key_reuses_the_line_without_hashing_it() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let epochs = [1, 2, 3];
        let keys = VisibleRowKeys::new(RowNumber::new(10), &epochs);
        let original = screen(&ROWS);
        shape(&mut cache, &mut fm, &original, keys);
        let before = cache.stats();

        let other = screen(&["xxxxx", "yyyyy", "zzzzzzz"]);
        let lines = shape(&mut cache, &mut fm, &other, keys);
        let after = cache.stats();
        assert_eq!(after.keyed_hits - before.keyed_hits, 3);
        assert_eq!(after.misses, before.misses, "nothing was re-shaped");
        // The glyphs are the original text's: alpha has five columns.
        let columns: Vec<usize> = lines
            .iter()
            .map(|l| {
                l.runs
                    .iter()
                    .flat_map(|r| r.glyphs.iter())
                    .map(|g| g.cell_width)
                    .sum()
            })
            .collect();
        assert_eq!(columns, vec![5, 5, 7]);
    }

    /// A line whose key changed is decided by its hash, both ways: unchanged
    /// content is a hit that adopts the new key, changed content re-shapes.
    #[test]
    fn a_changed_key_is_decided_by_the_content_hash() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let old = [1, 2, 3];
        let chars = screen(&ROWS);
        shape(
            &mut cache,
            &mut fm,
            &chars,
            VisibleRowKeys::new(RowNumber::new(0), &old),
        );
        cache.reset_stats();

        // Same content, new keys: three hash hits, no keyed hit.
        let renumbered = [7, 8, 9];
        shape(
            &mut cache,
            &mut fm,
            &chars,
            VisibleRowKeys::new(RowNumber::new(0), &renumbered),
        );
        let stats = cache.stats();
        assert_eq!((stats.hits, stats.keyed_hits, stats.misses), (3, 0, 0));

        // The new keys now name the content: a keyed hit.
        shape(
            &mut cache,
            &mut fm,
            &chars,
            VisibleRowKeys::new(RowNumber::new(0), &renumbered),
        );
        assert_eq!(cache.stats().keyed_hits, 3);

        // New keys and changed content on the middle row: it re-shapes, the
        // others hash-hit.
        cache.reset_stats();
        let changed = screen(&["alpha", "BRAVO", "charlie"]);
        let again = [11, 12, 13];
        shape(
            &mut cache,
            &mut fm,
            &changed,
            VisibleRowKeys::new(RowNumber::new(0), &again),
        );
        let stats = cache.stats();
        assert_eq!((stats.hits, stats.keyed_hits, stats.misses), (2, 0, 1));
    }

    /// The same epochs on another row number are another key: a reflow or a
    /// screen switch renumbers rows, and the old keys stop matching.
    #[test]
    fn a_different_row_number_is_a_different_key() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let epochs = [1, 2, 3];
        let chars = screen(&ROWS);
        shape(
            &mut cache,
            &mut fm,
            &chars,
            VisibleRowKeys::new(RowNumber::new(5), &epochs),
        );
        cache.reset_stats();
        shape(
            &mut cache,
            &mut fm,
            &chars,
            VisibleRowKeys::new(RowNumber::new(6), &epochs),
        );
        assert_eq!(cache.stats().keyed_hits, 0);
        assert_eq!(cache.stats().hits, 3, "the hash still finds them");
    }

    /// A line with no key is always hashed, and so is every line when the keys
    /// do not line up with the lines.
    #[test]
    fn lines_without_a_key_are_hashed() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let chars = screen(&ROWS);
        let two = [1, 2];
        let keys = VisibleRowKeys::new(RowNumber::new(0), &two);
        shape(&mut cache, &mut fm, &chars, keys);
        cache.reset_stats();
        shape(&mut cache, &mut fm, &chars, keys);
        assert_eq!(cache.stats().hits, 3);
        assert_eq!(cache.stats().keyed_hits, 0, "keys of the wrong count");

        let three = [1, 2, 3];
        let keys = VisibleRowKeys::new(RowNumber::new(0), &three);
        shape(&mut cache, &mut fm, &chars, keys);
        cache.reset_stats();
        shape(&mut cache, &mut fm, &chars, keys);
        assert_eq!(cache.stats().keyed_hits, 3);
        shape(&mut cache, &mut fm, &chars, VisibleRowKeys::none());
        assert_eq!(cache.stats().keyed_hits, 3, "no keys, no keyed hits");
    }

    /// Clearing the cache (a font, size or ligature change) drops every key.
    #[test]
    fn clearing_the_cache_drops_every_key() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let epochs = [1, 2, 3];
        let keys = VisibleRowKeys::new(RowNumber::new(0), &epochs);
        let chars = screen(&ROWS);
        shape(&mut cache, &mut fm, &chars, keys);
        cache.clear();
        cache.reset_stats();
        shape(&mut cache, &mut fm, &chars, keys);
        assert_eq!(cache.stats().keyed_hits, 0);
        assert_eq!(cache.stats().misses, 3, "every line shaped afresh");
    }

    /// A line count that changed is not served from the old lines.
    #[test]
    fn a_different_line_count_is_not_reused() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let three = [1, 2, 3];
        let chars = screen(&ROWS);
        shape(
            &mut cache,
            &mut fm,
            &chars,
            VisibleRowKeys::new(RowNumber::new(0), &three),
        );
        let two = [1, 2];
        let shorter = screen(&ROWS[..2]);
        let lines = shape(
            &mut cache,
            &mut fm,
            &shorter,
            VisibleRowKeys::new(RowNumber::new(0), &two),
        );
        assert_eq!(lines.len(), 2);
    }
}

#[cfg(test)]
mod tag_cursor {
    use super::{FormatTag, TagCursor, hash_line};
    use freminal_common::buffer_states::cluster_table::ClusterTable;
    use freminal_common::buffer_states::tchar::TChar;
    use proptest::prelude::*;

    /// The reverse scan the cursor replaced: the last tag covering `pos`, else
    /// the first tag. `None` when there are no tags at all.
    fn last_covering_tag(tags: &[FormatTag], pos: usize) -> Option<&FormatTag> {
        tags.iter()
            .rev()
            .find(|tag| tag.start <= pos && pos < tag.end)
            .or_else(|| tags.first())
    }

    /// Sorted, non-overlapping tags of the shape the buffer's merge produces,
    /// plus gaps and zero-width tags, optionally ending open-ended. Adjacent
    /// tags alternate font weight so that neighbours differ.
    fn tag_list(spans: &[(usize, usize)], open_ended: bool) -> Vec<FormatTag> {
        let mut tags = Vec::new();
        let mut cursor = 0usize;
        for (index, &(gap, len)) in spans.iter().enumerate() {
            let start = cursor + gap;
            let end = start + len;
            let mut tag = FormatTag {
                start,
                end,
                ..FormatTag::default()
            };
            if index % 2 == 1 {
                tag.attributes
                    .set_font_weight(freminal_common::buffer_states::fonts::FontWeight::Bold);
            }
            tags.push(tag);
            cursor = end;
        }
        if open_ended && let Some(last) = tags.last_mut() {
            last.end = usize::MAX;
        }
        tags
    }

    fn spans() -> impl Strategy<Value = Vec<(usize, usize)>> {
        proptest::collection::vec((0usize..3, 0usize..5), 0..12)
    }

    proptest! {
        #[test]
        fn cursor_matches_reverse_scan(
            spans in spans(),
            open_ended in any::<bool>(),
            first_pos in 0usize..40,
            steps in proptest::collection::vec(0usize..4, 1..40),
        ) {
            let tags = tag_list(&spans, open_ended);
            let mut pos = first_pos;
            let mut cursor = TagCursor::seek(&tags, pos);
            for step in steps {
                pos += step;
                let got = cursor.tag_at(pos);
                if let Some(expected) = last_covering_tag(&tags, pos) {
                    prop_assert!(
                        std::ptr::eq(got, expected),
                        "position {pos}: cursor chose {got:?}, scan chose {expected:?}"
                    );
                } else {
                    prop_assert_eq!(got, &FormatTag::default());
                }
            }
        }

        #[test]
        fn hash_line_ignores_tags_the_old_front_walk_skipped(
            spans in spans(),
            open_ended in any::<bool>(),
            offset in 0usize..40,
            line_len in 0usize..20,
        ) {
            let tags = tag_list(&spans, open_ended);
            let chars = vec![TChar::Ascii(b'a'); line_len];
            let widths = vec![1u8; line_len];
            let table = ClusterTable::new();
            let line_end = offset + line_len;
            // The tags a walk from the front would have hashed.
            let overlapping: Vec<FormatTag> = tags
                .iter()
                .filter(|tag| tag.start < line_end && tag.end > offset)
                .cloned()
                .collect();
            prop_assert_eq!(
                hash_line(&chars, &widths, &tags, &table, offset),
                hash_line(&chars, &widths, &overlapping, &table, offset),
            );
        }
    }

    #[test]
    fn empty_tag_list_yields_the_default_tag() {
        let mut cursor = TagCursor::seek(&[], 7);
        assert_eq!(cursor.tag_at(7), &FormatTag::default());
    }

    #[test]
    fn position_past_every_tag_falls_back_to_the_first_tag() {
        let tags = [
            FormatTag {
                start: 0,
                end: 3,
                attributes: freminal_common::buffer_states::text_attributes::TextAttributes::new(
                    freminal_common::buffer_states::fonts::FontWeight::Bold,
                    freminal_common::buffer_states::fonts::FontDecorationFlags::empty(),
                    freminal_common::buffer_states::fonts::BlinkState::None,
                ),
                ..FormatTag::default()
            },
            FormatTag {
                start: 3,
                end: 5,
                ..FormatTag::default()
            },
        ];
        let mut cursor = TagCursor::seek(&tags, 4);
        assert_eq!(cursor.tag_at(4).end, 5);
        assert_eq!(
            cursor.tag_at(9).attributes.font_weight(),
            freminal_common::buffer_states::fonts::FontWeight::Bold
        );
    }
}

/// Text sizing blocks through the shaping cache: a block's text is a run of
/// its own that carries its sizing, shaped separately from the same text at
/// another size.
#[cfg(test)]
mod block_sizing {
    use super::{
        BlockPlacement, ShapedBlock, ShapedLine, ShapingCache, VisibleContent, VisibleRowKeys,
        scaled_size_px,
    };
    use crate::gui::font_manager::FontManager;
    use crate::gui::ligature_shaping::LigatureShaping;
    use crate::gui::test_support::{test_font_manager, text_run};
    use conv2::{ApproxFrom, ConvUtil, RoundToNearest};
    use freminal_common::buffer_states::{
        cluster_table::ClusterTableView,
        format_tag::FormatTag,
        multicell_span::MulticellSpan,
        row_number::RowNumber,
        tchar::TChar,
        text_sizing::{ExplicitWidth, TextScale, TextSizing},
    };
    use std::sync::Arc;

    fn sizing(scale: u8, width: u8) -> TextSizing {
        TextSizing {
            scale: TextScale::clamped(u32::from(scale)),
            width: ExplicitWidth::clamped(u32::from(width)),
            ..TextSizing::default()
        }
    }

    fn placement(scale: u8, width: u8, dy: u8) -> BlockPlacement {
        BlockPlacement {
            sizing: sizing(scale, width),
            columns: scale * width,
            dy,
            offset_columns: 0,
            trailing_columns: 0,
        }
    }

    /// One row's slice of a block of `ch` at `scale` and `width`, at `col`.
    fn span(row: u64, col: usize, dy: u8, scale: u8, width: u8, ch: u8) -> MulticellSpan {
        MulticellSpan {
            row: RowNumber::new(row),
            col,
            columns: scale * width,
            dy,
            sizing: sizing(scale, width),
            text: TChar::Ascii(ch),
        }
    }

    /// A line `a`, a block cell and `b`, as the snapshot flattens a block row:
    /// one entry of `columns` columns for the whole block row. The block's
    /// top row holds its text; a lower row holds a space.
    fn row_with_block(
        left: u8,
        block: Option<u8>,
        right: u8,
        columns: u8,
    ) -> (Vec<TChar>, Vec<u8>) {
        (
            vec![
                TChar::Ascii(left),
                block.map_or(TChar::Space, TChar::Ascii),
                TChar::Ascii(right),
            ],
            vec![1, columns, 1],
        )
    }

    /// `rows` joined by `NewLine`, with a zero width for each separator.
    fn join(rows: &[(Vec<TChar>, Vec<u8>)]) -> (Vec<TChar>, Vec<u8>) {
        let mut chars = Vec::new();
        let mut widths = Vec::new();
        for (i, (row_chars, row_widths)) in rows.iter().enumerate() {
            if i > 0 {
                chars.push(TChar::NewLine);
                widths.push(0);
            }
            chars.extend_from_slice(row_chars);
            widths.extend_from_slice(row_widths);
        }
        (chars, widths)
    }

    fn cell_width(fm: &FontManager) -> f32 {
        fm.cell_width().approx_as::<f32>().unwrap()
    }

    fn shape(
        cache: &mut ShapingCache,
        fm: &mut FontManager,
        window: &(Vec<TChar>, Vec<u8>),
        keys: VisibleRowKeys<'_>,
    ) -> Vec<Arc<ShapedLine>> {
        let tags = [FormatTag {
            start: 0,
            end: window.0.len(),
            ..FormatTag::default()
        }];
        let cell_w = cell_width(fm);
        cache.shape_visible(
            &VisibleContent {
                chars: &window.0,
                widths: &window.1,
                tags: &tags,
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: keys,
            },
            fm,
            cell_w,
            LigatureShaping::Disabled,
        )
    }

    fn shape_run(
        cache: &mut ShapingCache,
        fm: &FontManager,
        text: &str,
        block: Option<BlockPlacement>,
    ) -> super::ShapedRun {
        let mut run = text_run(text, &vec![1; text.chars().count()]);
        run.block = block;
        cache.shape_run_via_run_cache(&run, fm, cell_width(fm), LigatureShaping::Disabled)
    }

    fn block_of(line: &ShapedLine) -> Vec<ShapedBlock> {
        line.runs.iter().filter_map(|run| run.block).collect()
    }

    #[test]
    fn a_scaled_run_shapes_separately_from_the_same_text_unscaled() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();

        let plain = shape_run(&mut cache, &fm, "A", None);
        let scaled = shape_run(&mut cache, &fm, "A", Some(placement(2, 1, 0)));
        assert_eq!(cache.stats().run_misses, 2, "two identities, two shapes");
        assert_eq!(cache.stats().run_hits, 0);
        assert!(plain.block.is_none(), "ordinary text carries no sizing");
        assert!(scaled.block.is_some(), "a block run carries its sizing");

        shape_run(&mut cache, &fm, "A", None);
        shape_run(&mut cache, &fm, "A", Some(placement(2, 1, 0)));
        assert_eq!(
            cache.stats().run_hits,
            2,
            "each identity hits its own entry"
        );
        assert_eq!(cache.stats().run_misses, 2);
    }

    #[test]
    fn the_run_cache_distinguishes_sizes() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();

        shape_run(&mut cache, &fm, "A", Some(placement(2, 1, 0)));
        shape_run(&mut cache, &fm, "A", Some(placement(3, 1, 0)));
        assert_eq!(cache.stats().run_misses, 2, "another scale is another run");

        shape_run(&mut cache, &fm, "A", Some(placement(2, 2, 0)));
        assert_eq!(cache.stats().run_misses, 3, "another width is another run");
    }

    #[test]
    fn the_rows_of_one_block_share_one_shaped_template() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();

        let top = shape_run(&mut cache, &fm, "A", Some(placement(2, 1, 0)));
        let lower = shape_run(&mut cache, &fm, "A", Some(placement(2, 1, 1)));
        assert_eq!(cache.stats().run_misses, 1, "the first row shapes the text");
        assert_eq!(cache.stats().run_hits, 1, "the lower row reuses it");
        assert_eq!(top.glyphs.len(), lower.glyphs.len());
        assert_eq!(top.glyphs[0].glyph_id, lower.glyphs[0].glyph_id);
        assert_eq!(top.glyphs[0].x_px.to_bits(), lower.glyphs[0].x_px.to_bits());
        assert_eq!(lower.block.unwrap().placement.dy, 1);
    }

    #[test]
    fn a_block_run_carries_its_size_and_scaled_positions() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let cw = cell_width(&fm);

        let run = shape_run(&mut cache, &fm, "ab", Some(placement(2, 1, 0)));
        let block = run.block.unwrap();
        assert_eq!(
            block.size_px,
            scaled_size_px(fm.rasterization_ppem(), sizing(2, 1))
        );
        assert_eq!(block.natural_columns, 2);
        // The second glyph sits one cell on, at the block's scale.
        let step = run.glyphs[1].x_px - run.glyphs[0].x_px;
        let expected = 2.0 * cw;
        assert!((step - expected).abs() < 1e-3, "step {step}, cell {cw}");
    }

    #[test]
    fn a_block_at_scale_one_is_placed_like_ordinary_text() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();

        let plain = shape_run(&mut cache, &fm, "ab", None);
        let block = shape_run(&mut cache, &fm, "ab", Some(placement(1, 1, 0)));
        assert_eq!(
            block.block.unwrap().size_px,
            <u16 as ApproxFrom<f32, RoundToNearest>>::approx_from(fm.rasterization_ppem()).unwrap()
        );
        for (a, b) in plain.glyphs.iter().zip(&block.glyphs) {
            assert_eq!(a.glyph_id, b.glyph_id);
            assert_eq!(a.x_px.to_bits(), b.x_px.to_bits());
        }
    }

    #[test]
    fn a_blocks_origin_stays_on_the_unscaled_grid() {
        let fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let cw = cell_width(&fm);

        let mut run = text_run("a", &[1]);
        run.col_start = 5;
        run.block = Some(placement(3, 1, 0));
        let shaped = cache.shape_run_via_run_cache(&run, &fm, cw, LigatureShaping::Disabled);
        let expected = 5.0 * cw;
        assert!(
            (shaped.glyphs[0].x_px - expected).abs() < 1e-3,
            "origin {}, expected {expected}",
            shaped.glyphs[0].x_px
        );
    }

    #[test]
    fn blocks_are_shaped_when_the_epochs_do_not_line_up_with_the_lines() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let window = join(&[row_with_block(b'a', Some(b'X'), b'b', 2)]);
        let spans = [span(0, 1, 0, 2, 1, b'X')];
        // Three epochs for one line: the keys belong to another window.
        let epochs = [1, 2, 3];
        let keys = VisibleRowKeys::new(
            freminal_common::buffer_states::row_number::RowNumber::ZERO,
            &epochs,
        )
        .with_multicells(&spans);

        let lines = shape(&mut cache, &mut fm, &window, keys);

        assert_eq!(block_of(&lines[0]).len(), 1, "the block is still drawn");
        assert_eq!(lines[0].runs.len(), 3);
    }

    #[test]
    fn a_lower_row_of_a_block_is_shaped_with_its_row_number() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let top = row_with_block(b'a', Some(b'X'), b'b', 2);
        let lower = row_with_block(b'a', None, b'b', 2);
        let window = join(&[top, lower]);
        let spans = [span(0, 1, 0, 2, 1, b'X'), span(1, 1, 1, 2, 1, b'X')];
        let epochs = [1, 1];
        let keys = VisibleRowKeys::new(
            freminal_common::buffer_states::row_number::RowNumber::ZERO,
            &epochs,
        )
        .with_multicells(&spans);

        let lines = shape(&mut cache, &mut fm, &window, keys);

        assert_eq!(block_of(&lines[0])[0].placement.dy, 0);
        assert_eq!(block_of(&lines[1])[0].placement.dy, 1);
    }

    #[test]
    fn a_line_with_a_block_shapes_it_as_a_run_of_its_own() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let window = join(&[row_with_block(b'a', Some(b'X'), b'b', 2)]);
        let spans = [span(0, 1, 0, 2, 1, b'X')];
        let epochs = [1];
        let keys = VisibleRowKeys::new(
            freminal_common::buffer_states::row_number::RowNumber::ZERO,
            &epochs,
        )
        .with_multicells(&spans);

        let lines = shape(&mut cache, &mut fm, &window, keys);

        let runs = &lines[0].runs;
        assert_eq!(runs.len(), 3, "text before, the block, text after");
        assert!(runs[0].block.is_none() && runs[2].block.is_none());
        assert_eq!(runs[0].col_start, 0);
        assert_eq!(runs[1].col_start, 1);
        assert_eq!(runs[2].col_start, 3, "text after resumes past the block");
        let block = runs[1].block.unwrap();
        assert_eq!(block.placement.sizing, sizing(2, 1));
        assert_eq!(block.placement.columns, 2);
        assert_eq!(block.placement.dy, 0);
    }

    #[test]
    fn a_window_without_spans_shapes_every_cell_as_ordinary_text() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let window = join(&[row_with_block(b'a', Some(b'X'), b'b', 2)]);
        let epochs = [1];

        let lines = shape(
            &mut cache,
            &mut fm,
            &window,
            VisibleRowKeys::new(
                freminal_common::buffer_states::row_number::RowNumber::ZERO,
                &epochs,
            ),
        );

        assert_eq!(block_of(&lines[0]).len(), 0);
        assert_eq!(lines[0].runs.len(), 1, "one ordinary run");
    }

    #[test]
    fn the_lower_rows_of_a_block_reuse_the_top_rows_shaping() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let window = join(&[
            row_with_block(b'a', Some(b'X'), b'b', 2),
            row_with_block(b'c', None, b'd', 2),
        ]);
        let spans = [span(0, 1, 0, 2, 1, b'X'), span(1, 1, 1, 2, 1, b'X')];
        let epochs = [1, 2];
        let keys = VisibleRowKeys::new(
            freminal_common::buffer_states::row_number::RowNumber::ZERO,
            &epochs,
        )
        .with_multicells(&spans);

        let lines = shape(&mut cache, &mut fm, &window, keys);

        let top = lines[0].runs[1].block.unwrap();
        let lower_run = &lines[1].runs[1];
        let lower = lower_run.block.unwrap();
        assert_eq!(top.placement.dy, 0);
        assert_eq!(lower.placement.dy, 1);
        assert_eq!(top.size_px, lower.size_px);
        assert!(!lower_run.glyphs.is_empty(), "the slice has glyphs to draw");
        assert_eq!(
            lower_run.glyphs[0].glyph_id, lines[0].runs[1].glyphs[0].glyph_id,
            "the lower row draws the block's text, not its own space"
        );
        // 'a', block, 'b' / 'c', block, 'd': five distinct texts, one shared.
        assert_eq!(cache.stats().run_misses, 5);
        assert_eq!(cache.stats().run_hits, 1, "the lower row hit the template");
    }

    #[test]
    fn another_block_sizing_under_the_same_epoch_reshapes_the_line() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let window = join(&[row_with_block(b'a', Some(b'X'), b'b', 2)]);
        let epochs = [1];

        let double = [span(0, 1, 0, 2, 1, b'X')];
        let keys = VisibleRowKeys::new(
            freminal_common::buffer_states::row_number::RowNumber::ZERO,
            &epochs,
        )
        .with_multicells(&double);
        let first = shape(&mut cache, &mut fm, &window, keys);
        let size_double = block_of(&first[0])[0].size_px;

        // Same epoch, same characters, same block width: only the scale
        // differs, so only the key and the line hash can tell.
        let window3 = join(&[row_with_block(b'a', Some(b'X'), b'b', 3)]);
        let triple = [span(0, 1, 0, 3, 1, b'X')];
        let keys3 = VisibleRowKeys::new(
            freminal_common::buffer_states::row_number::RowNumber::ZERO,
            &epochs,
        )
        .with_multicells(&triple);
        let before = cache.stats();
        let second = shape(&mut cache, &mut fm, &window3, keys3);
        let size_triple = block_of(&second[0])[0].size_px;

        assert_eq!(cache.stats().misses - before.misses, 1, "re-shaped");
        assert_eq!(cache.stats().keyed_hits, before.keyed_hits);
        assert!(size_triple > size_double, "{size_triple} > {size_double}");
    }

    #[test]
    fn the_line_hash_tells_block_sizings_apart_when_keys_differ() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let window = join(&[row_with_block(b'a', Some(b'X'), b'b', 2)]);
        let double = [span(0, 1, 0, 2, 1, b'X')];
        let epochs_a = [1];
        let keys = VisibleRowKeys::new(RowNumber::ZERO, &epochs_a).with_multicells(&double);
        shape(&mut cache, &mut fm, &window, keys);
        let before = cache.stats();

        // A new epoch sends the lookup to the hash. The characters and widths
        // are identical and so is the block's size in columns; only the scale
        // and width split differ.
        let scaled = [span(0, 1, 0, 1, 2, b'X')];
        let epochs_b = [2];
        let keys = VisibleRowKeys::new(RowNumber::ZERO, &epochs_b).with_multicells(&scaled);
        shape(&mut cache, &mut fm, &window, keys);
        assert_eq!(cache.stats().misses - before.misses, 1, "re-shaped");

        // The same sizing under another epoch is a hash hit.
        let epochs_c = [3];
        let keys = VisibleRowKeys::new(RowNumber::ZERO, &epochs_c).with_multicells(&scaled);
        let before = cache.stats();
        shape(&mut cache, &mut fm, &window, keys);
        assert_eq!(cache.stats().misses, before.misses);
        assert_eq!(cache.stats().hits - before.hits, 1);
    }

    #[test]
    fn a_lower_rows_block_text_decides_its_line_hash() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        // The lower row's characters are a space either way; only the span
        // knows the block text.
        let window = join(&[row_with_block(b'c', None, b'd', 2)]);
        let x = [span(0, 1, 1, 2, 1, b'X')];
        let y = [span(0, 1, 1, 2, 1, b'Y')];
        let epochs_x = [1];
        let keys_x = VisibleRowKeys::new(RowNumber::ZERO, &epochs_x).with_multicells(&x);
        let a = shape(&mut cache, &mut fm, &window, keys_x);

        let epochs_y = [2];
        let keys_y = VisibleRowKeys::new(RowNumber::ZERO, &epochs_y).with_multicells(&y);
        let before = cache.stats();
        let b = shape(&mut cache, &mut fm, &window, keys_y);

        assert_eq!(cache.stats().misses - before.misses, 1, "text changed");
        assert_ne!(
            a[0].runs[1].glyphs[0].glyph_id,
            b[0].runs[1].glyphs[0].glyph_id
        );
    }

    #[test]
    fn a_font_size_change_resizes_blocks() {
        let mut fm = test_font_manager();
        let mut cache = ShapingCache::new();
        let window = join(&[row_with_block(b'a', Some(b'X'), b'b', 2)]);
        let spans = [span(0, 1, 0, 2, 1, b'X')];
        let epochs = [1];
        let keys = VisibleRowKeys::new(
            freminal_common::buffer_states::row_number::RowNumber::ZERO,
            &epochs,
        )
        .with_multicells(&spans);

        let before = shape(&mut cache, &mut fm, &window, keys);
        let size_before = block_of(&before[0])[0].size_px;
        assert_eq!(
            size_before,
            scaled_size_px(fm.rasterization_ppem(), sizing(2, 1))
        );

        assert!(fm.set_font_size(fm.font_size_pt() + 8.0).unwrap());
        // Production clears the cache on every font change.
        cache.clear();
        let stats = cache.stats();
        let after = shape(&mut cache, &mut fm, &window, keys);
        let size_after = block_of(&after[0])[0].size_px;

        assert_eq!(cache.stats().misses - stats.misses, 1, "re-shaped");
        assert_eq!(
            size_after,
            scaled_size_px(fm.rasterization_ppem(), sizing(2, 1))
        );
        assert!(size_after > size_before, "{size_after} > {size_before}");
    }
}
