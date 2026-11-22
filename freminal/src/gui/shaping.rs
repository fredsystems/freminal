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
    /// The UTF-8 text content of this run, concatenated.
    pub text: String,
    /// Per-character column widths (1 for normal, 2 for wide, 0 for continuation).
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
    /// X position of this glyph in pixels, snapped to the cell grid.
    pub x_px: f32,
    /// Y offset in pixels (usually 0 for horizontal text).
    pub y_offset: f32,
    /// The `FaceId` for rasterisation.
    pub face_id: FaceId,
    /// Whether this is a color glyph (emoji).
    pub is_color: bool,
    /// Column width of the character (1 or 2).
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
}

/// Content-addressed key for [`RunCache`].
///
/// Equality is structural over all four fields — deliberately not a
/// hash-only lookup, so a hash collision can never be mistaken for a real
/// match. `text` is owned because a `TextRun`'s text does not outlive the
/// `shape_visible` call that built it, while cache entries must survive
/// across calls.
///
/// `char_widths` is part of the key, not just `text`: [`TextRun::text`] is
/// built from `tchar_to_char`, which takes only the *first* Unicode scalar
/// of a `TChar::Utf8` grapheme cluster (see that function's doc). Two
/// distinct grapheme clusters that happen to share a first scalar — e.g. a
/// base character combined with different combining marks, or a base
/// character alone versus the same base character plus a variation
/// selector — can therefore produce byte-identical `text` while
/// the stored cell widths differ between the two
/// clusters. Without `char_widths` in the key, the second run's cache
/// lookup would hit the first run's entry and reuse its `cell_width`s,
/// corrupting the second run's cell-grid layout (glyphs would occupy the
/// wrong number of columns) even though nothing about the actual shaping
/// call was wrong.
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
/// `Arc<[ShapedGlyph]>`, not `Vec<ShapedGlyph>`: a cache hit (current or
/// promoted-from-previous) then costs one refcount bump, never a deep clone
/// of the glyph vector. Only a genuine miss builds the `Vec` (once, in
/// [`shape_run_canonical`]) and converts it into the `Arc` that gets stored.
type GlyphTemplate = Arc<[ShapedGlyph]>;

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
            let glyphs = shape_run_canonical(run, font_manager, ligatures);
            let template: GlyphTemplate = Arc::from(glyphs);
            self.run_cache.current.insert(key, Arc::clone(&template));
            template
        };

        build_shaped_run_from_template(run, &template, cell_width)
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

    // Resolve first character.
    let first_char = tchar_to_char(&line_chars[0], clusters);
    let first_tag = tag_at_position(tags, global_offset);
    let first_style = GlyphStyle::from_format(&first_tag.font_weight, first_tag.font_decorations);
    let (first_face, _) = font_manager.resolve_glyph(first_char, first_style);
    let first_width = span_at(0);

    let mut current_tag = first_tag;
    let mut current_face = first_face;
    let mut current_style = first_style;

    // Start first run.
    push_char_to_run(&mut run_text, first_char);
    run_char_widths.push(first_width);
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

        push_char_to_run(&mut run_text, ch);
        run_char_widths.push(width);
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

/// Convert a `TChar` to a `char` for shaping.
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

/// Push a char onto the run text buffer.
#[inline]
fn push_char_to_run(text: &mut String, ch: char) {
    text.push(ch);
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
    let template = shape_run_canonical(run, font_manager, ligatures);
    build_shaped_run_from_template(run, &template, cell_width)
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
) -> Vec<ShapedGlyph> {
    let is_emoji_face = run.face_id == FaceId::Emoji;

    // Try to shape via the cached shaper data + ShapePlan.
    // `shape_cached` builds the buffer and guesses its segment properties
    // (script, direction) itself before looking up or building the matching
    // cached `ShapePlan`.
    font_manager
        .shape_cached(run.face_id, ligatures, &run.text)
        .map_or_else(
            || {
                // No face available — produce tofu (glyph_id=0) per character.
                build_tofu_glyphs(&run.char_widths, 0, run.face_id, 1.0)
            },
            |output| {
                let infos = output.glyph_infos();

                // Map shaped glyphs back to canonical column offsets.
                build_shaped_glyphs(
                    infos,
                    &run.text,
                    &run.char_widths,
                    0,
                    run.face_id,
                    is_emoji_face,
                    1.0,
                )
            },
        )
}

/// Rebase a canonical [`GlyphTemplate`] (`col_start = 0`, pixel
/// `cell_width = 1.0`) onto `run`'s real column position and pixel cell
/// width, and attach `run`'s current metadata (style, colors, URL, blink,
/// `col_start`).
///
/// The metadata always comes from `run` — the caller — never from whatever
/// run originally produced the template. That is what makes a run-cache hit
/// safe: `RunCacheKey` covers only `(face_id, ligatures, text, char_widths)`,
/// so a hit can legitimately reuse glyph *shapes* from a differently-styled
/// or differently-positioned prior run, but must never leak that prior run's
/// style/color/URL/blink/position.
fn build_shaped_run_from_template(
    run: &TextRun,
    template: &[ShapedGlyph],
    cell_width: f32,
) -> ShapedRun {
    let col_start_f: f32 = run.col_start.approx_as::<f32>().unwrap_or(0.0);
    let glyphs = template
        .iter()
        .map(|g| ShapedGlyph {
            x_px: (g.x_px + col_start_f) * cell_width,
            ..g.clone()
        })
        .collect();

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

/// Build `ShapedGlyph`s from `harfrust` output, snapping to the cell grid.
///
/// The cell grid is authoritative: glyph positions are snapped to column
/// boundaries.  When ligatures are active, a single glyph may cover multiple
/// input characters.  Its `cell_width` is the sum of those characters'
/// individual widths so it spans the correct number of terminal cells.
fn build_shaped_glyphs(
    infos: &[harfrust::GlyphInfo],
    run_text: &str,
    char_widths: &[usize],
    col_start: usize,
    face_id: FaceId,
    is_color: bool,
    cell_width: f32,
) -> Vec<ShapedGlyph> {
    let mut glyphs = Vec::with_capacity(infos.len());

    // Build a byte-offset → char-index lookup table.  `harfrust` cluster
    // values are byte offsets into the UTF-8 input string.  We need char
    // indices to index into `char_widths`.
    let byte_to_char: Vec<(usize, usize)> = run_text
        .char_indices()
        .enumerate()
        .map(|(ci, (bi, _))| (bi, ci))
        .collect();
    let num_chars = char_widths.len();

    // Char-index → source char, for routing box-drawing codepoints to the
    // procedural renderer.
    let run_chars: Vec<char> = run_text.chars().collect();

    // Pre-compute cumulative column offsets so we can look up the column of
    // any char index in O(1).  `cum_cols[i]` is the sum of `char_widths[0..i]`.
    let mut cum_cols: Vec<usize> = Vec::with_capacity(num_chars + 1);
    cum_cols.push(0);
    for &w in char_widths {
        cum_cols.push(cum_cols.last().copied().unwrap_or(0) + w);
    }

    // Helper: resolve a byte offset to a char index via the lookup table.
    let resolve_cluster = |cluster_byte: usize, fallback: usize| -> usize {
        byte_to_char
            .binary_search_by_key(&cluster_byte, |&(b, _)| b)
            .map_or_else(|_| fallback, |pos| byte_to_char[pos].1)
    };

    for (glyph_idx, info) in infos.iter().enumerate() {
        // `u32 -> usize` for byte-offset indexing; lossless on all 64-bit
        // targets. On hypothetical 32-bit hosts, falls back to 0, which is a
        // safe sentinel that the `resolve_cluster` binary-search handles.
        let cluster_byte = usize::value_from(info.cluster).unwrap_or(0);

        // Map byte offset → char index.  Fallback: glyph index clamped to
        // range (should only trigger on malformed shaper output).
        let char_idx = resolve_cluster(cluster_byte, glyph_idx.min(num_chars.saturating_sub(1)));

        // Determine how many input characters this glyph covers.
        // For LTR text, each glyph "owns" characters from `char_idx` up to
        // (but not including) the char index of the next glyph.  The last
        // glyph owns through the end of the run.
        let next_char_idx = if glyph_idx + 1 < infos.len() {
            let next_cluster_byte = usize::value_from(infos[glyph_idx + 1].cluster).unwrap_or(0);
            resolve_cluster(next_cluster_byte, (glyph_idx + 1).min(num_chars))
        } else {
            num_chars
        };

        // Total cell width = sum of char_widths for all characters in the cluster.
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

        // Cell-grid x position from the cumulative column offset.
        let col_for_glyph = col_start + cum_cols.get(char_idx).copied().unwrap_or(0);

        let x_px = col_for_glyph.approx_as::<f32>().unwrap_or(0.0) * cell_width;

        let gid = u16::value_from(info.glyph_id).unwrap_or(0);

        // Source char, but only for single-char clusters — a ligature spanning
        // multiple chars has no single source char and must not be treated as
        // procedural.
        let source_char = if next_char_idx == char_idx + 1 {
            run_chars.get(char_idx).copied().unwrap_or('\0')
        } else {
            '\0'
        };

        glyphs.push(ShapedGlyph {
            glyph_id: gid,
            x_px,
            y_offset: 0.0, // Horizontal text: y offset is rarely nonzero.
            face_id,
            is_color,
            cell_width: cw,
            source_char,
        });
    }

    glyphs
}

/// Produce tofu (glyph 0) glyphs when no face is available.
fn build_tofu_glyphs(
    char_widths: &[usize],
    col_start: usize,
    face_id: FaceId,
    cell_width: f32,
) -> Vec<ShapedGlyph> {
    let mut glyphs = Vec::with_capacity(char_widths.len());
    let mut col = col_start;

    for &cw in char_widths {
        let x_px = col.approx_as::<f32>().unwrap_or(0.0) * cell_width;

        glyphs.push(ShapedGlyph {
            glyph_id: 0,
            x_px,
            y_offset: 0.0,
            face_id,
            is_color: false,
            cell_width: cw,
            source_char: '\0',
        });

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

        // U+4E2D (中) is a wide CJK character, display_width = 2.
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

        // U+4E2D (中): a single wide CJK character, display_width = 2. The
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

        let glyphs = build_shaped_glyphs(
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

        let glyphs = build_shaped_glyphs(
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

        let glyphs = build_shaped_glyphs(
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

        let glyphs = build_shaped_glyphs(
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

        let glyphs = build_shaped_glyphs(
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

        let glyphs = build_shaped_glyphs(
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
        // This is NOT a ligature; the single char just has display_width=2.
        let infos = [make_glyph_info(500, 0)];
        let text = "中"; // U+4E2D, 3 bytes in UTF-8
        let char_widths = [2]; // wide char
        let cell_width = 10.0;

        let glyphs = build_shaped_glyphs(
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
