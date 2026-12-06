// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Run segmentation and text shaping via `harfrust`.
//!
//! Splits visible terminal content into [`TextRun`] spans based on format changes
//! and font-face boundaries, then shapes each run to produce glyph IDs and advances.
//! Results are cached per-line for incremental updates.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use rustc_hash::FxHasher;

use conv2::{ConvUtil, ValueFrom};

use freminal_common::buffer_states::{
    cluster_table::ClusterLookup,
    fonts::{BlinkState, FontDecorationFlags, FontWeight},
    format_tag::FormatTag,
    tchar::TChar,
    unicode_cells::{CodepointWidth, codepoint_width},
};
use freminal_terminal_emulator::LineWidth;

use super::font_manager::{FaceId, FontManager, GlyphStyle};
use super::ligature_shaping::LigatureShaping;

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
/// Stores `(content_hash, Arc<ShapedLine>)` per row index.  On each snapshot,
/// only re-shape rows whose content hash changed.  Cache hits return an `Arc`
/// clone (refcount bump) instead of a deep clone.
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
    /// Per-line cache: `(hash, shaped_line)`.
    entries: Vec<Option<(u64, Arc<ShapedLine>)>>,
    /// Cumulative hit/miss tally across every
    /// [`Self::shape_visible`] call since the last [`Self::reset_stats`].
    stats: ShapingCacheStats,
    /// Content-addressed run-level glyph-template cache.
    run_cache: RunCache,
    /// Buffers the glyph placement of a run-cache miss fills and clears,
    /// kept between runs so a miss does not allocate them again.
    glyph_scratch: GlyphScratch,
}

/// Content-addressed key for [`RunCache`].
///
/// Equality is structural over all four fields — deliberately not a
/// hash-only lookup, so a hash collision can never be mistaken for a real
/// match. `text` is owned because a `TextRun`'s text does not outlive the
/// `shape_visible` call that built it, while cache entries must survive
/// across calls.
///
/// `char_widths` is part of the key, not just `text`: [`TextRun::text`]
/// carries every code point of every cell, but not where one cell ends and
/// the next begins, and a cell's stored width need not match what its text
/// would get on its own. A base followed by a mark in one cell
/// (`e` + U+0301, widths `[1, 0]`) and the same two code points in two
/// cells (widths `[1, 1]`), or a base character alone at width 1 versus
/// width 2, produce byte-identical `text` with different cell layouts.
/// Without `char_widths` in the key, the second run's cache lookup would hit
/// the first run's entry and reuse its glyph placement, corrupting the
/// second run's cell-grid layout (glyphs would occupy the wrong number of
/// columns) even though nothing about the actual shaping call was wrong.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RunCacheKey {
    /// The font face the run resolved to.
    face_id: FaceId,
    /// The ligature mode this run was shaped in. Part of the key
    /// because the same text shapes to different glyphs with `calt`/`liga`
    /// on versus off.
    ligatures: LigatureShaping,
    /// The run's UTF-8 text content.
    text: String,
    /// Per-character column widths, cloned from [`TextRun::char_widths`].
    /// See this struct's doc comment for why `text` alone is not a
    /// sufficient key.
    char_widths: Vec<usize>,
}

/// Position-independent shaped-glyph template for one run, cached at the
/// canonical position `col_start = 0` and canonical pixel cell width `1.0`.
///
/// At those canonical values `build_shaped_glyphs`/`build_tofu_glyphs`
/// compute `x_px` as exactly the glyph's column offset *within the run*
/// (`0.0`, `1.0`, `2.0`, ...), independent of where the run actually sits on
/// the line or how wide a cell is in pixels. Rebasing to a concrete
/// `col_start`/`cell_width` is then just
/// `(template_x_px + col_start) * cell_width` — see
/// [`build_shaped_run_from_template`].
///
/// `Arc<[TemplateGlyph]>`, not `Vec<TemplateGlyph>`: a cache hit (current or
/// promoted-from-previous) then costs one refcount bump, never a deep clone
/// of the glyph vector. Only a genuine miss builds the `Vec` (once, in
/// [`shape_run_canonical`]) and converts it into the `Arc` that gets stored.
type GlyphTemplate = Arc<[TemplateGlyph]>;

/// One glyph of a [`GlyphTemplate`]: the canonical [`ShapedGlyph`] plus, for a
/// glyph that shares its cell with another, the font-given placement.
///
/// Nearly every glyph is alone in its cell (every glyph of a line of
/// single-code-point cells), so the placement lives behind a pointer that is
/// `None` for them: the template then costs the glyph's own size plus one
/// pointer per glyph, instead of carrying the offsets and the cell width in
/// every glyph. Rebasing reads the whole template, so its size is a cost on
/// every run-cache hit.
#[derive(Debug, Clone)]
struct TemplateGlyph {
    /// The glyph at canonical position and cell width.
    glyph: ShapedGlyph,
    /// Set for a glyph of a cell of several glyphs; `None` for a glyph alone
    /// in its cell, which sits on the grid with no offset.
    placement: Option<Box<CellPlacement>>,
}

/// The font-given placement of a glyph in a cell of several glyphs.
///
/// The offsets are fractions of an em, not pixels, so the template stays
/// independent of the font size just as `x_px` stays independent of the cell
/// width: rebasing multiplies them by the pixels-per-em it is given.
#[derive(Debug, Clone, Copy)]
struct CellPlacement {
    /// Horizontal shift from `glyph.x_px`, in ems.
    x_offset_em: f32,
    /// Upward shift, in ems.
    y_offset_em: f32,
    /// For a further glyph of a cell: the cell's width in columns. Rebasing
    /// drops the glyph when its pen position (`x_offset_em`, measured from
    /// the cell origin) is at or beyond that width in pixels, because the
    /// cell's pixel width is unknown until then. `None` for a cell's first
    /// glyph, which is never dropped.
    confined_to_columns: Option<usize>,
}

impl TemplateGlyph {
    /// A glyph alone in its cell: on the grid, no offset, never dropped.
    const fn alone(glyph: ShapedGlyph) -> Self {
        Self {
            glyph,
            placement: None,
        }
    }

    /// A glyph of a cell of several glyphs, with its offsets and (for a
    /// further glyph) the cell's width in columns.
    ///
    /// All-zero offsets with no confinement are the same as being alone, and
    /// are stored that way.
    fn placed(
        glyph: ShapedGlyph,
        x_offset_em: f32,
        y_offset_em: f32,
        confined_to_columns: Option<usize>,
    ) -> Self {
        let is_default = x_offset_em.to_bits() == 0
            && y_offset_em.to_bits() == 0
            && confined_to_columns.is_none();
        Self {
            glyph,
            placement: (!is_default).then(|| {
                Box::new(CellPlacement {
                    x_offset_em,
                    y_offset_em,
                    confined_to_columns,
                })
            }),
        }
    }

    /// Horizontal shift from the grid position, in ems; `0.0` when alone.
    fn x_offset_em(&self) -> f32 {
        self.placement.as_ref().map_or(0.0, |p| p.x_offset_em)
    }

    /// Upward shift, in ems; `0.0` when alone.
    fn y_offset_em(&self) -> f32 {
        self.placement.as_ref().map_or(0.0, |p| p.y_offset_em)
    }

    /// The width in columns of the cell this further glyph is confined to;
    /// `None` for a glyph that is never dropped.
    fn confined_to_columns(&self) -> Option<usize> {
        self.placement.as_ref().and_then(|p| p.confined_to_columns)
    }

    /// Give a cell's first glyph the offsets the font put on it, once a
    /// second glyph shows the cell holds several.
    fn set_offsets(&mut self, x_offset_em: f32, y_offset_em: f32) {
        let confined_to_columns = self.confined_to_columns();
        *self = Self::placed(
            self.glyph.clone(),
            x_offset_em,
            y_offset_em,
            confined_to_columns,
        );
    }
}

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
    /// Templates cached during the in-progress (or most recent) miss-bearing
    /// call.
    current: HashMap<RunCacheKey, GlyphTemplate>,
    /// Templates cached during the miss-bearing call before that. Evicted
    /// wholesale the next time [`Self::rotate`] runs.
    previous: HashMap<RunCacheKey, GlyphTemplate>,
}

impl RunCache {
    /// Age `current` into `previous`, discarding whatever was in `previous`
    /// before. Called at most once per miss-bearing `shape_visible` call.
    fn rotate(&mut self) {
        self.previous = std::mem::take(&mut self.current);
    }

    /// Drop every cached template in both generations.
    ///
    /// Needed alongside [`ShapingCache::clear`]: font rebuilds can reuse
    /// `FaceId` values for entirely different font data, and `FaceId` is
    /// part of [`RunCacheKey`] but says nothing about *which* font backs it.
    fn clear(&mut self) {
        self.current.clear();
        self.previous.clear();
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
    /// Not `const`: `RunCache`'s `HashMap`
    /// fields have no `const` constructor.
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
            misses: 0,
            run_hits: 0,
            run_misses: 0,
        };
    }

    /// Shape all visible lines, using cached results where possible.
    ///
    /// `visible_chars`, `visible_widths` and `visible_tags` come directly
    /// from the `TerminalSnapshot`; `visible_widths` is the column span of
    /// each `visible_chars` entry and must be the same length.  The function
    /// splits them into per-line segments, hashes each line, and only
    /// re-shapes lines whose hash changed.
    ///
    /// Returns a `Vec<Arc<ShapedLine>>` with one entry per visible line.
    /// Cache hits are cheap `Arc` refcount bumps — no deep clone.
    // `visible_line_widths` must accompany per-line data for correct shaping;
    // bundling it into a struct would just wrap an existing slice parameter.
    #[allow(clippy::too_many_arguments)]
    pub fn shape_visible(
        &mut self,
        visible_chars: &[TChar],
        visible_widths: &[u8],
        visible_tags: &[FormatTag],
        clusters: &impl ClusterLookup,
        term_width: usize,
        font_manager: &mut FontManager,
        cell_width: f32,
        ligatures: LigatureShaping,
        visible_line_widths: &[LineWidth],
    ) -> Vec<Arc<ShapedLine>> {
        let lines = split_into_lines(visible_chars, visible_widths);
        let line_count = lines.len();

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
            let lw = visible_line_widths
                .get(line_idx)
                .copied()
                .unwrap_or_default();

            // Include line_width in hash so cache invalidates when DECDWL/DECDHL changes.
            let mut line_hash = hash_line(
                line_chars,
                line_widths,
                visible_tags,
                clusters,
                global_offset,
            );
            {
                let mut h = FxHasher::default();
                line_hash.hash(&mut h);
                std::mem::discriminant(&lw).hash(&mut h);
                line_hash = h.finish();
            }

            let shaped = if let Some((_h, shaped_line)) = self
                .entries
                .get(line_idx)
                .and_then(|e| e.as_ref())
                .filter(|(h, _)| *h == line_hash)
            {
                // Cache hit — reuse via Arc refcount bump.
                self.stats.hits = self.stats.hits.saturating_add(1);
                Arc::clone(shaped_line)
            } else {
                // Cache miss — segment and shape.
                self.stats.misses = self.stats.misses.saturating_add(1);
                if !run_cache_rotated {
                    self.run_cache.rotate();
                    run_cache_rotated = true;
                }
                let runs = segment_line(
                    line_chars,
                    line_widths,
                    visible_tags,
                    clusters,
                    global_offset,
                    term_width,
                    font_manager,
                );
                let shaped_runs =
                    self.shape_runs_via_run_cache(&runs, font_manager, cell_width, ligatures);
                let shaped_line = Arc::new(ShapedLine {
                    runs: shaped_runs,
                    line_width: lw,
                });
                self.entries[line_idx] = Some((line_hash, Arc::clone(&shaped_line)));
                shaped_line
            };

            result.push(shaped);

            // Advance past this line's chars + the NewLine separator.
            global_offset += line_chars.len() + 1; // +1 for the NewLine
        }

        result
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
        let key = RunCacheKey {
            face_id: run.face_id,
            ligatures,
            text: run.text.clone(),
            char_widths: run.char_widths.clone(),
        };

        let template = if let Some(template) = self.run_cache_lookup(&key) {
            template
        } else {
            self.stats.run_misses = self.stats.run_misses.saturating_add(1);
            let glyphs = shape_run_canonical(run, font_manager, ligatures, &mut self.glyph_scratch);
            let template: GlyphTemplate = Arc::from(glyphs);
            self.run_cache.current.insert(key, Arc::clone(&template));
            template
        };

        build_shaped_run_from_template(
            run,
            &template,
            cell_width,
            font_manager.rasterization_ppem(),
        )
    }

    /// Look up `key` in [`Self::run_cache`]: current generation first (so
    /// duplicate runs within the same call — e.g. two identical rows in one
    /// frame — hit each other), then the previous generation. A previous-
    /// generation hit is promoted into the current generation (an `Arc`
    /// clone, not a deep copy) so it survives the *next* rotation too, per
    /// [`RunCache`]'s two-generation bound.
    ///
    /// Returns `None` on a genuine miss in both generations; the caller is
    /// responsible for shaping and inserting in that case (kept out of this
    /// method so it doesn't need `font_manager` just to record a hit).
    fn run_cache_lookup(&mut self, key: &RunCacheKey) -> Option<GlyphTemplate> {
        if let Some(template) = self.run_cache.current.get(key) {
            self.stats.run_hits = self.stats.run_hits.saturating_add(1);
            return Some(Arc::clone(template));
        }
        if let Some(template) = self.run_cache.previous.get(key) {
            self.stats.run_hits = self.stats.run_hits.saturating_add(1);
            let template = Arc::clone(template);
            self.run_cache
                .current
                .insert(key.clone(), Arc::clone(&template));
            return Some(template);
        }
        None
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
#[inline]
fn split_into_lines<'a>(chars: &'a [TChar], widths: &'a [u8]) -> Vec<LineSlices<'a>> {
    debug_assert_eq!(
        chars.len(),
        widths.len(),
        "visible_widths must be parallel to visible_chars"
    );
    let mut lines = Vec::new();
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

/// Compute a content hash for a single line, incorporating both character data
/// and the format tags that overlap this line's range.
///
/// Uses `FxHasher` (non-cryptographic) for speed — these hashes are cache keys,
/// not security-sensitive.
fn hash_line(
    line_chars: &[TChar],
    line_widths: &[u8],
    tags: &[FormatTag],
    clusters: &impl ClusterLookup,
    global_offset: usize,
) -> u64 {
    let mut hasher = FxHasher::default();

    // Hash character content.
    for ch in line_chars {
        match ch {
            TChar::Ascii(b) => {
                0u8.hash(&mut hasher); // discriminant
                b.hash(&mut hasher);
            }
            TChar::Utf8(..) | TChar::Cluster(_) => {
                1u8.hash(&mut hasher);
                // Hash the text, not a cluster's id: an id only means something
                // relative to its table.
                ch.as_bytes_with(clusters).hash(&mut hasher);
            }
            TChar::Space => 2u8.hash(&mut hasher),
            TChar::NewLine => 3u8.hash(&mut hasher),
        }
    }

    // Hash the column spans: the same text at a different width lays out
    // differently, so it must not hit the same cache entry.
    line_widths.hash(&mut hasher);

    // Hash overlapping tags.
    let line_end = global_offset + line_chars.len();
    for tag in tags {
        if tag.start >= line_end {
            break; // Tags are sorted by start; no more can overlap.
        }
        if tag.end <= global_offset {
            continue;
        }
        // This tag overlaps our line — hash its properties.
        tag.start.hash(&mut hasher);
        tag.end.hash(&mut hasher);
        tag.colors.hash(&mut hasher);
        tag.font_weight.hash(&mut hasher);
        tag.font_decorations.hash(&mut hasher);
        tag.url.hash(&mut hasher);
        tag.blink.hash(&mut hasher);
    }

    hasher.finish()
}

// ---------------------------------------------------------------------------
//  Run segmentation
// ---------------------------------------------------------------------------

/// Find the `FormatTag` that covers position `global_pos` in the flat array.
///
/// Falls back to `FormatTag::default()` if no tag covers the position.
fn tag_at_position(tags: &[FormatTag], global_pos: usize) -> &FormatTag {
    // Tags are sorted by start; find the last tag whose start <= global_pos.
    // We search linearly from the end for simplicity — visible lines are short.
    for tag in tags.iter().rev() {
        if tag.start <= global_pos && global_pos < tag.end {
            return tag;
        }
    }

    // No tag covers this position — this can occur when the snapshot's tag
    // list is empty or when a character falls outside all tag ranges (e.g.
    // after a partial snapshot or during a buffer transition).  Fall back to
    // the first tag if one exists, otherwise use a static default tag with
    // default colors and no decorations.
    tags.first().unwrap_or_else(|| {
        // This is a compile-time-known static default, safe to leak.
        static DEFAULT_TAG: FormatTag = FormatTag {
            start: 0,
            end: usize::MAX,
            colors: freminal_common::buffer_states::cursor::StateColors {
                color: freminal_common::colors::TerminalColor::Default,
                background_color: freminal_common::colors::TerminalColor::DefaultBackground,
                underline_color: freminal_common::colors::TerminalColor::DefaultUnderlineColor,
                reverse_video: freminal_common::buffer_states::cursor::ReverseVideo::Off,
            },
            font_weight: FontWeight::Normal,
            font_decorations: FontDecorationFlags::empty(),
            url: None,
            blink: freminal_common::buffer_states::fonts::BlinkState::None,
        };
        &DEFAULT_TAG
    })
}

/// Check if two tags have the same visual format (ignoring position).
#[inline]
fn same_format(a: &FormatTag, b: &FormatTag) -> bool {
    a.font_weight == b.font_weight
        && a.font_decorations == b.font_decorations
        && a.colors == b.colors
        && a.url == b.url
        && a.blink == b.blink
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
    let first_tag = tag_at_position(tags, global_offset);
    let first_style = GlyphStyle::from_format(&first_tag.font_weight, first_tag.font_decorations);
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
        let tag = tag_at_position(tags, gpos);
        let style = GlyphStyle::from_format(&tag.font_weight, tag.font_decorations);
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
                font_weight: current_tag.font_weight,
                font_decorations: current_tag.font_decorations,
                colors: current_tag.colors,
                url: current_tag.url.clone(),
                text: std::mem::take(&mut run_text),
                char_widths: std::mem::take(&mut run_char_widths),
                blink: current_tag.blink,
            });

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
            font_weight: current_tag.font_weight,
            font_decorations: current_tag.font_decorations,
            colors: current_tag.colors,
            url: current_tag.url.clone(),
            text: run_text,
            char_widths: run_char_widths,
            blink: current_tag.blink,
        });
    }

    runs
}

/// Convert a `TChar` to a `char`: the cell's first code point, which picks the
/// font face for the whole cell.
fn tchar_to_char(tch: &TChar, clusters: &impl ClusterLookup) -> char {
    match tch {
        TChar::Ascii(b) => char::from(*b),
        TChar::Space => ' ',
        TChar::NewLine => '\n',
        TChar::Utf8(..) | TChar::Cluster(_) => {
            std::str::from_utf8(tch.as_bytes_with(clusters))
                .ok()
                .and_then(|s| s.chars().next())
                .unwrap_or('\u{FFFD}') // replacement character
        }
    }
}

/// Append every code point of one cell to the run text and its column widths.
///
/// The cell's stored `width` goes to its first code point and 0 to each
/// further one, so the widths still sum to the cell's columns and the shaper
/// sees the base together with its marks. A cell whose bytes are not valid
/// UTF-8 (or are empty) contributes one U+FFFD, as [`tchar_to_char`] reports.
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
            let cell = std::str::from_utf8(tch.as_bytes_with(clusters))
                .ok()
                .filter(|s| !s.is_empty());
            if let Some(cell) = cell {
                text.push_str(cell);
                widths.push(width);
                widths.extend(cell.chars().skip(1).map(|_| 0));
            } else {
                text.push('\u{FFFD}');
                widths.push(width);
            }
        }
        TChar::Ascii(_) | TChar::Space | TChar::NewLine => {
            text.push(tchar_to_char(tch, clusters));
            widths.push(width);
        }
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
                text: std::mem::take(&mut run_text),
                char_widths: std::mem::take(&mut run_char_widths),
                blink: BlinkState::None,
            });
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
    build_shaped_run_from_template(
        run,
        &template,
        cell_width,
        font_manager.rasterization_ppem(),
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

/// Rebase a canonical [`GlyphTemplate`] (`col_start = 0`, pixel
/// `cell_width = 1.0`) onto `run`'s real column position and pixel cell
/// width, and attach `run`'s current metadata (style, colors, URL, blink,
/// `col_start`).
///
/// `pixels_per_em` turns the template's em-fraction offsets (a mark's
/// font-given position over its base) into pixels. A further glyph of a cell
/// whose pen position then lies at or beyond the cell's right edge is
/// dropped (see [`build_shaped_glyphs`] for the rule).
///
/// The metadata always comes from `run` — the caller — never from whatever
/// run originally produced the template. That is what makes a run-cache hit
/// safe: `RunCacheKey` covers only `(face_id, ligatures, text, char_widths)`,
/// so a hit can legitimately reuse glyph *shapes* from a differently-styled
/// or differently-positioned prior run, but must never leak that prior run's
/// style/color/URL/blink/position.
fn build_shaped_run_from_template(
    run: &TextRun,
    template: &[TemplateGlyph],
    cell_width: f32,
    pixels_per_em: f32,
) -> ShapedRun {
    let col_start_f: f32 = run.col_start.approx_as::<f32>().unwrap_or(0.0);
    // Every glyph but a dropped one is kept, so the vector is sized for the
    // whole template up front; a filtered iterator would report no lower
    // bound and the vector would grow by reallocation.
    let mut glyphs = Vec::with_capacity(template.len());
    for g in template {
        // Dropped unless the pen position is strictly inside the span; an
        // unordered comparison (a NaN offset) drops the glyph too.
        let confined_out = g.confined_to_columns().is_some_and(|columns| {
            let span_px = columns.approx_as::<f32>().unwrap_or(0.0) * cell_width;
            (g.x_offset_em() * pixels_per_em).partial_cmp(&span_px)
                != Some(std::cmp::Ordering::Less)
        });
        if confined_out {
            continue;
        }
        glyphs.push(ShapedGlyph {
            x_px: rebased_x(g, col_start_f, cell_width, pixels_per_em),
            y_offset: g.y_offset_em() * pixels_per_em,
            ..g.glyph.clone()
        });
    }

    ShapedRun {
        glyphs,
        col_start: run.col_start,
        style: run.style,
        font_weight: run.font_weight,
        font_decorations: run.font_decorations,
        colors: run.colors,
        url: run.url.clone(),
        blink: run.blink,
    }
}

/// The pixel x of a template glyph rebased to `col_start` and `cell_width`:
/// the cell-grid position plus the font's own offset.
///
/// Almost every glyph has no offset (it is alone in its cell), and adding
/// `0.0 * pixels_per_em` changes nothing, so that case skips the fused
/// multiply-add, which is a library call on targets without a hardware one.
/// The results are the same bits either way (see the tests).
fn rebased_x(g: &TemplateGlyph, col_start: f32, cell_width: f32, pixels_per_em: f32) -> f32 {
    let on_grid = (g.glyph.x_px + col_start) * cell_width;
    let x_offset_em = g.x_offset_em();
    if x_offset_em == 0.0 {
        on_grid
    } else {
        x_offset_em.mul_add(pixels_per_em, on_grid)
    }
}

/// What `harfrust` produced for one run, as glyph placement needs it.
struct ShaperOutput<'a> {
    /// Glyph identities and cluster values, in output order.
    infos: &'a [harfrust::GlyphInfo],
    /// Advances and offsets in font units, parallel to `infos`. A missing
    /// entry reads as zero.
    positions: &'a [harfrust::GlyphPosition],
    /// The face's font units per em, which converts `positions` to ems.
    units_per_em: f32,
}

/// The glyphs shaped from one cell so far, while [`build_shaped_glyphs`]
/// walks the shaper output.
struct CellGlyphs {
    /// Char index where the cell starts.
    cell: usize,
    /// Index in the output vector of the cell's first glyph.
    first_glyph: usize,
    /// The cell's width in columns: the columns of its first glyph.
    columns: usize,
    /// Glyphs of the cell seen so far.
    glyph_count: usize,
    /// The first glyph's `(x_offset, y_offset)` in font units.
    first_offset: (i32, i32),
    /// Sum of the advances of the cell's glyphs seen so far, in font units.
    pen: i32,
}

/// Buffers [`build_shaped_glyphs`] fills for one run and clears for the next,
/// so placing a run does not allocate them again.
///
/// Holding one in the [`ShapingCache`] keeps the capacity across the runs of a
/// frame; each run overwrites the contents, so nothing carries over.
#[derive(Debug, Default)]
struct GlyphScratch {
    /// `(byte offset, char index)` for every char of the run text.
    /// `harfrust` cluster values are byte offsets into the UTF-8 input; the
    /// widths are indexed by char.
    byte_to_char: Vec<(usize, usize)>,
    /// `cum_cols[i]` is the sum of the run's `char_widths[0..i]`, so the
    /// column of any char index is an O(1) lookup.
    cum_cols: Vec<usize>,
    /// The run text as chars, for routing box-drawing code points to the
    /// procedural renderer.
    run_chars: Vec<char>,
}

impl GlyphScratch {
    /// Overwrite the buffers with the lookups for `run_text` and its widths.
    fn fill(&mut self, run_text: &str, char_widths: &[usize]) {
        self.byte_to_char.clear();
        self.byte_to_char.extend(
            run_text
                .char_indices()
                .enumerate()
                .map(|(ci, (bi, _))| (bi, ci)),
        );
        self.run_chars.clear();
        self.run_chars.extend(run_text.chars());
        self.cum_cols.clear();
        self.cum_cols.reserve(char_widths.len() + 1);
        self.cum_cols.push(0);
        for &w in char_widths {
            self.cum_cols
                .push(self.cum_cols.last().copied().unwrap_or(0) + w);
        }
    }
}

/// The char index of the glyph at `glyph_idx` with cluster value `cluster`,
/// or `fallback` when the cluster is not a char boundary.
fn char_of_cluster(byte_to_char: &[(usize, usize)], cluster: u32, fallback: usize) -> usize {
    // `u32 -> usize` for byte-offset indexing; lossless on all 64-bit
    // targets. On hypothetical 32-bit hosts, falls back to 0, which is a
    // safe sentinel that the binary search handles.
    let cluster_byte = usize::value_from(cluster).unwrap_or(0);
    byte_to_char
        .binary_search_by_key(&cluster_byte, |&(b, _)| b)
        .map_or_else(|_| fallback, |pos| byte_to_char[pos].1)
}

/// Maps the cluster values `harfrust` reports for one run back to the run's
/// cells and columns, over the lookups in a filled [`GlyphScratch`].
struct RunCells<'a> {
    /// Per-code-point column widths (the cell's width on its first code
    /// point, 0 on the rest).
    char_widths: &'a [usize],
    /// See [`GlyphScratch::byte_to_char`].
    byte_to_char: &'a [(usize, usize)],
    /// See [`GlyphScratch::cum_cols`].
    cum_cols: &'a [usize],
}

impl<'a> RunCells<'a> {
    const fn new(char_widths: &'a [usize], scratch: &'a GlyphScratch) -> Self {
        Self {
            char_widths,
            byte_to_char: scratch.byte_to_char.as_slice(),
            cum_cols: scratch.cum_cols.as_slice(),
        }
    }

    /// Number of chars in the run.
    const fn char_count(&self) -> usize {
        self.char_widths.len()
    }

    /// The char index of the glyph at `glyph_idx` with cluster value
    /// `cluster`, or `fallback` when the cluster is not a char boundary.
    fn char_of_cluster(&self, cluster: u32, fallback: usize) -> usize {
        char_of_cluster(self.byte_to_char, cluster, fallback)
    }

    /// The char index where the cell holding `char_idx` starts: a width-0 code
    /// point belongs to the cell of the code point before it.
    fn cell_start(&self, char_idx: usize) -> usize {
        let mut idx = char_idx;
        while idx > 0 && self.char_widths.get(idx).copied() == Some(0) {
            idx -= 1;
        }
        idx
    }

    /// The cell the glyph at `glyph_idx` belongs to, as its starting char
    /// index. A glyph whose cluster is not a char boundary (malformed shaper
    /// output) is assigned by position, clamped to the run.
    fn cell_of_glyph(&self, glyph_idx: usize, info: &harfrust::GlyphInfo) -> usize {
        let char_idx = self.char_of_cluster(
            info.cluster,
            glyph_idx.min(self.char_count().saturating_sub(1)),
        );
        self.cell_start(char_idx)
    }

    /// Column of the start of the cell at char index `cell`.
    fn column_of(&self, cell: usize) -> usize {
        self.cum_cols.get(cell).copied().unwrap_or(0)
    }

    /// The char index where the glyphs after `glyph_idx` first leave
    /// `cell`, or the end of the run when none does. For left-to-right text a
    /// glyph owns the chars from its cell up to this index.
    fn next_cell_after(
        &self,
        infos: &[harfrust::GlyphInfo],
        glyph_idx: usize,
        cell: usize,
    ) -> usize {
        infos
            .iter()
            .enumerate()
            .skip(glyph_idx + 1)
            .map(|(next_idx, next)| {
                self.cell_start(self.char_of_cluster(next.cluster, next_idx.min(self.char_count())))
            })
            .find(|&next_cell| next_cell != cell)
            .unwrap_or_else(|| self.char_count())
    }
}

/// Build template glyphs from `harfrust` output, snapping to the cell grid.
///
/// The cell grid is authoritative: glyph positions are snapped to column
/// boundaries.  When ligatures are active, a single glyph may cover multiple
/// input characters.  Its `cell_width` is the sum of those characters'
/// individual widths so it spans the correct number of terminal cells.
///
/// A cell can hold several code points (a base and its marks): the run's
/// `char_widths` carry the cell's width on its first code point and 0 on the
/// rest.  The glyphs shaped from one cell are consecutive and map to the same
/// cell, whether `harfrust` merged their clusters (the default: every glyph of
/// a grapheme carries the base's cluster) or kept one per code point.  The
/// cell's first glyph in output order owns the cell's columns; each further
/// glyph advances 0 columns and sits at the cell origin plus the advances of
/// the cell's earlier glyphs plus its own font-unit offset, which is where the
/// font puts a mark over its base.  In a cell of several glyphs every glyph
/// carries its offsets (right-to-left output lists a mark before its base);
/// a glyph alone in its cell sits on the grid with no offset.
///
/// Every glyph of a cell stays inside the cell's column span, because glyphs
/// drawn into the neighbouring cells would cover their content. The rule
/// (terminal specifications are silent on it; this keeps the grid intact):
/// the cell's first glyph is always drawn; a further colour (emoji) glyph is
/// never drawn, since a colour glyph is fitted to a cell width and cannot be
/// shifted or clipped to a mark's position, so an unfused ZWJ sequence shows
/// its first component in the cell; any other further glyph is drawn only
/// when its pen position (cell origin plus the advances before it plus its
/// own x offset) lies inside the span, a test made when the template is
/// rebased to pixels (see `confined_to_columns`).  A mark positioned over
/// its base starts inside the span and is unaffected.
///
/// A run in which every cell is one code point (no width-0 entry) has no cell
/// to track across glyphs, so it takes [`place_single_code_point_cells`]
/// unless the shaper gave one code point several glyphs; every other run takes
/// [`place_glyphs_by_cell`]. The two produce the same glyphs wherever both
/// apply.
///
/// `scratch` must have been filled for the run (see [`GlyphScratch::fill`]);
/// it is read, not changed.
fn build_shaped_glyphs(
    shaped: &ShaperOutput<'_>,
    char_widths: &[usize],
    col_start: usize,
    face_id: FaceId,
    is_color: bool,
    cell_width: f32,
    scratch: &GlyphScratch,
) -> Vec<TemplateGlyph> {
    if !char_widths.contains(&0)
        && let Some(glyphs) = place_single_code_point_cells(
            shaped,
            char_widths,
            col_start,
            face_id,
            is_color,
            cell_width,
            scratch,
        )
    {
        return glyphs;
    }
    place_glyphs_by_cell(
        shaped,
        char_widths,
        col_start,
        face_id,
        is_color,
        cell_width,
        scratch,
    )
}

/// [`build_shaped_glyphs`] for a run whose cells are each one code point:
/// every glyph owns the chars from its own to the next glyph's, with no cell
/// of several glyphs to follow.
///
/// Returns `None` when two consecutive glyphs come from the same code point
/// (the shaper split one character in two), which only
/// [`place_glyphs_by_cell`] places.
fn place_single_code_point_cells(
    shaped: &ShaperOutput<'_>,
    char_widths: &[usize],
    col_start: usize,
    face_id: FaceId,
    is_color: bool,
    cell_width: f32,
    scratch: &GlyphScratch,
) -> Option<Vec<TemplateGlyph>> {
    let infos = shaped.infos;
    let num_chars = char_widths.len();
    let cum_cols = scratch.cum_cols.as_slice();
    let mut glyphs: Vec<TemplateGlyph> = Vec::with_capacity(infos.len());
    let mut previous_char: Option<usize> = None;

    for (glyph_idx, info) in infos.iter().enumerate() {
        // Map byte offset to char index. Fallback: glyph index clamped to
        // range (should only trigger on malformed shaper output).
        let char_idx = char_of_cluster(
            &scratch.byte_to_char,
            info.cluster,
            glyph_idx.min(num_chars.saturating_sub(1)),
        );
        if previous_char == Some(char_idx) {
            return None;
        }
        previous_char = Some(char_idx);

        // A glyph owns the chars from its own up to the next glyph's; the last
        // glyph owns through the end of the run.
        let next_char_idx = infos.get(glyph_idx + 1).map_or(num_chars, |next| {
            char_of_cluster(
                &scratch.byte_to_char,
                next.cluster,
                (glyph_idx + 1).min(num_chars),
            )
        });

        let cw = if next_char_idx > char_idx {
            cum_cols
                .get(next_char_idx)
                .copied()
                .unwrap_or(cum_cols[cum_cols.len() - 1])
                - cum_cols.get(char_idx).copied().unwrap_or(0)
        } else {
            // Defensive: glyph covers zero characters (shouldn't happen).
            char_widths.get(char_idx).copied().unwrap_or(1)
        };

        let col_for_glyph = col_start + cum_cols.get(char_idx).copied().unwrap_or(0);
        let x_px = col_for_glyph.approx_as::<f32>().unwrap_or(0.0) * cell_width;

        // Source char, but only for a single-char glyph: a ligature spanning
        // several chars has no single source char and must not be treated as
        // procedural.
        let source_char = if next_char_idx == char_idx + 1 {
            scratch.run_chars.get(char_idx).copied().unwrap_or('\0')
        } else {
            '\0'
        };

        glyphs.push(TemplateGlyph::alone(ShapedGlyph {
            glyph_id: u16::value_from(info.glyph_id).unwrap_or(0),
            x_px,
            y_offset: 0.0,
            face_id,
            is_color,
            cell_width: cw,
            source_char,
        }));
    }

    Some(glyphs)
}

/// [`build_shaped_glyphs`] for any run: follows the cell each glyph belongs
/// to, so a cell of several code points is placed as one.
fn place_glyphs_by_cell(
    shaped: &ShaperOutput<'_>,
    char_widths: &[usize],
    col_start: usize,
    face_id: FaceId,
    is_color: bool,
    cell_width: f32,
    scratch: &GlyphScratch,
) -> Vec<TemplateGlyph> {
    let infos = shaped.infos;
    let mut glyphs: Vec<TemplateGlyph> = Vec::with_capacity(infos.len());
    let cells = RunCells::new(char_widths, scratch);

    // Char-index → source char, for routing box-drawing codepoints to the
    // procedural renderer.
    let run_chars = scratch.run_chars.as_slice();

    let to_em = |font_units: i32| -> f32 {
        font_units.approx_as::<f32>().unwrap_or(0.0) / shaped.units_per_em
    };

    let mut current_cell: Option<CellGlyphs> = None;

    for (glyph_idx, info) in infos.iter().enumerate() {
        let cell_idx = cells.cell_of_glyph(glyph_idx, info);
        let position = shaped.positions.get(glyph_idx).copied().unwrap_or_default();

        // Cell-grid x position from the cumulative column offset.
        let col_for_glyph = col_start + cells.column_of(cell_idx);
        let x_px = col_for_glyph.approx_as::<f32>().unwrap_or(0.0) * cell_width;

        let gid = u16::value_from(info.glyph_id).unwrap_or(0);

        // A further glyph of the cell the previous glyph belongs to: it
        // advances no columns and is placed by the font.
        if let Some(cell) = current_cell.as_mut().filter(|c| c.cell == cell_idx) {
            let pen_before = cell.pen;
            cell.pen = cell.pen.saturating_add(position.x_advance);
            cell.glyph_count += 1;
            if is_color {
                // A colour glyph is fitted to a cell width: a further one
                // cannot be placed inside the cell, so it is not drawn.
                continue;
            }
            if cell.glyph_count == 2
                && let Some(first) = glyphs.get_mut(cell.first_glyph)
            {
                first.set_offsets(to_em(cell.first_offset.0), to_em(cell.first_offset.1));
            }
            glyphs.push(TemplateGlyph::placed(
                ShapedGlyph {
                    glyph_id: gid,
                    x_px,
                    y_offset: 0.0,
                    face_id,
                    is_color,
                    cell_width: 0,
                    source_char: '\0',
                },
                to_em(pen_before.saturating_add(position.x_offset)),
                to_em(position.y_offset),
                Some(cell.columns),
            ));
            continue;
        }

        // Determine how many input characters this glyph covers: from its
        // cell up to the cell of the next glyph that starts a different cell,
        // or through the end of the run for the last such glyph.
        let next_cell_idx = cells.next_cell_after(infos, glyph_idx, cell_idx);

        // Total cell width = sum of char_widths for all characters in the cluster.
        let cw = if next_cell_idx > cell_idx {
            cells
                .cum_cols
                .get(next_cell_idx)
                .copied()
                .unwrap_or(cells.cum_cols[cells.cum_cols.len() - 1])
                - cells.column_of(cell_idx)
        } else {
            // Defensive: glyph covers zero characters (shouldn't happen).
            char_widths.get(cell_idx).copied().unwrap_or(1)
        };

        current_cell = Some(CellGlyphs {
            cell: cell_idx,
            first_glyph: glyphs.len(),
            columns: cw,
            glyph_count: 1,
            first_offset: (position.x_offset, position.y_offset),
            pen: position.x_advance,
        });

        // Source char, but only for single-char clusters — a ligature spanning
        // multiple chars, or a cell with combining marks, has no single source
        // char and must not be treated as procedural.
        let source_char = if next_cell_idx == cell_idx + 1 {
            run_chars.get(cell_idx).copied().unwrap_or('\0')
        } else {
            '\0'
        };

        glyphs.push(TemplateGlyph::alone(ShapedGlyph {
            glyph_id: gid,
            x_px,
            y_offset: 0.0, // Set from the font only when the cell has several glyphs.
            face_id,
            is_color,
            cell_width: cw,
            source_char,
        }));
    }

    glyphs
}

/// Produce tofu (glyph 0) glyphs when no face is available: one per cell,
/// since the code points after a cell's first have no column of their own.
fn build_tofu_glyphs(
    char_widths: &[usize],
    col_start: usize,
    face_id: FaceId,
    cell_width: f32,
) -> Vec<TemplateGlyph> {
    let mut glyphs = Vec::with_capacity(char_widths.len());
    let mut col = col_start;

    for &cw in char_widths.iter().filter(|&&cw| cw != 0) {
        let x_px = col.approx_as::<f32>().unwrap_or(0.0) * cell_width;

        glyphs.push(TemplateGlyph::alone(ShapedGlyph {
            glyph_id: 0,
            x_px,
            y_offset: 0.0,
            face_id,
            is_color: false,
            cell_width: cw,
            source_char: '\0',
        }));

        col += cw;
    }

    glyphs
}

// ---------------------------------------------------------------------------
//  Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::test_support::natural_widths;
    use freminal_common::buffer_states::cluster_table::{ClusterTable, ClusterTableView};
    use freminal_common::config::Config;

    /// Helper: create a default `FontManager` for tests.
    fn test_font_manager() -> FontManager {
        FontManager::new(&Config::default(), 1.0).unwrap()
    }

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
            font_weight: FontWeight::Bold,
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
        }
    }

    // -- Line splitting --

    #[test]
    fn split_empty() {
        let chars: Vec<TChar> = vec![];
        let widths = natural_widths(&chars);
        let lines = split_into_lines(&chars, &widths);
        assert_eq!(lines.len(), 1); // One empty trailing line.
        assert_eq!(lines[0].0, [] as [TChar; 0]);
        assert_eq!(lines[0].1, [] as [u8; 0]);
    }

    #[test]
    fn split_single_line() {
        let chars = vec![TChar::Ascii(b'A'), TChar::Ascii(b'B')];
        let widths = natural_widths(&chars);
        let lines = split_into_lines(&chars, &widths);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].0.len(), 2);
    }

    #[test]
    fn split_two_lines() {
        let chars = vec![TChar::Ascii(b'A'), TChar::NewLine, TChar::Ascii(b'B')];
        let widths = natural_widths(&chars);
        let lines = split_into_lines(&chars, &widths);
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
        let lines = split_into_lines(&chars, &widths);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].1, [1, 2]);
        assert!(lines[1].0.is_empty() && lines[1].1.is_empty());
        assert_eq!(lines[2].1, [1]);
        for (line_chars, line_widths) in &lines {
            assert_eq!(line_chars.len(), line_widths.len());
        }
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

    #[test]
    fn shape_visible_run_columns_follow_stored_widths_on_later_lines() {
        let mut fm = test_font_manager();
        #[allow(clippy::cast_precision_loss)]
        let cell_w = fm.cell_width() as f32;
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
            &chars,
            &widths,
            &tags,
            &ClusterTableView::default(),
            80,
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
            &[],
        );
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].runs.len(), 2);
        assert_eq!(lines[1].runs[1].col_start, 2);
    }

    #[test]
    fn changed_width_with_same_text_is_a_cache_miss() {
        let mut fm = test_font_manager();
        #[allow(clippy::cast_precision_loss)]
        let cell_w = fm.cell_width() as f32;
        let mut cache = ShapingCache::new();
        let chars = vec![TChar::Ascii(b'a'), TChar::Ascii(b'b')];
        let tags = vec![make_tag(0, 2)];
        for widths in [[1u8, 1], [2, 1]] {
            let _ = cache.shape_visible(
                &chars,
                &widths,
                &tags,
                &ClusterTableView::default(),
                80,
                &mut fm,
                cell_w,
                LigatureShaping::Disabled,
                &[],
            );
        }
        assert_eq!(cache.stats().misses, 2, "a width change must re-shape");
        assert_eq!(cache.stats().hits, 0);
    }

    #[test]
    fn placeholder_line_widths_wide_is_two_and_mark_is_one() {
        let mut fm = test_font_manager();
        #[allow(clippy::cast_precision_loss)]
        let cell_w = fm.cell_width() as f32;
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
            &chars,
            &natural_widths(&chars),
            &tags,
            &ClusterTableView::default(),
            80,
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
            &[],
        );
        assert_eq!(r1.len(), 1);

        // Second call with identical input — cache hit.
        let r2 = cache.shape_visible(
            &chars,
            &natural_widths(&chars),
            &tags,
            &ClusterTableView::default(),
            80,
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
            &[],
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
            &chars1,
            &natural_widths(&chars1),
            &tags,
            &ClusterTableView::default(),
            80,
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
            &[],
        );

        // Change content.
        let chars2 = vec![TChar::Ascii(b'Y')];
        let r2 = cache.shape_visible(
            &chars2,
            &natural_widths(&chars2),
            &tags,
            &ClusterTableView::default(),
            80,
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
            &[],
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
    /// `RunCacheKey`, `run_b` would incorrectly hit `run_a`'s cached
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
        // covered by `RunCacheKey` differs: style, font_weight, colors,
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
            url: Some(Arc::new(freminal_common::buffer_states::url::Url {
                id: None,
                url: "https://example.invalid".to_string(),
            })),
            blink: BlinkState::Slow,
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
        let lines = split_into_lines(&chars, &widths);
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

    // -- build_shaped_glyphs: ligature-aware cluster mapping --

    /// Grid placement of `infos` with no font-unit positions: the glyphs as
    /// the shaper's cluster values alone place them.
    fn grid_glyphs(
        infos: &[harfrust::GlyphInfo],
        run_text: &str,
        char_widths: &[usize],
        col_start: usize,
        face_id: FaceId,
        is_color: bool,
        cell_width: f32,
    ) -> Vec<ShapedGlyph> {
        let shaped = ShaperOutput {
            infos,
            positions: &[],
            units_per_em: 1000.0,
        };
        let mut scratch = GlyphScratch::default();
        scratch.fill(run_text, char_widths);
        build_shaped_glyphs(
            &shaped,
            char_widths,
            col_start,
            face_id,
            is_color,
            cell_width,
            &scratch,
        )
        .into_iter()
        .map(|g| g.glyph)
        .collect()
    }

    /// Helper: construct a `GlyphInfo` with just the fields we need.
    fn make_glyph_info(glyph_id: u32, cluster: u32) -> harfrust::GlyphInfo {
        let mut info = harfrust::GlyphInfo::default();
        info.glyph_id = glyph_id;
        info.cluster = cluster;
        info
    }

    #[test]
    fn build_glyphs_no_ligature_ascii() {
        // 3 ASCII chars "ABC", each 1 byte, no ligatures.
        // Shaper output: 3 glyphs, clusters [0, 1, 2].
        let infos = [
            make_glyph_info(65, 0),
            make_glyph_info(66, 1),
            make_glyph_info(67, 2),
        ];
        let text = "ABC";
        let char_widths = [1, 1, 1];
        let cell_width = 10.0;

        let glyphs = grid_glyphs(
            &infos,
            text,
            &char_widths,
            0,
            FaceId::PrimaryRegular,
            false,
            cell_width,
        );

        assert_eq!(glyphs.len(), 3);
        for (i, g) in glyphs.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let expected_x = i as f32 * cell_width;
            assert!(
                (g.x_px - expected_x).abs() < f32::EPSILON,
                "glyph {i}: expected x={expected_x}, got x={}",
                g.x_px
            );
            assert_eq!(g.cell_width, 1, "glyph {i} should be 1 cell wide");
        }
    }

    #[test]
    fn build_glyphs_two_char_ligature() {
        // "->" (2 ASCII bytes) → shaper produces 1 ligature glyph.
        // Cluster value = 0 (byte offset of '-').
        let infos = [make_glyph_info(999, 0)]; // single ligature glyph
        let text = "->";
        let char_widths = [1, 1]; // each source char is 1 cell
        let cell_width = 10.0;

        let glyphs = grid_glyphs(
            &infos,
            text,
            &char_widths,
            0,
            FaceId::PrimaryRegular,
            false,
            cell_width,
        );

        assert_eq!(glyphs.len(), 1);
        assert_eq!(
            glyphs[0].cell_width, 2,
            "ligature glyph should span 2 cells"
        );
        assert!(
            glyphs[0].x_px.abs() < f32::EPSILON,
            "ligature should start at column 0"
        );
    }

    #[test]
    fn build_glyphs_three_char_ligature() {
        // "===" (3 ASCII bytes) → shaper produces 1 ligature glyph.
        let infos = [make_glyph_info(888, 0)];
        let text = "===";
        let char_widths = [1, 1, 1];
        let cell_width = 10.0;

        let glyphs = grid_glyphs(
            &infos,
            text,
            &char_widths,
            0,
            FaceId::PrimaryRegular,
            false,
            cell_width,
        );

        assert_eq!(glyphs.len(), 1);
        assert_eq!(
            glyphs[0].cell_width, 3,
            "3-char ligature should span 3 cells"
        );
    }

    #[test]
    fn build_glyphs_ligature_with_col_start_offset() {
        // "->" ligature starting at column 5 (e.g., second run in a line).
        let infos = [make_glyph_info(999, 0)];
        let text = "->";
        let char_widths = [1, 1];
        let cell_width = 10.0;
        let col_start = 5;

        let glyphs = grid_glyphs(
            &infos,
            text,
            &char_widths,
            col_start,
            FaceId::PrimaryRegular,
            false,
            cell_width,
        );

        assert_eq!(glyphs.len(), 1);
        assert_eq!(glyphs[0].cell_width, 2);
        #[allow(clippy::cast_precision_loss)]
        let expected_x = col_start as f32 * cell_width;
        assert!(
            (glyphs[0].x_px - expected_x).abs() < f32::EPSILON,
            "expected x={expected_x}, got x={}",
            glyphs[0].x_px
        );
    }

    #[test]
    fn build_glyphs_mixed_ligature_and_normal() {
        // "a->b" — 'a' is normal, "->" forms a ligature, 'b' is normal.
        // Shaper produces 3 glyphs: glyph_a(cluster=0), glyph_lig(cluster=1),
        // glyph_b(cluster=3).
        let infos = [
            make_glyph_info(97, 0),  // 'a' at byte 0
            make_glyph_info(999, 1), // '->' ligature at byte 1
            make_glyph_info(98, 3),  // 'b' at byte 3
        ];
        let text = "a->b";
        let char_widths = [1, 1, 1, 1]; // a, -, >, b
        let cell_width = 10.0;

        let glyphs = grid_glyphs(
            &infos,
            text,
            &char_widths,
            0,
            FaceId::PrimaryRegular,
            false,
            cell_width,
        );

        assert_eq!(glyphs.len(), 3);

        // 'a' at column 0, width 1
        assert!(glyphs[0].x_px.abs() < f32::EPSILON);
        assert_eq!(glyphs[0].cell_width, 1);

        // '->' ligature at column 1, width 2
        assert!((glyphs[1].x_px - 10.0).abs() < f32::EPSILON);
        assert_eq!(glyphs[1].cell_width, 2, "ligature should span 2 cells");

        // 'b' at column 3, width 1
        assert!((glyphs[2].x_px - 30.0).abs() < f32::EPSILON);
        assert_eq!(glyphs[2].cell_width, 1);
    }

    #[test]
    fn build_glyphs_ligature_with_multibyte_chars() {
        // Mix of ASCII and multi-byte: "é->" where é is 2 bytes (U+00E9).
        // byte offsets: é=0(2 bytes), '-'=2, '>'=3
        // Shaper: glyph_e(cluster=0), glyph_lig(cluster=2)
        let infos = [
            make_glyph_info(200, 0), // 'é' at byte 0
            make_glyph_info(999, 2), // '->' ligature at byte 2
        ];
        let text = "é->";
        let char_widths = [1, 1, 1]; // é, -, >
        let cell_width = 10.0;

        let glyphs = grid_glyphs(
            &infos,
            text,
            &char_widths,
            0,
            FaceId::PrimaryRegular,
            false,
            cell_width,
        );

        assert_eq!(glyphs.len(), 2);

        // 'é' at column 0, width 1
        assert!(glyphs[0].x_px.abs() < f32::EPSILON);
        assert_eq!(glyphs[0].cell_width, 1);

        // '->' ligature at column 1, width 2
        assert!((glyphs[1].x_px - 10.0).abs() < f32::EPSILON);
        assert_eq!(glyphs[1].cell_width, 2);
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

    #[test]
    fn build_glyphs_wide_char_not_confused_with_ligature() {
        // A single wide CJK character — 1 glyph, 1 char, width 2.
        // This is NOT a ligature; the single char just has two columns.
        let infos = [make_glyph_info(500, 0)];
        let text = "中"; // U+4E2D, 3 bytes in UTF-8
        let char_widths = [2]; // wide char
        let cell_width = 10.0;

        let glyphs = grid_glyphs(
            &infos,
            text,
            &char_widths,
            0,
            FaceId::PrimaryRegular,
            false,
            cell_width,
        );

        assert_eq!(glyphs.len(), 1);
        assert_eq!(
            glyphs[0].cell_width, 2,
            "wide char should span 2 cells (not a ligature)"
        );
        assert!(glyphs[0].x_px.abs() < f32::EPSILON);
    }

    // --- cached-plan output-identity vs an uncached one-shot shape ---

    /// One shaped glyph's full identity: glyph id, source cluster, and the
    /// positional data (advances + offsets). Positions are included because
    /// `kern` is always force-enabled in the feature list, so a plan-caching
    /// regression could change advances/offsets without changing glyph ids —
    /// comparing ids alone would miss it.
    type GlyphIdentity = (u16, u32, i32, i32, i32, i32);

    /// Collect the full per-glyph identity (id, cluster, x/y advance, x/y
    /// offset) from a shaped `GlyphBuffer`.
    fn glyph_identities(output: &harfrust::GlyphBuffer) -> Vec<GlyphIdentity> {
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
    /// caches entirely by building the `FontRef`, `ShaperData` and `Shaper`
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
        let font_ref = harfrust::FontRef::from_index(bytes, index).expect("face must parse");
        let shaper_data = harfrust::ShaperData::new(&font_ref);
        let shaper = shaper_data.shaper(&font_ref).build();

        let mut buffer = harfrust::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let output = shaper.shape(
            buffer,
            harfrust::ShapeOptions::new().features(ligatures.features()),
        );
        glyph_identities(&output)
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
    /// `ShaperData` and the compiled `ShapePlan` and shaping with the cached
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
    use super::{FormatTag, ShapingCache, ShapingCacheStats};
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
            chars,
            &natural_widths(chars),
            &tags,
            &ClusterTableView::default(),
            width,
            fm,
            cell_w,
            LigatureShaping::Disabled,
            &[],
        );
        cache.stats()
    }

    fn fixture() -> (FontManager, ShapingCache) {
        (
            FontManager::new(&Config::default(), 1.0).unwrap(),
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
    /// different `RunCacheKey`-irrelevant position) now hit the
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
    use crate::gui::test_support::natural_widths;
    use freminal_common::buffer_states::cluster_table::{ClusterTable, ClusterTableView};
    use freminal_common::config::Config;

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

    fn test_font_manager() -> FontManager {
        FontManager::new(&Config::default(), 1.0).unwrap()
    }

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
            chars,
            widths,
            &one_tag(),
            table,
            80,
            fm,
            cell_w,
            LigatureShaping::Disabled,
            &[],
        );
        assert_eq!(lines.len(), 1);
        lines.remove(0)
    }

    fn glyph(glyph_id: u16, cell_width: usize, x_px: f32) -> ShapedGlyph {
        ShapedGlyph {
            glyph_id,
            x_px,
            y_offset: 0.0,
            face_id: FaceId::PrimaryRegular,
            is_color: false,
            cell_width,
            source_char: '\0',
        }
    }

    fn info(glyph_id: u32, cluster: u32) -> harfrust::GlyphInfo {
        let mut info = harfrust::GlyphInfo::default();
        info.glyph_id = glyph_id;
        info.cluster = cluster;
        info
    }

    fn position(x_advance: i32, x_offset: i32, y_offset: i32) -> harfrust::GlyphPosition {
        let mut position = harfrust::GlyphPosition::default();
        position.x_advance = x_advance;
        position.x_offset = x_offset;
        position.y_offset = y_offset;
        position
    }

    /// Place `infos`/`positions` for `text` at 1000 font units per em.
    fn place(
        infos: &[harfrust::GlyphInfo],
        positions: &[harfrust::GlyphPosition],
        text: &str,
        widths: &[usize],
        cell_width: f32,
    ) -> Vec<TemplateGlyph> {
        place_in_face(
            infos,
            positions,
            text,
            widths,
            cell_width,
            FaceId::PrimaryRegular,
        )
    }

    /// [`place`] for glyphs of `face_id` (the emoji face makes them colour).
    fn place_in_face(
        infos: &[harfrust::GlyphInfo],
        positions: &[harfrust::GlyphPosition],
        text: &str,
        widths: &[usize],
        cell_width: f32,
        face_id: FaceId,
    ) -> Vec<TemplateGlyph> {
        let mut scratch = GlyphScratch::default();
        scratch.fill(text, widths);
        build_shaped_glyphs(
            &ShaperOutput {
                infos,
                positions,
                units_per_em: 1000.0,
            },
            widths,
            0,
            face_id,
            face_id == FaceId::Emoji,
            cell_width,
            &scratch,
        )
    }

    /// Place and then rebase onto a run at `col_start` with 10px columns and
    /// 20px per em: the glyphs the renderer would be given.
    fn drawn(
        infos: &[harfrust::GlyphInfo],
        positions: &[harfrust::GlyphPosition],
        text: &str,
        widths: &[usize],
        face_id: FaceId,
    ) -> Vec<ShapedGlyph> {
        let template = place_in_face(infos, positions, text, widths, 1.0, face_id);
        let run = TextRun {
            col_start: 0,
            text: text.to_string(),
            char_widths: widths.to_vec(),
            face_id,
            ..make_one_cell_run()
        };
        build_shaped_run_from_template(&run, &template, 10.0, 20.0).glyphs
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

    /// The shaper's own offsets for a glyph that is alone in its cell are not
    /// applied: such a glyph stays on the grid.
    #[test]
    fn a_glyph_alone_in_its_cell_ignores_the_shapers_offsets() {
        let glyphs = place(&[info(65, 0)], &[position(600, 123, 456)], "A", &[1], 10.0);
        assert_eq!(glyphs.len(), 1);
        assert!(glyphs[0].x_offset_em().abs() < f32::EPSILON);
        assert!(glyphs[0].y_offset_em().abs() < f32::EPSILON);
        assert_eq!(glyphs[0].glyph.source_char, 'A');
    }

    // -- placement of the glyphs of one cell --

    /// `e` + U+0301 then `a`, with the shaper's default merged clusters (the
    /// mark carries the base's cluster): the mark advances no columns, sits at
    /// the cell origin plus the base's advance plus its own offset, and the
    /// next cell keeps its own column.
    #[test]
    fn a_mark_with_the_bases_cluster_is_placed_by_the_font_over_its_cell() {
        let glyphs = place(
            &[info(1, 0), info(2, 0), info(3, 3)],
            &[
                position(600, 0, 0),
                position(0, -300, 200),
                position(600, 0, 0),
            ],
            "e\u{0301}a",
            &[1, 0, 1],
            10.0,
        );
        assert_eq!(glyphs.len(), 3);
        assert_eq!(glyphs[0].glyph.cell_width, 1);
        assert_eq!(glyphs[0].glyph.source_char, '\0', "a cell with a mark");
        assert!(glyphs[0].glyph.x_px.abs() < f32::EPSILON);
        assert_eq!(glyphs[1].glyph.cell_width, 0, "a mark advances no columns");
        assert!(glyphs[1].glyph.x_px.abs() < f32::EPSILON, "cell origin");
        assert!(
            (glyphs[1].x_offset_em() - 0.3).abs() < 1e-6,
            "(600 - 300)/1000"
        );
        assert!((glyphs[1].y_offset_em() - 0.2).abs() < 1e-6);
        assert_eq!(glyphs[2].glyph.cell_width, 1);
        assert_eq!(glyphs[2].glyph.source_char, 'a');
        assert!(
            (glyphs[2].glyph.x_px - 10.0).abs() < f32::EPSILON,
            "column 1"
        );
        assert!(glyphs[2].x_offset_em().abs() < f32::EPSILON);
    }

    /// The same cell shaped with one cluster per code point places the same.
    #[test]
    fn a_mark_with_its_own_cluster_is_placed_the_same_way() {
        let glyphs = place(
            &[info(1, 0), info(2, 1), info(3, 3)],
            &[
                position(600, 0, 0),
                position(0, -300, 200),
                position(600, 0, 0),
            ],
            "e\u{0301}a",
            &[1, 0, 1],
            10.0,
        );
        assert_eq!(glyphs.len(), 3);
        assert_eq!(glyphs[1].glyph.cell_width, 0);
        assert!((glyphs[1].x_offset_em() - 0.3).abs() < 1e-6);
        assert!((glyphs[1].y_offset_em() - 0.2).abs() < 1e-6);
        assert!((glyphs[2].glyph.x_px - 10.0).abs() < f32::EPSILON);
    }

    /// Right-to-left output lists the mark before its base: the first glyph of
    /// the cell owns the columns whichever it is, and every glyph of the cell
    /// carries the font's offsets.
    #[test]
    fn a_mark_listed_before_its_base_still_shares_the_cell() {
        let glyphs = place(
            &[info(2, 0), info(1, 0)],
            &[position(0, 50, 120), position(600, 0, 0)],
            "\u{05E9}\u{05BC}",
            &[1, 0],
            10.0,
        );
        assert_eq!(glyphs.len(), 2);
        assert_eq!(glyphs[0].glyph.cell_width, 1, "first glyph owns the cell");
        assert!((glyphs[0].x_offset_em() - 0.05).abs() < 1e-6);
        assert!((glyphs[0].y_offset_em() - 0.12).abs() < 1e-6);
        assert_eq!(glyphs[1].glyph.cell_width, 0);
        assert!(
            glyphs[1].x_offset_em().abs() < 1e-6,
            "pen after the mark's zero advance is 0"
        );
        assert!(glyphs[1].y_offset_em().abs() < 1e-6);
    }

    /// A wide cell with a mark spans two columns once; the mark adds none, and
    /// the cell after it starts at column 2.
    #[test]
    fn a_wide_cell_with_a_mark_spans_two_columns() {
        let glyphs = place(
            &[info(1, 0), info(2, 0), info(3, 4)],
            &[
                position(1000, 0, 0),
                position(0, 10, 0),
                position(600, 0, 0),
            ],
            "中\u{0301}b",
            &[2, 0, 1],
            10.0,
        );
        assert_eq!(glyphs[0].glyph.cell_width, 2);
        assert_eq!(glyphs[1].glyph.cell_width, 0);
        assert!((glyphs[2].glyph.x_px - 20.0).abs() < f32::EPSILON);
    }

    /// A ligature across plain cells still covers all of them.
    #[test]
    fn a_ligature_across_cells_still_covers_their_columns() {
        let glyphs = place(
            &[info(9, 0), info(3, 2)],
            &[position(1200, 0, 0), position(600, 0, 0)],
            "->a",
            &[1, 1, 1],
            10.0,
        );
        assert_eq!(glyphs[0].glyph.cell_width, 2);
        assert_eq!(glyphs[1].glyph.cell_width, 1);
        assert!((glyphs[1].glyph.x_px - 20.0).abs() < f32::EPSILON);
    }

    /// Rebasing converts the em offsets to pixels with the font size, keeps the
    /// cell grid position of the cell, and leaves a template glyph without
    /// offsets exactly where it was.
    #[test]
    fn rebasing_converts_em_offsets_to_pixels() {
        let run = TextRun {
            col_start: 3,
            ..make_one_cell_run()
        };
        let template = [
            TemplateGlyph::placed(glyph(1, 1, 0.0), 0.0, 0.0, None),
            TemplateGlyph::placed(glyph(2, 0, 0.0), 0.25, 0.5, Some(1)),
        ];
        let shaped = build_shaped_run_from_template(&run, &template, 10.0, 20.0);
        assert!((shaped.glyphs[0].x_px - 30.0).abs() < f32::EPSILON);
        assert!(shaped.glyphs[0].y_offset.abs() < f32::EPSILON);
        assert!(
            (shaped.glyphs[1].x_px - 35.0).abs() < f32::EPSILON,
            "30 + 0.25 * 20"
        );
        assert!(
            (shaped.glyphs[1].y_offset - 10.0).abs() < f32::EPSILON,
            "0.5 * 20"
        );
    }

    fn make_one_cell_run() -> TextRun {
        TextRun {
            col_start: 0,
            col_count: 1,
            face_id: FaceId::PrimaryRegular,
            style: GlyphStyle::from_format(&FontWeight::Normal, FontDecorationFlags::empty()),
            font_weight: FontWeight::Normal,
            font_decorations: FontDecorationFlags::empty(),
            colors: freminal_common::buffer_states::cursor::StateColors::default(),
            url: None,
            text: "e\u{0301}".to_string(),
            char_widths: vec![1, 0],
            blink: BlinkState::None,
        }
    }

    // -- confinement to the cell's columns --

    /// A ZWJ sequence the font does not fuse is three colour glyphs, each
    /// with a full-em advance: only the first is drawn, in the cell's two
    /// columns, and the cell after it keeps its own column.
    #[test]
    fn an_unfused_colour_sequence_draws_only_its_first_glyph_inside_the_cell() {
        let text = "a\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}b";
        let widths = [1, 2, 0, 0, 0, 0, 1];
        // Byte offsets: a=0, man=1, woman and girl share the man's cluster
        // when merged; b follows the 4+3+4+3+4 bytes of the sequence.
        let infos = [info(1, 0), info(2, 1), info(3, 1), info(4, 1), info(5, 19)];
        let positions = [
            position(600, 0, 0),
            position(1000, 0, 0),
            position(1000, 0, 0),
            position(1000, 0, 0),
            position(600, 0, 0),
        ];
        let glyphs = drawn(&infos, &positions, text, &widths, FaceId::Emoji);
        assert_eq!(glyphs.len(), 3, "a, the first emoji, b");
        assert_eq!(glyphs[1].glyph_id, 2);
        assert_eq!(glyphs[1].cell_width, 2);
        assert!((glyphs[1].x_px - 10.0).abs() < f32::EPSILON, "column 1");
        assert_eq!(glyphs[2].glyph_id, 5);
        assert!((glyphs[2].x_px - 30.0).abs() < f32::EPSILON, "column 3");
        // Nothing starts between the emoji and the next cell's column.
        let cell_end = glyphs[1].x_px + 20.0;
        assert!(glyphs[1..2].iter().all(|g| g.x_px < cell_end));
    }

    /// A further colour glyph is not drawn even when its pen position is
    /// inside the span: a colour glyph is fitted to a cell width and cannot
    /// be placed inside a cell.
    #[test]
    fn a_further_colour_glyph_is_dropped_even_when_it_starts_inside_the_cell() {
        let glyphs = drawn(
            &[info(1, 0), info(2, 0)],
            &[position(100, 0, 0), position(100, 0, 0)],
            "\u{1F468}\u{200D}",
            &[2, 0],
            FaceId::Emoji,
        );
        assert_eq!(glyphs.len(), 1);
        assert_eq!(glyphs[0].cell_width, 2);
    }

    /// A ZWJ sequence the font fuses is one glyph and is unchanged.
    #[test]
    fn a_fused_colour_sequence_is_one_glyph_in_its_columns() {
        let glyphs = drawn(
            &[info(7, 0)],
            &[position(1000, 0, 0)],
            "\u{1F468}\u{200D}\u{1F4BB}",
            &[2, 0, 0],
            FaceId::Emoji,
        );
        assert_eq!(glyphs.len(), 1);
        assert_eq!(glyphs[0].cell_width, 2);
        assert!(glyphs[0].x_px.abs() < f32::EPSILON);
    }

    /// A mark whose pen position is inside the cell is drawn with its base:
    /// base advance 12px, mark offset -6px puts it at 6px of a 10px cell.
    #[test]
    fn a_mark_starting_inside_the_cell_is_drawn_with_its_base() {
        let glyphs = drawn(
            &[info(1, 0), info(2, 0)],
            &[position(600, 0, 0), position(0, -300, 200)],
            "e\u{0301}",
            &[1, 0],
            FaceId::PrimaryRegular,
        );
        assert_eq!(glyphs.len(), 2);
        assert!(
            (glyphs[1].x_px - 6.0).abs() < 1e-4,
            "(600 - 300)/1000 em at 20px"
        );
        assert!((glyphs[1].y_offset - 4.0).abs() < 1e-4);
    }

    /// A further glyph whose pen position is at or beyond the cell's right
    /// edge is not drawn: base advance 10px of a 10px cell leaves the next
    /// pen exactly on the edge.
    #[test]
    fn a_further_glyph_starting_at_or_past_the_right_edge_is_dropped() {
        let at_edge = drawn(
            &[info(1, 0), info(2, 0)],
            &[position(500, 0, 0), position(500, 0, 0)],
            "a\u{0301}",
            &[1, 0],
            FaceId::PrimaryRegular,
        );
        assert_eq!(at_edge.len(), 1, "pen 10px is the edge of a 10px cell");
        let past_edge = drawn(
            &[info(1, 0), info(2, 0)],
            &[position(1000, 0, 0), position(500, 0, 0)],
            "a\u{0301}",
            &[1, 0],
            FaceId::PrimaryRegular,
        );
        assert_eq!(past_edge.len(), 1);
        let inside = drawn(
            &[info(1, 0), info(2, 0)],
            &[position(499, 0, 0), position(500, 0, 0)],
            "a\u{0301}",
            &[1, 0],
            FaceId::PrimaryRegular,
        );
        assert_eq!(inside.len(), 2, "pen just inside the edge is drawn");
    }

    /// The span is the cell's columns: a wide cell admits a glyph starting
    /// in its second column.
    #[test]
    fn a_wide_cell_admits_a_further_glyph_in_its_second_column() {
        let glyphs = drawn(
            &[info(1, 0), info(2, 0)],
            &[position(750, 0, 0), position(0, 0, 0)],
            "\u{4E2D}\u{0301}",
            &[2, 0],
            FaceId::PrimaryRegular,
        );
        assert_eq!(glyphs.len(), 2, "pen 15px of a 20px cell");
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
        for (name, cell) in CLUSTER_CELLS.into_iter().chain(std::iter::once(stacked)) {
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
                &chars,
                &[1],
                &one_tag(),
                &table,
                80,
                &mut fm,
                cell_w,
                LigatureShaping::Disabled,
                &[],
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
            ..make_one_cell_run()
        };
        let two_cells = TextRun {
            char_widths: vec![1, 1],
            col_count: 2,
            ..make_one_cell_run()
        };
        let a = cache.shape_run_via_run_cache(&one_cell, &fm, 10.0, LigatureShaping::Disabled);
        let b = cache.shape_run_via_run_cache(&two_cells, &fm, 10.0, LigatureShaping::Disabled);
        assert_eq!(cache.stats().run_misses, 2, "two keys, two shapes");
        assert_eq!(a.glyphs.iter().map(|g| g.cell_width).sum::<usize>(), 1);
        assert_eq!(b.glyphs.iter().map(|g| g.cell_width).sum::<usize>(), 2);
    }
}

/// The paths glyph placement and rebasing take, and the buffers they share:
/// each shortcut must give exactly what the general computation gives.
#[cfg(test)]
mod placement_paths_tests {
    use super::*;
    use freminal_common::config::Config;

    fn test_font_manager() -> FontManager {
        FontManager::new(&Config::default(), 1.0).unwrap()
    }

    /// Every field of two placed glyphs, bit for bit where they are floats.
    fn assert_same_template(actual: &[TemplateGlyph], expected: &[TemplateGlyph], ctx: &str) {
        assert_eq!(actual.len(), expected.len(), "{ctx}: glyph count");
        for (i, (a, e)) in actual.iter().zip(expected).enumerate() {
            let ctx = format!("{ctx}: glyph {i}");
            assert_eq!(a.glyph.glyph_id, e.glyph.glyph_id, "{ctx}: glyph id");
            assert_eq!(
                a.glyph.x_px.to_bits(),
                e.glyph.x_px.to_bits(),
                "{ctx}: x_px"
            );
            assert_eq!(
                a.glyph.y_offset.to_bits(),
                e.glyph.y_offset.to_bits(),
                "{ctx}: y_offset"
            );
            assert_eq!(a.glyph.face_id, e.glyph.face_id, "{ctx}: face");
            assert_eq!(a.glyph.is_color, e.glyph.is_color, "{ctx}: colour");
            assert_eq!(a.glyph.cell_width, e.glyph.cell_width, "{ctx}: cell width");
            assert_eq!(a.glyph.source_char, e.glyph.source_char, "{ctx}: source");
            assert_eq!(
                a.x_offset_em().to_bits(),
                e.x_offset_em().to_bits(),
                "{ctx}: x em"
            );
            assert_eq!(
                a.y_offset_em().to_bits(),
                e.y_offset_em().to_bits(),
                "{ctx}: y em"
            );
            assert_eq!(
                a.confined_to_columns(),
                e.confined_to_columns(),
                "{ctx}: confinement"
            );
        }
    }

    /// A run of `text` in the primary face with one width per code point.
    fn run_of(text: &str, widths: &[usize]) -> TextRun {
        TextRun {
            col_start: 0,
            col_count: widths.iter().sum(),
            face_id: FaceId::PrimaryRegular,
            style: GlyphStyle::from_format(&FontWeight::Normal, FontDecorationFlags::empty()),
            font_weight: FontWeight::Normal,
            font_decorations: FontDecorationFlags::empty(),
            colors: freminal_common::buffer_states::cursor::StateColors::default(),
            url: None,
            text: text.to_string(),
            char_widths: widths.to_vec(),
            blink: BlinkState::None,
        }
    }

    /// One column per code point, two for the wide ones in `wide`.
    fn widths_for(text: &str, wide: &str) -> Vec<usize> {
        text.chars()
            .map(|c| if wide.contains(c) { 2 } else { 1 })
            .collect()
    }

    /// A run placed by the dispatcher, by cell, and (when it applies)
    /// cell-per-code-point.
    type PlacedThreeWays = (
        Vec<TemplateGlyph>,
        Vec<TemplateGlyph>,
        Option<Vec<TemplateGlyph>>,
    );

    /// Shape `run` with the real font and place it three ways: through the
    /// dispatcher, by cell, and (when every cell is one code point) the
    /// single-code-point way. Returns `(dispatched, by_cell, single)`.
    fn placed_three_ways(
        fm: &FontManager,
        run: &TextRun,
        ligatures: LigatureShaping,
    ) -> PlacedThreeWays {
        let output = fm
            .shape_cached(run.face_id, ligatures, &run.text)
            .expect("the primary face shapes");
        let shaped = ShaperOutput {
            infos: output.glyph_infos(),
            positions: output.glyph_positions(),
            units_per_em: run_units_per_em(run, fm),
        };
        let mut scratch = GlyphScratch::default();
        scratch.fill(&run.text, &run.char_widths);
        let dispatched = build_shaped_glyphs(
            &shaped,
            &run.char_widths,
            0,
            run.face_id,
            false,
            1.0,
            &scratch,
        );
        let by_cell = place_glyphs_by_cell(
            &shaped,
            &run.char_widths,
            0,
            run.face_id,
            false,
            1.0,
            &scratch,
        );
        let single = place_single_code_point_cells(
            &shaped,
            &run.char_widths,
            0,
            run.face_id,
            false,
            1.0,
            &scratch,
        );
        (dispatched, by_cell, single)
    }

    /// Lines of one code point per cell: the single-code-point placement
    /// gives exactly the by-cell glyphs, with ligatures on and off, for
    /// narrow, wide and box-drawing cells.
    #[test]
    fn single_code_point_placement_matches_the_general_placement() {
        let fm = test_font_manager();
        let cases = [
            ("plain ASCII", "hello world 0123", ""),
            ("operators", "a -> b == c != d => e <= f :: g // h", ""),
            (
                "box drawing",
                "\u{250C}\u{2500}\u{2500}\u{2510} \u{2502}x\u{2502} \u{2514}\u{2500}\u{2518}",
                "",
            ),
            ("blocks", "\u{2588}\u{2593}\u{2592}\u{2591} ok", ""),
            (
                "wide cells",
                "ab \u{65E5}\u{672C}\u{8A9E} cd",
                "\u{65E5}\u{672C}\u{8A9E}",
            ),
        ];
        let mut saw_box_source = false;
        let mut operator_ids: Vec<Vec<u16>> = Vec::new();
        for (name, text, wide) in cases {
            let widths = widths_for(text, wide);
            for ligatures in [LigatureShaping::Disabled, LigatureShaping::Enabled] {
                let ctx = format!("{name}, {ligatures:?}");
                let run = run_of(text, &widths);
                let (dispatched, by_cell, single) = placed_three_ways(&fm, &run, ligatures);
                let single =
                    single.unwrap_or_else(|| panic!("{ctx}: single-code-point placement declined"));
                assert_same_template(&single, &by_cell, &ctx);
                assert_same_template(&dispatched, &by_cell, &ctx);
                saw_box_source |= single
                    .iter()
                    .any(|g| matches!(g.glyph.source_char, '\u{2500}'..='\u{259F}'));
                if name == "operators" {
                    operator_ids.push(single.iter().map(|g| g.glyph.glyph_id).collect());
                }
            }
        }
        assert!(saw_box_source, "the box-drawing source char must survive");
        // The bundled font forms its ligatures by substituting glyph ids (not
        // by merging glyphs), so the two modes must differ in ids for the
        // ligature mode to have been exercised at all.
        assert_eq!(operator_ids.len(), 2);
        assert_ne!(
            operator_ids[0], operator_ids[1],
            "ligatures changed nothing"
        );
    }

    /// A run holding a cell of several code points goes to the general
    /// placement alone; it and a run of single-code-point cells (both are the
    /// two sides of the dispatch) match their general placement.
    #[test]
    fn a_run_mixing_single_and_multi_code_point_cells_takes_the_general_path() {
        let fm = test_font_manager();
        let text = "ab e\u{0301} \u{65E5}x\u{0308}y";
        let widths = [1, 1, 1, 1, 0, 1, 2, 1, 0, 1];
        assert_eq!(text.chars().count(), widths.len());
        let run = run_of(text, &widths);
        for ligatures in [LigatureShaping::Disabled, LigatureShaping::Enabled] {
            let (dispatched, by_cell, _) = placed_three_ways(&fm, &run, ligatures);
            assert_same_template(&dispatched, &by_cell, "mixed");
            assert!(
                dispatched.iter().any(|g| g.confined_to_columns().is_some())
                    || dispatched.len() < text.chars().count(),
                "a mark cell must be placed as one cell"
            );
        }
    }

    /// A run with a width-0 entry is never placed cell-per-code-point, even
    /// when the shaper gives the mark its own cluster: the mark joins its
    /// base's cell (origin at the base, no columns of its own).
    #[test]
    fn a_run_with_a_zero_width_entry_is_placed_by_cell() {
        let info = |glyph_id: u32, cluster: u32| {
            let mut info = harfrust::GlyphInfo::default();
            info.glyph_id = glyph_id;
            info.cluster = cluster;
            info
        };
        // `e` (byte 0) then U+0301 (byte 1), as two glyphs with their own
        // clusters.
        let infos = [info(10, 0), info(11, 1)];
        let shaped = ShaperOutput {
            infos: &infos,
            positions: &[],
            units_per_em: 1000.0,
        };
        let widths = [1, 0];
        let mut scratch = GlyphScratch::default();
        scratch.fill("e\u{0301}", &widths);
        let dispatched = build_shaped_glyphs(
            &shaped,
            &widths,
            0,
            FaceId::PrimaryRegular,
            false,
            1.0,
            &scratch,
        );
        assert_eq!(dispatched.len(), 2);
        assert!(
            dispatched[1].glyph.x_px.abs() < f32::EPSILON,
            "at the base's origin"
        );
        assert_eq!(dispatched[1].glyph.cell_width, 0, "no columns of its own");
        assert_eq!(dispatched[1].confined_to_columns(), Some(1));
    }

    /// One code point that the shaper turned into two glyphs is not a
    /// single-code-point run: the fast placement declines and the dispatcher
    /// returns the by-cell glyphs (the second glyph shares the first's cell).
    #[test]
    fn a_code_point_split_into_two_glyphs_is_left_to_the_general_placement() {
        let info = |glyph_id: u32, cluster: u32| {
            let mut info = harfrust::GlyphInfo::default();
            info.glyph_id = glyph_id;
            info.cluster = cluster;
            info
        };
        let infos = [info(10, 0), info(11, 0), info(12, 1)];
        let shaped = ShaperOutput {
            infos: &infos,
            positions: &[],
            units_per_em: 1000.0,
        };
        let widths = [1, 1];
        let mut scratch = GlyphScratch::default();
        scratch.fill("ab", &widths);
        assert!(
            place_single_code_point_cells(
                &shaped,
                &widths,
                0,
                FaceId::PrimaryRegular,
                false,
                1.0,
                &scratch
            )
            .is_none()
        );
        let dispatched = build_shaped_glyphs(
            &shaped,
            &widths,
            0,
            FaceId::PrimaryRegular,
            false,
            1.0,
            &scratch,
        );
        let by_cell = place_glyphs_by_cell(
            &shaped,
            &widths,
            0,
            FaceId::PrimaryRegular,
            false,
            1.0,
            &scratch,
        );
        assert_same_template(&dispatched, &by_cell, "split code point");
        assert_eq!(dispatched.len(), 3);
        assert_eq!(
            dispatched[1].glyph.cell_width, 0,
            "the second glyph is a further glyph"
        );
    }

    /// The scratch holds one run's lookups at a time: filling it for a short
    /// run after a long one leaves exactly the short run's, with the capacity
    /// of the long one kept.
    #[test]
    fn the_scratch_is_overwritten_per_run_and_keeps_its_capacity() {
        let mut reused = GlyphScratch::default();
        reused.fill("long run of text \u{65E5}\u{672C} with width", &[1; 31]);
        let grown = reused.byte_to_char.capacity();
        reused.fill("hi", &[1, 1]);

        let mut fresh = GlyphScratch::default();
        fresh.fill("hi", &[1, 1]);
        assert_eq!(reused.byte_to_char, fresh.byte_to_char);
        assert_eq!(reused.cum_cols, fresh.cum_cols);
        assert_eq!(reused.run_chars, fresh.run_chars);
        assert!(reused.byte_to_char.capacity() >= grown, "capacity is kept");
    }

    /// Shaping through a `ShapingCache` (one scratch across runs) gives the
    /// same glyphs as shaping each run with a scratch of its own.
    #[test]
    fn runs_through_one_scratch_match_runs_through_fresh_ones() {
        let fm = test_font_manager();
        let runs = [
            run_of("a -> b == c", &[1; 11]),
            run_of("e\u{0301}x", &[1, 0, 1]),
            run_of("hi", &[1, 1]),
            run_of("\u{250C}\u{2500}\u{2510}", &[1, 1, 1]),
        ];
        let mut shared = GlyphScratch::default();
        for run in &runs {
            let with_shared = shape_run_canonical(run, &fm, LigatureShaping::Enabled, &mut shared);
            let with_fresh = shape_run_canonical(
                run,
                &fm,
                LigatureShaping::Enabled,
                &mut GlyphScratch::default(),
            );
            assert_same_template(&with_shared, &with_fresh, &run.text);
        }
    }

    /// A template glyph is the glyph and one pointer: the offsets and the
    /// confinement of a glyph that shares its cell are behind it, so a glyph
    /// alone in its cell (nearly all of them) does not carry them. Rebasing
    /// reads the whole template on every run-cache hit.
    #[test]
    fn template_glyph_is_the_glyph_plus_one_pointer() {
        assert_eq!(
            core::mem::size_of::<TemplateGlyph>(),
            core::mem::size_of::<ShapedGlyph>() + core::mem::size_of::<usize>(),
            "the glyph and a thin optional pointer"
        );
        assert!(
            core::mem::size_of::<TemplateGlyph>() <= 48,
            "TemplateGlyph is {} bytes",
            core::mem::size_of::<TemplateGlyph>()
        );
        // The empty slot costs nothing, and a glyph alone in its cell has none.
        assert_eq!(
            core::mem::size_of::<Option<Box<CellPlacement>>>(),
            core::mem::size_of::<usize>()
        );
        let alone = TemplateGlyph::placed(
            ShapedGlyph {
                glyph_id: 1,
                x_px: 0.0,
                y_offset: 0.0,
                face_id: FaceId::PrimaryRegular,
                is_color: false,
                cell_width: 1,
                source_char: 'a',
            },
            0.0,
            0.0,
            None,
        );
        assert!(
            alone.placement.is_none(),
            "all-default placement is not stored"
        );
    }

    // -- rebasing --

    /// The reference rebase: the filtered-iterator form the vector-sized one
    /// replaced.
    fn rebase_with_filter(
        template: &[TemplateGlyph],
        col_start: usize,
        cell_width: f32,
        pixels_per_em: f32,
    ) -> Vec<ShapedGlyph> {
        let col_start_f: f32 = col_start.approx_as::<f32>().unwrap_or(0.0);
        template
            .iter()
            .filter(|g| {
                g.confined_to_columns().is_none_or(|columns| {
                    let span_px = columns.approx_as::<f32>().unwrap_or(0.0) * cell_width;
                    g.x_offset_em() * pixels_per_em < span_px
                })
            })
            .map(|g| ShapedGlyph {
                x_px: g
                    .x_offset_em()
                    .mul_add(pixels_per_em, (g.glyph.x_px + col_start_f) * cell_width),
                y_offset: g.y_offset_em() * pixels_per_em,
                ..g.glyph.clone()
            })
            .collect()
    }

    fn template_glyph(x_px: f32, x_em: f32, y_em: f32, confined: Option<usize>) -> TemplateGlyph {
        TemplateGlyph::placed(
            ShapedGlyph {
                glyph_id: 5,
                x_px,
                y_offset: 0.0,
                face_id: FaceId::PrimaryRegular,
                is_color: false,
                cell_width: usize::from(confined.is_none()),
                source_char: '\0',
            },
            x_em,
            y_em,
            confined,
        )
    }

    /// Skipping the fused multiply-add for a zero offset gives the same
    /// float bits as doing it, for every grid position and font size tried;
    /// a nonzero offset still takes it.
    #[test]
    fn rebased_x_skips_the_fused_multiply_add_only_when_the_offset_is_zero() {
        let ppems = [1.0_f32, 8.0, 13.0, 16.5, 20.0, 31.25, 96.0, 1000.5];
        let widths = [0.5_f32, 1.0, 7.0, 8.4, 9.0, 10.0, 12.375, 33.0];
        let cols = [0.0_f32, 1.0, 2.0, 7.0, 40.0, 79.0, 199.0];
        let xs = [0.0_f32, 1.0, 2.0, 3.0, 17.0, 120.0];
        for ppem in ppems {
            for cell_width in widths {
                for col_start in cols {
                    for x_px in xs {
                        for zero in [0.0_f32, -0.0] {
                            let g = template_glyph(x_px, zero, 0.0, None);
                            let on_grid = (x_px + col_start) * cell_width;
                            assert_eq!(
                                rebased_x(&g, col_start, cell_width, ppem).to_bits(),
                                zero.mul_add(ppem, on_grid).to_bits(),
                                "zero offset {zero:?}, ppem {ppem}, width {cell_width}, col {col_start}, x {x_px}"
                            );
                        }
                        let g = template_glyph(x_px, 0.125, 0.0, Some(2));
                        let on_grid = (x_px + col_start) * cell_width;
                        assert_eq!(
                            rebased_x(&g, col_start, cell_width, ppem).to_bits(),
                            0.125_f32.mul_add(ppem, on_grid).to_bits(),
                            "nonzero offset keeps the fused result"
                        );
                    }
                }
            }
        }
    }

    /// The vector-sized rebase gives exactly the glyphs the filtered form
    /// gave, for a template with kept and dropped confined glyphs and
    /// offsets of both kinds.
    #[test]
    fn rebase_matches_the_filtered_form() {
        let template = vec![
            template_glyph(0.0, 0.0, 0.0, None),
            template_glyph(0.0, 0.2, 0.1, Some(1)),
            template_glyph(0.0, 1.4, 0.0, Some(1)),
            template_glyph(1.0, 0.0, 0.0, None),
            template_glyph(1.0, f32::NAN, 0.0, Some(2)),
            template_glyph(2.0, 0.0, 0.3, Some(2)),
        ];
        let mut run = run_of("abcdef", &[1; 6]);
        run.col_start = 7;
        for (cell_width, ppem) in [(10.0_f32, 20.0_f32), (8.4, 16.0), (1.0, 1.0)] {
            let actual = build_shaped_run_from_template(&run, &template, cell_width, ppem).glyphs;
            let expected = rebase_with_filter(&template, 7, cell_width, ppem);
            assert_eq!(actual.len(), expected.len(), "kept glyph count");
            for (a, e) in actual.iter().zip(&expected) {
                assert_eq!(a.glyph_id, e.glyph_id);
                assert_eq!(a.x_px.to_bits(), e.x_px.to_bits());
                assert_eq!(a.y_offset.to_bits(), e.y_offset.to_bits());
                assert_eq!(a.cell_width, e.cell_width);
            }
        }
    }

    /// Rebasing a template with nothing dropped builds its vector at exactly
    /// the template's length: no growth by reallocation on the way.
    #[test]
    fn rebase_sizes_its_vector_for_the_whole_template() {
        let template: Vec<TemplateGlyph> = (0..9_u8)
            .map(|i| template_glyph(f32::from(i), 0.0, 0.0, None))
            .collect();
        let run = run_of("abcdefghi", &[1; 9]);
        let glyphs = build_shaped_run_from_template(&run, &template, 10.0, 20.0).glyphs;
        assert_eq!(glyphs.len(), 9);
        assert_eq!(glyphs.capacity(), 9, "sized once, for the whole template");
    }
}
