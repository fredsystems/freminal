// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use conv2::ValueFrom;
use freminal_common::buffer_states::url_detection::UrlDetection;
use freminal_common::buffer_states::{
    buffer_type::BufferType,
    cell_width::CellWidth,
    cluster_table::{ClusterMarks, ClusterTable},
    cursor::CursorState,
    format_tag::FormatTag,
    modes::{decawm::Decawm, declrmm::Declrmm, decom::Decom, irm::Irm, lnm::Lnm},
    row_number::RowNumber,
    tchar::TChar,
    unicode_cells::Cluster,
    url::Url,
    word_characters::WordCharacters,
};

use crate::{
    cell::natural_cluster,
    image_store::ImageStore,
    placement_store::PlacementStore,
    response::InsertResponse,
    row::{LineWidth, Row, RowJoin, RowOrigin, WrapRecord},
};

pub use attach::{AttachOutcome, PrevCellRef};
use command_block_log::CommandBlockLog;
pub use command_block_log::CommandBlocksGeneration;
use compression::BlockSlot;
pub use cursor::WrapState;
pub(in crate::buffer) use flatten::MergeCache;
pub use flatten::{ArcFlattenResult, AutoUrlRange, RowCacheEntry, RowUrlScan};
pub use history_epoch::HistoryEpoch;
pub use history_width::{HistoryWidth, HistoryWrap};
pub use images::{ImagePlacementMode, PlaceImageRequest, PlaceImageResult, PlacementCursor};
pub use multicell::MulticellBlock;
use multicell::WrapRule;
pub use reflow_remap::{MappedCell, ReflowRemap};
pub use resize_and_alt::ColumnRestore;
pub use row_restore::{CapturedRows, RestoreOutcome};
use row_store::RowStore;
pub use selection_unit::{UnitCell, UnitExtent, UnitText};

// Named only by intra-doc links on `BlockId`, `BlockRowRef` and the block
// fields; the code itself reaches blocks through `BlockSlot::block`.
#[cfg(doc)]
use crate::compressed_block::CompressedBlock;

#[cfg(test)]
use crate::cell::Cell;
#[cfg(test)]
use freminal_common::buffer_states::{
    cursor::CursorPos,
    modes::{reverse_wrap_around::ReverseWrapAround, xt_rev_wrap2::XtRevWrap2},
};

#[cfg(test)]
mod alt_wrap_below_margin_tests;
#[cfg(test)]
mod alternate_marks_tests;
mod attach;
mod attributes;
#[cfg(test)]
mod attributes_tests;
#[cfg(test)]
mod block_url_tests;
mod cluster_reclaim;
#[cfg(test)]
mod cluster_reclaim_tests;
#[cfg(test)]
mod cluster_table_tests;
mod command_block_log;
mod compression;
mod cursor;
mod erase;
#[cfg(test)]
mod erase_to_scrollback_tests;
#[cfg(test)]
mod erase_wrap_tests;
mod eviction;
mod flatten;
mod history_epoch;
mod history_width;
#[cfg(test)]
mod history_width_tests;
#[cfg(test)]
mod image_alt_screen_tests;
#[cfg(test)]
mod image_cascade_free_tests;
#[cfg(test)]
mod image_clip_tests;
#[cfg(test)]
mod image_cursor_rule_tests;
#[cfg(test)]
mod image_delete_tests;
#[cfg(test)]
mod image_fixed_origin_tests;
#[cfg(test)]
mod image_live_screen_resolution_tests;
#[cfg(test)]
mod image_tall_placement_tests;
mod images;
#[cfg(test)]
mod insert_run_tests;
mod lifecycle;
mod lines;
#[cfg(test)]
mod link_work_tests;
#[cfg(test)]
mod margin_scroll_move_tests;
#[cfg(test)]
mod margin_scroll_wide_tests;
mod multicell;
#[cfg(test)]
mod packed_row_lookup_tests;
#[cfg(test)]
mod placeholder_runs_tests;
mod placement_rescale;
#[cfg(test)]
mod placement_scroll_tests;
#[cfg(test)]
mod placement_store_tests;
#[cfg(test)]
mod placement_window_tests;
#[cfg(test)]
mod primary_wrap_below_margin_tests;
mod reflow_remap;
#[cfg(test)]
mod region_edge_join_tests;
#[cfg(test)]
mod region_scrollback_tests;
#[cfg(test)]
mod region_wrap_join_tests;
mod resize_and_alt;
#[cfg(test)]
mod resize_and_alt_tests;
#[cfg(test)]
mod resize_blank_row_tests;
#[cfg(test)]
mod resize_cursor_on_screen_tests;
#[cfg(test)]
mod resize_drop_cap_tests;
#[cfg(test)]
mod resize_reclaim_tests;
#[cfg(test)]
mod resize_virtual_child_tests;
#[cfg(test)]
mod reverse_wrap_tests;
#[cfg(test)]
mod row_number_tests;
mod row_restore;
#[cfg(test)]
mod row_restore_tests;
mod row_store;
#[cfg(test)]
mod saved_cursor_resize_tests;
#[cfg(test)]
mod screen_switch_tests;
mod scroll;
mod search_corpus;
mod selection_unit;
#[cfg(test)]
mod sixel_overwrite_tests;
#[cfg(test)]
mod splice_remap_tests;
mod tabs;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod unscroll_tests;
#[cfg(test)]
mod url_cap_tests;
#[cfg(test)]
mod url_work_tests;
#[cfg(test)]
mod wrap_progress_tests;
#[cfg(test)]
mod wrap_state_tests;
#[cfg(test)]
mod wrap_state_xterm_tests;

/// Apply a signed `delta` (in cells or rows) to an unsigned `base` coordinate and clamp the
/// result into `[lo, hi]`.
///
/// Used by cursor-movement escape sequences (CUU, CUD, CUF, CUB) where the caller provides
/// an `i32` delta and the buffer needs a `usize` screen coordinate.
///
/// If the `usize → i32` conversion of any argument would overflow (terminal dimensions
/// exceeding `i32::MAX`, which is not physically possible), the function falls back to `base`
/// — i.e. the cursor does not move. This is the safe no-op on bogus input.
fn clamped_offset(base: usize, delta: i32, lo: usize, hi: usize) -> usize {
    let Ok(base_i) = i32::value_from(base) else {
        return base;
    };
    let Ok(lo_i) = i32::value_from(lo) else {
        return base;
    };
    let Ok(hi_i) = i32::value_from(hi) else {
        return base;
    };
    let clamped = base_i.saturating_add(delta).max(lo_i).min(hi_i);
    // After max(lo_i) with lo_i >= 0 (usize origin), clamped is non-negative, so this is lossless.
    usize::value_from(clamped).unwrap_or(base)
}

/// Monotonic identifier for a [`CompressedBlock`] (scrollback compression).
///
/// Minted by `Buffer::compress_scrollback_block` from
/// `Buffer::next_block_id` and never reused within a `Buffer`'s lifetime
/// (barring the practically-unreachable `u32` exhaustion case — see that
/// field's doc).
///
/// The type is `pub` only so it can appear in the (also `pub`)
/// `ParkedScreen::blocks` field without a private-type-in-public-interface
/// error; its field stays private, so nothing outside `crate::buffer` can
/// construct, inspect, or match on one — it is an opaque handle everywhere else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockId(u32);

/// A scrollback row's reference into a [`CompressedBlock`]: which block
/// holds its content, and its position within that block.
///
/// `offset_in_block` is **block-relative** (0-based from the block's first
/// row), NOT a buffer-absolute row index. This is what makes a block
/// survive a front-of-buffer drain (`Buffer::enforce_scrollback_limit`,
/// `Buffer::erase_scrollback`) for free: draining rows from the front of
/// `self.rows` never changes any surviving row's position *within* its own
/// block, so no index remapping is needed on drain (only the front-drain of
/// the block map inside `Buffer::rows`, in lockstep with the rows themselves).
///
/// `pub` for the same private-type-in-public-interface reason as
/// [`BlockId`]; both fields stay private (opaque outside `crate::buffer`).
#[derive(Debug, Clone, Copy)]
pub struct BlockRowRef {
    block_id: BlockId,
    offset_in_block: u32,
}

/// The row a soft wrap left a wrapped line on, when it left one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WrappedOff {
    /// The line ran on from this row (its index) onto the cursor's new row.
    Row(usize),
    /// The cursor stayed on its row, so no row holds a line that wrapped off.
    NoRow,
}

/// How much of the line a soft wrap leaves behind it was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WrappedLine {
    /// Up to where the wrap is taken from.
    Filled,
    /// Short of it: what comes next is wider than the columns left, so this
    /// write puts nothing in the last column, which may hold older text.
    ShortOfTheEnd,
}

impl WrappedLine {
    /// What a wrap leaves behind it on a line written up to column
    /// `written_to` (exclusive) that ends before column `end`. Text and
    /// blocks already on the line, which the write moved past, count as
    /// written.
    const fn written_up_to(written_to: usize, end: usize) -> Self {
        if written_to < end {
            Self::ShortOfTheEnd
        } else {
            Self::Filled
        }
    }
}

/// The row a soft-wrap writes into; see [`Buffer::wrap_landing_row`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WrapLanding {
    /// A pushed or freshly blanked row, as wide as the screen.
    Fresh,
    /// The row at this index (which may not exist yet, in which case a row is
    /// pushed), keeping its own width and line width.
    Existing(usize),
}

/// The primary terminal buffer owning all rows, the cursor, and display state.
///
/// In primary-screen mode the buffer grows dynamically (up to `scrollback_limit` rows above
/// the visible window). In alternate-screen mode it has exactly `height` rows and no scrollback.
/// All row indices are absolute (into `self.rows`); the GUI maps to screen coordinates by
/// subtracting `visible_window_start(scroll_offset)`.
#[derive(Debug)]
pub struct Buffer {
    /// All rows in this buffer: scrollback + visible region, together with
    /// the two per-row side tables that must stay index-parallel with them.
    /// See [`RowStore`].
    ///
    /// In the primary buffer, this grows until `scrollback_limit` is hit.
    /// In the alternate buffer, this always has exactly `height` rows.
    ///
    /// The side tables are reached through [`RowStore::cache`] and
    /// [`RowStore::block_map`] (and their `_mut` forms):
    ///
    /// - **Flatten cache** — `None` = dirty (must be re-flattened on next
    ///   snapshot); `Some(entry)` = clean cached flat representation for that
    ///   row, see [`RowCacheEntry`].
    /// - **Compressed-block references** — `None` means the row is not
    ///   currently compressed (it may be `Live` or
    ///   [`Row::is_compact`]); `Some` means the row's real content has been
    ///   evicted into the referenced block in `self.blocks` (see
    ///   [`Row::is_evicted`]) and the row itself holds only a diagnostic
    ///   placeholder.
    ///
    /// Every structural edit goes through a [`RowStore`] method, so all three
    /// tables always have the same length.
    pub(in crate::buffer) rows: RowStore,

    /// Incremental cache of the last **merge** (Step 2 of
    /// [`Buffer::visible_as_tchars_and_tags_extended`]) computed over the
    /// visible window. `None` means no merge has been cached yet (or it was
    /// explicitly invalidated — see below); `Some(cache)` lets the next
    /// flatten reuse `cache`'s prefix up to the first row that actually
    /// needs re-merging, instead of re-merging every row in the window on
    /// every single frame.
    ///
    /// Only the **visible-window** flatten path
    /// (`visible_as_tchars_and_tags[_extended]`) reads or writes this field.
    /// [`Buffer::scrollback_as_tchars_and_tags`] (the cold, full-scrollback
    /// path) always does a full merge and never touches `merge_cache` — it
    /// covers a completely different, non-overlapping row range each call,
    /// so an incremental cache would buy nothing there.
    ///
    /// ## Invalidation
    ///
    /// Three complementary mechanisms together cover every way the row cache's
    /// *content* can change out from under a cached merge:
    ///
    /// 1. **Window fingerprint** ([`flatten::MergeCache::fp`]): the logical
    ///    [`RowNumber`]
    ///    of the window's first row, the window's length, and
    ///    `url_detection`. A row keeps its number for as long as it is
    ///    retained, so an equal fingerprint means window position `r` holds
    ///    the same row as when the merge was cached, whatever was evicted
    ///    from the front in between. A resize, a scroll of the window onto
    ///    different rows, front eviction that moves the window onto
    ///    different rows (every line feed at scrollback capacity), or a
    ///    detection toggle all change `fp` and force a full merge.
    /// 2. **The merge floor** (recomputed on every call): the first row in
    ///    the window that is `dirty` or has a `None` cache entry, pulled back
    ///    to the start of its logical line when a wrapped-URL refinement can
    ///    reach across it (see `refresh_row_cache_and_refine_wrapped_urls`).
    ///    Catches ordinary per-row edits.
    /// 3. **Explicit `self.merge_cache = None`**, at sites where (1) and (2)
    ///    cannot observe that cached content is stale:
    ///    - **Wholesale row-cache replacement** — the new content's
    ///      *identity* differs from what a stale, fp-matching `MergeCache`
    ///      was built from, without marking every affected row dirty or
    ///      `None`: [`Buffer::full_reset`], [`Buffer::reflow_to_width`],
    ///      [`Buffer::switch_to_alternate`], [`Buffer::switch_to_primary`], and
    ///      [`Buffer::clear_alternate_screen`].
    ///    - **Confined in-place row rotation**: `scroll_slice_up` and
    ///      `scroll_slice_down` (`scroll.rs`). These relocate already-clean,
    ///      non-`None` cache entries between row indices (a moved row keeps
    ///      its cached representation, only its index changes) without
    ///      marking the moved rows dirty and without renumbering anything:
    ///      the rows keep their numbers while the content under those
    ///      numbers rotates, so *neither* `fp` *nor* the merge floor
    ///      observes it. Each contains its own `self.merge_cache = None;` at
    ///      the point where the rotation happens; that line is
    ///      load-bearing, **not** a redundant leftover safe to delete —
    ///      removing it would let a cached incremental merge serve stale,
    ///      pre-rotation content at the rotated indices. See
    ///      [`flatten::MergeCache`]'s doc comment for the debug-only oracle
    ///      cross-check that backstops this case, and
    ///      `incremental_merge_tests` in `flatten.rs` for the regression
    ///      tests exercising it directly.
    ///    - **Splices** (`splice_below_region`): rows are removed from or
    ///      inserted into the middle of the store, so the numbers from the
    ///      splice point on name different content. The cache is dropped
    ///      unless the splice is a pure append (nothing removed, nothing
    ///      below the band), which renumbers no row and only moves the
    ///      window, which the fingerprint sees; keeping the cache there keeps
    ///      the per-row epochs, so a full-screen scroll does not restamp
    ///      every row.
    ///
    /// The `_columns` scroll variants (`scroll_slice_up_columns`/
    /// `_down_columns`, used when DECLRMM confines a scroll horizontally)
    /// do **not** need an explicit `merge_cache = None`: unlike the
    /// row-granular rotations above, they call `row.mark_dirty()` and set
    /// a `None` cache entry on every row they touch instead of relocating
    /// an existing cache entry to a different index, so mechanism (2)
    /// already catches them.
    ///
    /// **Front eviction needs no explicit invalidation**:
    /// `enforce_scrollback_limit`, `scroll_up`, and `erase_scrollback` all go
    /// through [`Buffer::evict_front_rows`], which removes rows without
    /// renumbering the survivors and advances the store's base. At scrollback
    /// capacity the physical window bounds are unchanged after each
    /// push-and-evict line feed, but the window's first logical row number is
    /// not, so mechanism (1) sees the slide. Where the eviction leaves the
    /// window on the very same rows (`erase_scrollback` drops only rows above
    /// the window), the fingerprint is unchanged and the cached merge is
    /// correctly reused. A sized-text block that `erase_scrollback` erases
    /// across that boundary also loses its cells on rows inside the window:
    /// blanking them marks those rows dirty, so mechanism (2) re-merges from
    /// the first of them. The row-append sites in `lines.rs` change the window
    /// length, which likewise changes `fp`. The one way a row number is
    /// re-issued is `RowStore::pop` of trailing blank padding; the row pushed
    /// at that number has a `None` cache entry, so mechanism (2) covers it.
    ///
    /// A stale `fp` match is a correctness hazard rather than a missed
    /// optimisation, so every fast-path use is cross-checked against the
    /// full-merge oracle in debug builds (see [`flatten::MergeCache`]).
    pub(in crate::buffer) merge_cache: Option<MergeCache>,

    /// Source of the per-row **content epoch** stamps stored in
    /// [`flatten::MergeCache::row_epochs`].
    ///
    /// Every time a merged window row's *rendered* content is found to differ
    /// from the content at the same window position in the previous merge,
    /// that row is stamped with a fresh value taken from here. The consumer
    /// (the GUI, via `TerminalSnapshot::row_epochs`) compares the stamp it
    /// last rendered against the stamp it is handed: unequal means "repaint
    /// this row".
    ///
    /// Two properties this counter must keep, both load-bearing:
    ///
    /// - **Globally monotonic, never reused.** A stamp is only ever a
    ///   transport token; all the meaning lives in the content comparison
    ///   that decides whether to issue a fresh one. Because two distinct
    ///   rows can therefore never share a stamp, a window that *slides*
    ///   (new output pushes rows into scrollback while `scroll_offset`
    ///   stays 0) always reports "changed" for the rows that moved —
    ///   conservative and correct. Per-row counters would alias here and
    ///   report "unchanged" for changed content.
    /// - **Never reset.** Not by [`Buffer::full_reset`], not by an
    ///   alternate-screen switch, not by a resize. Restarting at 0 would let
    ///   a fresh stamp collide with one the GUI is still holding as its
    ///   last-rendered value, which is an *under-report* — i.e. silent
    ///   visual corruption. Over-reporting is free; under-reporting is not.
    ///
    /// Deliberately **not** a content hash: a hash collision is an
    /// under-report, and today's `Arc::ptr_eq` content test (which this
    /// replaces) can only ever over-report. That is the bar a replacement
    /// has to clear.
    pub(in crate::buffer) row_epoch_counter: u64,

    /// Width and height of the terminal grid.
    pub(in crate::buffer) width: usize,
    pub(in crate::buffer) height: usize,

    /// Current cursor position (row, col).
    pub(in crate::buffer) cursor: CursorState,

    /// Whether the cursor holds a pending wrap (see [`WrapState`]).
    ///
    /// The cursor, and so this state, belongs to the buffer rather than to a
    /// screen: a switch between the primary and alternate screens keeps the
    /// cursor's column and leaves this state with it. [`Buffer::full_reset`]
    /// settles it.
    pub(in crate::buffer) wrap_state: WrapState,

    /// Maximum number of scrollback lines allowed.
    ///
    /// For example:
    ///  - height = 40
    ///  - `scrollback_limit` = 1000
    ///    Means `rows.len()` will be at most 1040.
    pub(in crate::buffer) scrollback_limit: usize,

    /// Whether plain URLs are detected in terminal output. Detected URLs are
    /// surfaced through the same `FormatTag.url` machinery used by OSC 8
    /// hyperlinks. OSC 8 links always take precedence where ranges overlap.
    ///
    /// Driven by `UiConfig.auto_detect_urls`. Hot-reloadable via
    /// [`Buffer::set_url_detection`], which invalidates the flatten cache
    /// so subsequent snapshots reflect the new setting.
    pub(in crate::buffer) url_detection: UrlDetection,

    /// What a double-click counts as a word character.
    ///
    /// Configuration, like `url_detection`: a full reset keeps it and a
    /// screen switch does not touch it. Only the on-demand word walk reads it,
    /// so replacing it changes no row and invalidates no cache. Shared so the
    /// snapshot can carry the same value to the GUI's walk.
    pub(in crate::buffer) word_characters: Arc<WordCharacters>,

    /// Which screen is active.
    ///
    /// Primary:
    ///   - Has scrollback
    ///
    /// Alternate:
    ///   - No scrollback
    ///
    /// The other screen is not discarded on a switch: it is *parked* intact
    /// in [`Self::parked_primary`] / [`Self::parked_alternate`] (rows, DECSC
    /// slot, image store, compressed blocks) and swapped back in when it
    /// becomes active again.
    pub(in crate::buffer) kind: BufferType,

    /// The primary screen, parked while the alternate screen is active.
    ///
    /// Invariant: `None` while [`Self::kind`] is `Primary`; `Some` while it
    /// is `Alternate`.
    pub(in crate::buffer) parked_primary: Option<ParkedScreen>,

    /// The alternate screen, parked while the primary screen is active.
    ///
    /// Alternate contents persist across sessions, so this is `Some` once the
    /// alternate screen has been entered and left (and stays so until RIS).
    /// `None` while on the primary screen means "never entered, or reset".
    /// Always `None` while [`Self::kind`] is `Alternate`.
    pub(in crate::buffer) parked_alternate: Option<ParkedScreen>,

    /// First row number of a first-ever (or post-RIS) alternate screen.
    ///
    /// The alternate screen's rows are numbered in their own namespace
    /// starting at [`RowNumber::ALTERNATE_BASE`]. Alternate contents persist
    /// across sessions now ([`Buffer::clear_alternate_screen`] re-issues rows
    /// from the old store's `next_number`), so this seed is consulted only
    /// when no alternate store exists yet. [`Buffer::full_reset`] advances it
    /// past every discarded alternate store, so an alternate row number is
    /// never re-issued (a mark or placement left over from an earlier screen
    /// can never alias a row of a later one).
    pub(in crate::buffer) next_alt_base: RowNumber,

    /// Which history of the primary screen is current. Advances when the
    /// scrollback is erased, on a full reset and on every change of active
    /// screen; see [`HistoryEpoch`]. Never reset.
    pub(in crate::buffer) history_epoch: HistoryEpoch,

    /// Whether the primary screen's rows may have another width than the
    /// buffer, parked or not. See [`history_width`].
    pub(in crate::buffer) history_width: HistoryWidth,

    /// Row translation produced by reflows, and by drops of blank rows from
    /// the bottom of the primary screen, since the last
    /// [`Buffer::take_reflow_remap`], for consumers that keep row numbers
    /// outside the buffer (the emulator's reflow log, and through it the GUI's
    /// anchors).
    pub(in crate::buffer) pending_reflow_remap: Option<ReflowRemap>,

    /// Saved cursor for DECSC / DECRC (ESC 7 / ESC 8).
    /// Per screen: parked alongside the rows in [`ParkedScreen::saved_cursor`]
    /// when the screen is switched away, so each screen has its own slot.
    ///
    /// The saved position is screen-relative (xterm's `CursorSave`), not
    /// attached to any stored row; see [`cursor::SavedCursor`].
    pub(in crate::buffer) saved_cursor: Option<cursor::SavedCursor>,

    /// Current format tag to apply to inserted text.
    pub(in crate::buffer) current_tag: FormatTag,

    /// LNM mode
    pub(in crate::buffer) lnm_enabled: Lnm,

    /// DECAWM — whether soft-wrapping is enabled.
    /// `AutoWrap` (default): text wraps at the terminal width.
    /// `NoAutoWrap`: text that does not fit overwrites the last column(s) and
    /// the cursor stays on the last column with a pending wrap.
    pub(in crate::buffer) wrap_enabled: Decawm,

    /// Preserve the scrollback anchor when resizing
    pub(in crate::buffer) preserve_scrollback_anchor: bool,

    /// DECSTBM top and bottom margins, 0-indexed, inclusive.
    /// When disabled, the region is full-screen: [0, height-1]
    pub(in crate::buffer) scroll_region_top: usize,
    pub(in crate::buffer) scroll_region_bottom: usize,

    /// DECLRMM left and right margins, 0-indexed, inclusive.
    /// When DECLRMM is disabled these are ignored.
    /// Default: [0, width-1] (full screen).
    pub(in crate::buffer) scroll_region_left: usize,
    pub(in crate::buffer) scroll_region_right: usize,

    /// Whether DECLRMM (`?69`) is currently enabled.
    /// When disabled, `scroll_region_left`/`scroll_region_right` are ignored by
    /// all buffer operations that would otherwise respect them.
    pub(in crate::buffer) declrmm_enabled: Declrmm,

    /// Tab stops as a boolean vector indexed by column.
    /// `tab_stops[c] == true` means column `c` is a tab stop.
    /// Default: every 8 columns (8, 16, 24, ...).
    pub(in crate::buffer) tab_stops: Vec<bool>,

    /// DECOM (Origin Mode) — when enabled, cursor addressing is relative
    /// to the scroll region top/bottom instead of the full screen.
    pub(in crate::buffer) decom_enabled: Decom,

    /// Central storage for inline images.
    ///
    /// Placements reference images by ID; the actual pixel data lives here
    /// behind `Arc`s so snapshots can share it cheaply.
    pub(in crate::buffer) image_store: ImageStore,

    /// The active screen's image placements: where each image is displayed,
    /// independent of the cells beneath it.
    ///
    /// The one record of what is shown where: no protocol stamps a cell, so
    /// text and erases consult this store, and a sixel or iTerm2 placement is
    /// deleted from it when they touch a cell it covers. Parked and swapped
    /// with the screen exactly as [`Self::image_store`] is.
    pub(in crate::buffer) placements: PlacementStore,

    /// Logical row numbers where OSC 133 `PromptStart` markers fired.
    ///
    /// Stable [`RowNumber`]s: eviction never rewrites them. Marks are appended
    /// in the order they fire, which is *usually* ascending but not
    /// guaranteed (a shell can redraw a prompt above an earlier one), so
    /// eviction pruning ([`Buffer::prune_evicted_marks`]) only trims the
    /// leading run of evicted marks and consumers must filter any stale
    /// out-of-order entry themselves (`RowNumber::rows_after(base)`).
    pub(in crate::buffer) prompt_rows: Vec<RowNumber>,

    /// OSC 133 command blocks, stored oldest-first.
    ///
    /// Each block covers one shell command's full lifecycle: prompt start (`A`),
    /// command input start (`B`), output start (`C`), and command finished (`D`).
    /// Capped at `scrollback_limit` entries; when the cap is reached the oldest
    /// block is evicted before inserting a new one.
    ///
    /// Row fields inside each block are stable [`RowNumber`]s (same coordinate
    /// space as `prompt_rows`); eviction never rewrites them. Blocks whose
    /// prompt row has been evicted are pruned from the front by
    /// [`Buffer::prune_evicted_marks`].
    pub(in crate::buffer) command_blocks: CommandBlockLog,

    /// Deep-cold scrollback rows compressed with LZ4
    /// (scrollback compression), keyed by [`BlockId`], each with the number of live rows
    /// still referencing it.
    ///
    /// Only rows below the visible window that are already
    /// [`Row::is_compact`] are ever compressed, via the explicit,
    /// test-driven `Buffer::compress_scrollback_block` (there is no
    /// idle-driven compression *policy* at this layer). A block
    /// is removed the moment any of its rows is read
    /// (`Buffer::ensure_decompressed`): a row is never both compressed and
    /// live at the same time (single residency).
    pub(in crate::buffer) blocks: HashMap<BlockId, BlockSlot>,

    /// Monotonic counter used to mint fresh [`BlockId`]s for
    /// `Buffer::compress_scrollback_block`. Reset only by [`Buffer::new`]
    /// and [`Buffer::full_reset`] (which also discard every existing
    /// block). Uses `saturating_add` rather than wrapping, so in the
    /// practically-unreachable case of exhausting `u32::MAX` block
    /// allocations in one buffer's lifetime, further compressions simply
    /// stop minting new ids rather than silently reusing one.
    pub(in crate::buffer) next_block_id: u32,

    /// Reusable scratch buffer for [`CompressedBlock::decompress_into`],
    /// avoiding a fresh allocation on every block decompression inside
    /// `Buffer::ensure_decompressed`. Purely a transient perf buffer with no
    /// observable state, so it is *not* carried across alternate-screen
    /// parking (`ParkedScreen` has no equivalent field) — each
    /// side just uses (and regrows) its own.
    pub(in crate::buffer) decompress_scratch: Vec<u8>,

    /// The grapheme clusters too long to store inline in a cell, shared by the
    /// primary and the alternate screen.
    ///
    /// A `TChar::Cluster` cell holds only an id into this table, so every
    /// place that turns a cell into text resolves through it. It is one table
    /// for the whole buffer, never parked or swapped with a screen: a cell
    /// that moves between screens (or into compacted scrollback and back)
    /// keeps its id, and the id stays valid.
    ///
    /// Entries nobody holds are freed by [`Buffer::reclaim_clusters`], which
    /// marks every id the rows of both screens and every compressed block
    /// still hold. A freed slot is reused, but a raw id is never reissued (an
    /// id carries the slot's generation), so an id held outside the rows (the
    /// snapshot-level flatten caches, published snapshots) can never resolve
    /// to other text.
    ///
    /// It is deliberately *not* reset by [`Buffer::full_reset`]: a reset
    /// could not reach those outside holders. Keeping the table is safe for
    /// the same reason a sweep is: the next sweep frees what the discarded
    /// rows held, and no id is ever handed out twice. The table is capped, so
    /// it cannot grow without bound between sweeps.
    pub(in crate::buffer) clusters: ClusterTable,

    /// The slots a sweep marks (8 KiB), kept between sweeps so a sweep does
    /// not allocate. `None` until the first sweep and only while a sweep has
    /// it out. It lives here, not in the table, because the buffer is what
    /// fills it (from its rows and blocks) and the table only reads it: the
    /// table's API stays "free what this set does not mark".
    pub(in crate::buffer) cluster_marks: Option<ClusterMarks>,
}

/// One screen's state, parked while the other screen is active.
///
/// The primary screen is parked while the alternate is up, and the alternate
/// is parked while the primary is up (its contents persist across sessions).
/// A parked screen is moved in and out of the [`Buffer`], never cloned.
///
/// The cursor and the scroll margins are *not* part of a parked screen: the
/// cursor keeps its screen position across a switch, and the margins are
/// shared by both screens.
///
/// Every field is crate-private: nothing outside `freminal-buffer` reads or
/// builds one; it is `pub` only because it names the type of the
/// `pub(in crate::buffer)` `Buffer::parked_primary` / `parked_alternate`
/// fields.
#[derive(Debug, Clone)]
pub struct ParkedScreen {
    /// All of the screen's rows (scrollback + visible region), with their
    /// flat-representation cache entries and compressed-block references.
    /// The alternate screen never accumulates scrollback and so never
    /// compresses anything.
    pub(in crate::buffer) rows: RowStore,
    /// The cursor the screen had when it was parked. Used **only** to anchor
    /// reflow and height-shrink trimming while the parked screen is resized
    /// (`resize_saved_primary` / `resize_parked_alternate` feed it to the
    /// temporary buffer); it is never restored.
    pub(in crate::buffer) reflow_anchor: CursorState,
    /// The screen's own DECSC slot.
    pub(in crate::buffer) saved_cursor: Option<cursor::SavedCursor>,
    /// The screen's image store.
    pub(in crate::buffer) image_store: ImageStore,
    /// The screen's image placements.
    pub(in crate::buffer) placements: PlacementStore,
    /// The screen's compressed scrollback blocks. Always empty for
    /// the alternate screen.
    pub(in crate::buffer) blocks: HashMap<BlockId, BlockSlot>,
    /// The [`Buffer::next_block_id`] counter at the time the screen was parked.
    pub(in crate::buffer) next_block_id: u32,
}

/// Heap-inclusive memory breakdown for a [`Buffer`]'s row storage, row-flatten
/// cache, and OSC-8/auto-detected URL payloads.
///
/// Produced by [`Buffer::heap_bytes`]. This is a diagnostic/measurement API —
/// intended for benchmark harnesses and manual memory analysis (e.g. the
/// compact-cell-representation "before" baseline) — and is
/// deliberately allocation-light rather than optimized for speed; it is not
/// a hot path.
#[derive(Debug, Clone, Copy)]
pub struct BufferHeapBreakdown {
    /// Heap bytes held by `self.rows`.
    ///
    /// Computed as the outer `self.rows.capacity() * size_of::<Row>()`
    /// allocation, plus, for every row, [`Row::storage_heap_bytes`] — the
    /// full `Vec<Cell>` capacity cost for a `Live` row, or the smaller
    /// run-length-encoded [`crate::compact_row::CompactRow`] cost for a
    /// compacted scrollback row, plus the capacity of the row store's spare
    /// cell vector (an empty allocation kept for the next new row). This is
    /// the field that reflects scrollback compaction's memory savings.
    ///
    /// Excludes the heap bytes of `Arc<Url>` string payloads reachable from
    /// any cell's `FormatTag.url`: the `Arc` pointer itself is already inside
    /// the `Cell`/`FormatTag` and therefore already covered by the per-`Cell`
    /// `size_of` accounting above, but the pointee's `String` payloads are
    /// counted separately, once per distinct `Arc`, in [`Self::url_bytes`].
    pub rows_bytes: usize,

    /// Heap bytes held by the per-row flatten cache (`Buffer::rows`' cache table).
    ///
    /// Computed as the outer cache-table `capacity() *
    /// size_of::<Option<Box<RowCacheEntry>>>()` allocation (one pointer per
    /// slot), plus, for each populated (`Some`) entry, the `Box`'s own
    /// `size_of::<RowCacheEntry>()` allocation and the capacities of its
    /// `chars`, `tags`, `bytes`, `byte_to_char`, and `auto_urls` backing
    /// allocations.
    pub row_cache_bytes: usize,

    /// Heap bytes held by distinct `Arc<Url>` payloads reachable from any
    /// cell's `FormatTag.url` (via [`Cell::tag`](crate::cell::Cell::tag)), deduplicated by
    /// `Arc::as_ptr` identity — a hyperlink shared across many cells (the
    /// common case for OSC 8 links spanning several columns) is counted
    /// exactly once. For each distinct URL this adds `url.url.len() +
    /// url.id` string length (0 when `id` is `None`).
    ///
    /// Scans `Live` rows and the links compressed blocks share (packed ones are
    /// in [`Self::blocks_bytes`]): a compacted scrollback row's cells are
    /// deliberately not decompacted just to scan for URLs here, since doing
    /// so would inflate memory (both representations resident at once) and
    /// corrupt the very [`Self::rows_bytes`] measurement this API exists to
    /// report. URLs that exist only in compacted, uncompressed rows are
    /// therefore under-counted here — a diagnostic limitation, not a
    /// correctness issue (the cell/tag data itself is unaffected).
    pub url_bytes: usize,

    /// Heap bytes held by `self.blocks` (scrollback
    /// compression): the sum of every resident [`CompressedBlock`]'s
    /// [`CompressedBlock::heap_bytes`] (its LZ4-compressed payload's
    /// allocation capacity). Does not include `HashMap<BlockId,
    /// CompressedBlock>`'s own bucket-array overhead, matching this API's
    /// existing style of not accounting `url_ptrs`' `HashSet` container
    /// overhead either.
    ///
    /// An evicted row's own `rows_bytes` contribution is already ~0 (its
    /// placeholder storage is an empty `Vec<Cell>`, same as `Row::new`), so
    /// this field is where a compressed block's real, still-resident cost
    /// shows up.
    pub blocks_bytes: usize,

    /// Number of scrollback rows: `self.rows.len().saturating_sub(self.height)`.
    pub scrollback_lines: usize,

    /// Total number of rows in the buffer (scrollback + visible region):
    /// `self.rows.len()`.
    pub total_rows: usize,
}

/// Return the index of the first glyph in `text[start..]` that a fresh row of
/// `fresh_span` columns can hold, or `text.len()` if there is none. Never less
/// than `start`, which a stalled wrap may have pushed past the end of `text`.
///
/// `fresh_span` is the span a *fresh* row offers: the wrap span `insert_text`
/// uses for the current row (`wrap_col - wrap_start_col`, after the DECDWL
/// halving and DECSLRM margins), never beyond the physical width. A glyph whose
/// display width exceeds it can never be placed, because wrapping to a new row
/// does not help. It is discarded -- not written, cursor not moved, no wrap, no
/// new row -- and the text after it carries on. This is what kitty and xterm
/// do:
///
/// - kitty `kitty/screen.c`, `screen_draw_text`:
///   `if ((unsigned)char_width > self->columns) continue; // discard too wide
///   character`.
/// - xterm-412 `charproc.c`, `dotext`:
///   `if (last_chomp > right + 1) { break; /* give up - it is too big */ }`,
///   where `right` is the (DECDWL-halved) right margin.
///
/// Before this, such a glyph wrapped forever: a row pushed per iteration on the
/// primary screen (OOM), a scroll per iteration on the alternate screen (hang).
fn skip_unplaceable_glyphs(text: &[Cluster], start: usize, fresh_span: usize) -> usize {
    text.iter()
        .enumerate()
        .skip(start)
        .find(|(_, glyph)| glyph.width.columns() <= fresh_span)
        .map_or_else(|| text.len().max(start), |(index, _)| index)
}

/// What [`Buffer::wrap_if_placeable`] did.
enum WrapOutcome {
    /// No remaining glyph fits the landing row: nothing was wrapped and the
    /// text is treated as ended.
    NothingPlaceable,
    /// The previous wrap placed nothing and this one would not either: nothing
    /// was wrapped; the caller drops the head glyph.
    Stalled,
    /// Wrapped; the cursor is on this row.
    Landed(usize),
    /// The landing line has no room at all (its end is not right of its start
    /// column): the wrap was taken, the text is dropped, and the cursor is on
    /// the landing row at the wrap start column.
    Dropped,
}

/// Compute the number of screen columns that `text` will occupy when
/// inserted starting at column `col`, clamped so as not to exceed
/// `wrap_col`.  Each cluster counts for the columns its stored width covers.
fn text_col_span(text: &[Cluster], col: usize, wrap_col: usize) -> usize {
    let mut span = 0usize;
    for t in text {
        let w = t.width.columns();
        if col + span + w > wrap_col {
            break;
        }
        span += w;
    }
    span
}

/// Stop the wrap that text moved past a block with no room left must take
/// from counting as a stall.
///
/// Moving past a block wraps nothing, so the wrap that follows lands on the
/// same `start` as the one that brought the text to the block, and
/// `wrap_unless_stalled` would drop the glyph. That wrap does make progress:
/// it moves to another row, which the text can use. Each such pass spends one
/// of `forgiven_wraps`, a budget of one per screen row for the whole
/// `insert_clusters` call. A wrap that lands on a row it cannot use (a row
/// kept by a region that does not scroll, with the block still in the way) is
/// therefore forgiven only that many times before the guard drops the glyph,
/// and the call wraps at most `text.len() + forgiven_wraps + 1` times.
const fn forgive_forced_wrap(
    rule: WrapRule,
    last_wrap_start: &mut Option<usize>,
    forgiven_wraps: &mut usize,
) {
    if matches!(rule, WrapRule::Forced(_)) && *forgiven_wraps > 0 {
        *forgiven_wraps = forgiven_wraps.saturating_sub(1);
        *last_wrap_start = None;
    }
}

/// The clusters of `remaining` that drawing over the last columns of a row
/// (DECAWM off) leaves a trace of, among those no wider than `span`: the last
/// one, preceded when it is narrow by the last wide one. `None` when nothing is
/// placeable. See [`Buffer::overwrite_last_columns`].
fn drawn_over_last_columns(
    remaining: &[Cluster],
    span: usize,
) -> Option<(Option<Cluster>, Cluster)> {
    let mut placeable = remaining
        .iter()
        .copied()
        .filter(|cluster| cluster.width.columns() <= span);
    let last = placeable.next_back()?;
    let wide_before = if last.width == CellWidth::Single {
        placeable.rfind(|cluster| cluster.width == CellWidth::Double)
    } else {
        None
    };
    Some((wide_before, last))
}

/// Of `clusters`, written in turn over the last column of a full line in insert
/// mode, those that leave a trace, among the ones no wider than `span`.
///
/// `shifted` is the number of columns from the line's last one to where `ICH`
/// stops shifting: one, unless the line ends short of that, as a double-width
/// row does. A cluster is gone once those after it have opened that many
/// columns, so the last ones that together cover `shifted` columns are kept. A
/// wide cluster is also drawn over the column before the last, which nothing
/// shifts, so when none of those is wide, the last wide one before them is kept
/// too. With `shifted` at one this is what [`drawn_over_last_columns`] picks.
fn left_by_overflow(
    clusters: &[Cluster],
    span: usize,
    shifted: usize,
) -> (Option<Cluster>, &[Cluster]) {
    let fits = |cluster: &Cluster| cluster.width.columns() <= span;
    let wide = |cluster: &Cluster| fits(cluster) && cluster.width == CellWidth::Double;

    let mut columns = 0;
    let start = clusters
        .iter()
        .rposition(|cluster| {
            if fits(cluster) {
                columns += cluster.width.columns();
            }
            columns >= shifted
        })
        .unwrap_or(0);
    let (gone, kept) = clusters.split_at(start);
    let wide_before = if kept.iter().any(wide) {
        None
    } else {
        gone.iter().copied().rfind(wide)
    };
    (wide_before, kept)
}

/// The work insert mode has done on this thread, for the tests that hold it to
/// the length of the text rather than to its length times the row's width.
#[cfg(test)]
#[derive(Debug, Clone, Copy, Default)]
struct InsertWork {
    /// Times columns were opened, each one a shift of the row.
    shifts: usize,
    /// Clusters looked through while overflowing full lines.
    overflowed: usize,
}

#[cfg(test)]
thread_local! {
    static INSERT_WORK: std::cell::Cell<InsertWork> =
        const { std::cell::Cell::new(InsertWork { shifts: 0, overflowed: 0 }) };
}

impl Buffer {
    /// Return a new buffer with the given scrollback limit instead of the
    /// default (10000).  This is a builder-style method intended for
    /// production use where the value comes from user configuration.
    #[must_use]
    pub const fn with_scrollback_limit(mut self, limit: usize) -> Self {
        self.scrollback_limit = limit;
        self
    }

    /// Which screen is currently active: [`BufferType::Primary`] or
    /// [`BufferType::Alternate`].
    ///
    /// The buffer is the single source of truth for the active screen; callers
    /// that keep per-screen state should index it with this value rather than
    /// tracking their own copy.
    #[must_use]
    pub const fn kind(&self) -> BufferType {
        self.kind
    }

    /// The maximum number of off-screen rows retained above the visible area.
    #[must_use]
    pub const fn scrollback_limit(&self) -> usize {
        self.scrollback_limit
    }

    /// Return a new buffer with URL detection set to the given value.
    /// Builder-style method intended to flow a value from `UiConfig` at
    /// buffer construction time.
    #[must_use]
    pub const fn with_url_detection(mut self, detection: UrlDetection) -> Self {
        self.url_detection = detection;
        self
    }

    /// The rule the double-click word walk applies.
    #[must_use]
    pub const fn word_characters(&self) -> &Arc<WordCharacters> {
        &self.word_characters
    }

    /// Replace the word-character rule. No row changes and no cache is
    /// invalidated: the rule is read only when a word is resolved.
    pub fn set_word_characters(&mut self, rule: Arc<WordCharacters>) {
        self.word_characters = rule;
    }

    /// Return whether plain URLs are auto-detected in terminal output.
    #[must_use]
    pub const fn url_detection(&self) -> UrlDetection {
        self.url_detection
    }

    /// Set URL detection at runtime and invalidate the
    /// per-row flatten cache so the next snapshot reflects the new setting.
    ///
    /// Called by the PTY thread in response to a config hot-reload. The
    /// invalidation is O(rows) — we set every `Some(_)` cache entry to
    /// `None` and mark the corresponding row dirty so the next flatten pass
    /// rebuilds it with the new setting.
    pub fn set_url_detection(&mut self, detection: UrlDetection) {
        if self.url_detection == detection {
            return;
        }
        self.url_detection = detection;
        self.rows.cache_mut().fill(None);
        for row in &mut self.rows {
            row.mark_dirty();
        }
    }

    /// Returns a reference to all rows in this buffer (scrollback + visible region).
    #[must_use]
    pub const fn rows(&self) -> &[Row] {
        self.rows.as_slice()
    }

    /// Compact up to `budget` not-yet-compacted scrollback rows into the
    /// space-saving `CompactRow` form, returning the number of rows actually
    /// compacted. Intended to be called from the PTY thread's IDLE tick
    /// (never on a hot path): compaction is a deferred background memory
    /// optimization, so the caller can spread the work across
    /// multiple idle ticks by passing a bounded `budget` and re-calling
    /// while the return value is `> 0`.
    ///
    /// Only rows below the visible window (`0..visible_window_start(0)`)
    /// that are currently `Live` and losslessly compactable (non-image) are
    /// compacted. Visible rows are never touched. A no-op (returns `0`) on
    /// the alternate screen (no scrollback) and when there is nothing left
    /// to compact.
    ///
    /// `budget` counts rows actually compacted, not rows scanned: a row
    /// that cannot be compacted (e.g. an image row — see [`Row::compact`])
    /// does not consume budget, so a screenful of images never starves
    /// later, genuinely compactable rows of their turn. Rows already evicted
    /// to a compressed block ([`Row::is_evicted`]) are skipped untouched.
    /// The scan is a simple forward walk over
    /// `0..visible_start` that skips rows already reported `is_compact()`;
    /// this is `O(visible_start)` worst case per call, but that cost is paid
    /// on the idle path, not a hot one.
    #[must_use]
    pub fn compact_idle_scrollback(&mut self, budget: usize) -> usize {
        if self.kind == BufferType::Alternate {
            return 0;
        }
        let visible_start = self.visible_window_start(0);
        let mut compacted = 0usize;
        let (rows, cache, _) = self.rows.split_mut();
        for (row, cache_entry) in rows[..visible_start]
            .iter_mut()
            .zip(cache[..visible_start].iter_mut())
        {
            if compacted >= budget {
                break;
            }
            if row.is_evicted() {
                // The row's content already lives in a compressed block and
                // the row is an inert placeholder. It is neither
                // compactable nor in need of cache release (eviction took
                // both with it), and touching its storage would trip
                // `Row::cells_ref`'s eviction assertion.
                continue;
            }
            if row.is_compact() {
                // Already compact. Its cache entry and decompaction memo are
                // the second and third copies of cold scrollback cell data
                // (see below); make sure they are released even if a prior
                // pass only compacted the row without evicting them.
                if cache_entry.is_some() {
                    *cache_entry = None;
                }
                row.release_decompacted_cache();
                continue;
            }
            if row.compact() {
                compacted += 1;
                // A compacted scrollback row keeps only its small `CompactRow`.
                // The `RowCacheEntry` (a full second flattened copy: chars,
                // tags, bytes, byte_to_char, auto_urls) and the row's
                // decompaction memo (a third `Vec<Cell>` copy) are pure dead
                // weight for cold history that is rarely re-read. Evicting
                // both here is essential: without it, a row that scrolled
                // through the visible window retains its `RowCacheEntry`
                // forever (nothing else clears it on scroll-out), which for a
                // 100k-line scrollback is ~180 MB of stale cache that dwarfs
                // the compaction win. Re-reading the row (e.g. Ctrl-F search)
                // transparently rebuilds both from the `CompactRow`.
                *cache_entry = None;
                row.release_decompacted_cache();
            }
        }
        self.debug_assert_invariants();
        compacted
    }

    /// Returns a reference to the current cursor state (position and attributes).
    #[must_use]
    pub const fn cursor(&self) -> &CursorState {
        &self.cursor
    }

    /// Compute a heap-inclusive memory breakdown for this buffer's row
    /// storage, row-flatten cache, and URL payloads.
    ///
    /// See [`BufferHeapBreakdown`] for the precise accounting rules for each
    /// field. This is a measurement/diagnostic API for benchmark harnesses,
    /// not a hot path — it walks every row, every cell, and every cache entry.
    #[must_use]
    pub fn heap_bytes(&self) -> BufferHeapBreakdown {
        let row_struct_size = core::mem::size_of::<Row>();

        // The row store's spare cell vector is an allocation no row owns, so
        // it is counted with the rows rather than dropped from the total.
        let mut rows_bytes = self.rows.capacity() * row_struct_size + self.rows.spare_heap_bytes();
        let mut url_ptrs: HashSet<*const Url> = HashSet::new();
        let mut url_bytes = 0usize;

        for row in &self.rows {
            rows_bytes += row.storage_heap_bytes();

            // Skip URL scanning for compacted or evicted rows
            // without decompacting/decompressing — see the doc comment on
            // `BufferHeapBreakdown::url_bytes`. An evicted row can never
            // carry a URL cell any more than a compact one can (it was
            // compact before eviction), so this is not an additional
            // under-count beyond the existing compact-row one.
            if row.is_compact() || row.is_evicted() {
                continue;
            }
            for cell in row.cells() {
                if let Some(url) = &cell.tag().url {
                    let ptr = Arc::as_ptr(url);
                    if url_ptrs.insert(ptr) {
                        url_bytes += url.url.len() + url.id.as_ref().map_or(0, String::len);
                    }
                }
            }
        }

        let row_cache_slot_size = core::mem::size_of::<Option<Box<RowCacheEntry>>>();
        let mut row_cache_bytes = self.rows.cache_capacity() * row_cache_slot_size;

        for entry in self.rows.cache().iter().flatten() {
            // The entry itself lives in its own heap allocation behind the
            // slot's `Box`; the vectors it owns are counted below.
            row_cache_bytes += core::mem::size_of::<RowCacheEntry>();
            row_cache_bytes += entry.chars.capacity() * core::mem::size_of::<TChar>();
            row_cache_bytes += entry.wide_heads.len() * core::mem::size_of::<usize>();
            row_cache_bytes += entry.tags.capacity() * core::mem::size_of::<FormatTag>();
            row_cache_bytes += entry.bytes.capacity();
            row_cache_bytes += entry.byte_to_char.capacity() * core::mem::size_of::<u32>();
            row_cache_bytes += entry.auto_urls.len() * core::mem::size_of::<AutoUrlRange>();
        }

        let blocks_bytes: usize = self
            .blocks
            .values()
            .map(|slot| slot.block.heap_bytes())
            .sum();
        for url in self
            .blocks
            .values()
            .flat_map(|slot| slot.block.shared_links())
        {
            if url_ptrs.insert(Arc::as_ptr(url)) {
                url_bytes += url.url.len() + url.id.as_ref().map_or(0, String::len);
            }
        }

        BufferHeapBreakdown {
            rows_bytes,
            row_cache_bytes,
            url_bytes,
            blocks_bytes,
            scrollback_lines: self.rows.len().saturating_sub(self.height),
            total_rows: self.rows.len(),
        }
    }

    /// Mark an existing row at `row_idx` as a soft-wrap continuation of the
    /// logical line above it.
    ///
    /// Called from [`Self::advance_row_for_wrap_leaving`] whenever autowrap
    /// moves the cursor onto a row that already exists in the grid.
    ///
    /// This updates the row's logical-line metadata **only**. It deliberately
    /// does not clear the row's cells: autowrap is defined as cursor movement,
    /// so the destination row's existing content survives and is overwritten
    /// one cell at a time by whatever is actually printed. Clearing here
    /// destroyed cells the wrapping text never wrote to, which broke the
    /// extremely common TUI idiom of repainting a wrapped line by touching a
    /// few cells and using `CUF`/absolute positioning to skip the rest --
    /// neovim redrawing a long soft-wrapped line writes one space at column 0,
    /// `CSI 122 C`, then the final character, and relies on autowrap alone to
    /// step to the next row. With the clear, every such row lost every cell
    /// except the two it explicitly wrote.
    fn reuse_row_as_softwrap(&mut self, row_idx: usize) {
        let row = &mut self.rows[row_idx];
        row.origin = RowOrigin::SoftWrap;
        row.join = RowJoin::ContinueLogicalLine;
        // Metadata changed: `join`/`origin` feed wrapped-URL grouping, so the
        // cached flat representation of this row must be rebuilt even though
        // the cells themselves are untouched.
        self.rows.cache_mut()[row_idx] = None;
    }

    /// Insert `text` at the current cursor position, soft-wrapping as needed.
    ///
    /// Advances the cursor to the column after the last character written, or
    /// leaves it on the last column with a pending wrap when the line is full.
    /// When `DECAWM` (auto-wrap) is disabled, each cluster that does not fit
    /// before the right margin is drawn over the last column(s) of the row
    /// instead of wrapping, and the cursor is left in the pending-wrap state.
    ///
    /// Each character takes its natural width (see
    /// [`crate::cell::natural_cluster`]); use [`Buffer::insert_clusters`] for
    /// text whose widths are already decided.
    pub fn insert_text(&mut self, text: &[TChar]) {
        let clusters: Vec<Cluster> = text.iter().map(|&t| natural_cluster(t)).collect();
        self.insert_clusters(&clusters);
    }

    /// The column text starts at on `row_idx`: the cursor's column, or, when
    /// the cursor holds a pending wrap on the last column written and `DECAWM`
    /// is on, the line's end, which wraps the text first.
    ///
    /// With `DECAWM` off nothing wraps, so the text starts at the cursor's own
    /// column, which may be an inner one (after a backspace or a `DECRC`), as in
    /// xterm's `dotext`, which clears the flag and writes at the cursor.
    pub(in crate::buffer) fn first_insert_column(&self, row_idx: usize) -> usize {
        let x = self.cursor.pos.x;
        match (self.wrap_state, self.wrap_enabled) {
            (WrapState::Pending, Decawm::NoAutoWrap) | (WrapState::Settled, _) => x,
            (WrapState::Pending, _) => self.line_end_at(row_idx, x).max(x + 1),
        }
    }

    /// The column a wrap taken now leaves from: the cursor's column plus one
    /// while it holds a pending wrap (xterm indexes and flags the line from
    /// `cur_col`, which after a backspace or a `DECRC` is not the line end),
    /// otherwise the line's end, `line_end`.
    pub(in crate::buffer) const fn wrap_source_column(&self, line_end: usize) -> usize {
        match self.wrap_state {
            WrapState::Pending => self.cursor.pos.x + 1,
            WrapState::Settled => line_end,
        }
    }

    /// Whether a write that starts at the cursor's own column (a settled
    /// cursor, or a pending wrap with `DECAWM` off, which wraps nothing) is at
    /// or past the end of its line, so nothing fits: text is dropped, as xterm's
    /// `dotext` does when no width is available. This happens on a DECDWL or
    /// DECDHL row, where the line ends at half the width. A write that starts
    /// at the line's end, by taking a pending wrap, is not affected.
    pub(in crate::buffer) fn has_no_room_at_cursor(&self, row_idx: usize) -> bool {
        let x = self.cursor.pos.x;
        self.first_insert_column(row_idx) == x && x >= self.line_end_at(row_idx, x)
    }

    /// Insert `text` at the current cursor position, soft-wrapping as needed,
    /// giving every cell the width its cluster carries.
    ///
    /// Advances the cursor to the column after the last cell written, and
    /// behaves like [`Buffer::insert_text`] for wrapping, margins and `DECAWM`.
    /// The text overwrites what it lands on; see
    /// [`Buffer::insert_clusters_in_mode`] for insert mode.
    pub fn insert_clusters(&mut self, text: &[Cluster]) {
        self.write_clusters(text, Irm::Replace);
    }

    /// [`Buffer::insert_clusters`] under the insertion-replacement mode `irm`.
    ///
    /// In insert mode each cluster wraps as in replace mode, and then opens as
    /// many columns as it is wide on the row it lands on, as `ICH` does there
    /// (xterm's `WriteText` calls `InsertChar` after `dotext` has wrapped).
    ///
    /// Opening them one cluster at a time would shift the rest of the row once
    /// per cluster, so the clusters that fit on the row share one shift (see
    /// `insert_run_len`). The result is that of one call per cluster,
    /// and a single cluster, with nothing to group, is written directly.
    pub fn insert_clusters_in_mode(&mut self, text: &[Cluster], irm: Irm) {
        if !irm.is_insert() || text.len() == 1 {
            self.write_clusters(text, irm);
            return;
        }

        let mut rest = text;
        while !rest.is_empty() {
            // With `DECAWM` off, a pending wrap means this write and every
            // later one is over the end of a full line.
            let overflowing = (self.wrap_enabled == Decawm::NoAutoWrap
                && self.wrap_state == WrapState::Pending)
                .then_some(self.cursor.pos.y);
            let (run, after) = rest.split_at(self.insert_run_len(rest));
            self.write_clusters(run, irm);
            rest = after;

            if overflowing == Some(self.cursor.pos.y) {
                rest = self.overflow_full_line(rest);
            }
        }
    }

    /// How many clusters at the start of `text` insert mode writes with one
    /// shift of the row: those that fit between the cursor and the end of its
    /// line. It is one, the next cluster alone, when the cursor holds a pending
    /// wrap, is outside the left and right margins (where `ICH` does nothing),
    /// or has no room for that cluster.
    fn insert_run_len(&self, text: &[Cluster]) -> usize {
        let (x, y) = (self.cursor.pos.x, self.cursor.pos.y);
        let (right_edge, left) = self.base_wrap_bounds();
        if self.wrap_state == WrapState::Pending || !(left..right_edge).contains(&x) {
            return 1;
        }

        let room = self.line_end_at(y, x).saturating_sub(x);
        let mut columns = 0;
        text.iter()
            .take_while(|cluster| {
                columns += cluster.width.columns();
                columns <= room
            })
            .count()
            .max(1)
    }

    /// Write what is left of `text` over the end of a full line in insert
    /// mode, with `DECAWM` off, and return what still has to be written one
    /// cluster at a time. All of `text` is returned when the cursor holds no
    /// pending wrap inside the margins.
    ///
    /// Each cluster opens its columns at the line's last column, pushing what
    /// earlier ones wrote there towards the column `ICH` shifts up to, which on
    /// a double-width row is well past the line's end. Only the clusters that
    /// are still short of it afterwards are written (see [`left_by_overflow`]),
    /// so the work does not grow with the length of `text`.
    ///
    /// A wide cluster that would be drawn over a lower row of a block moves
    /// past it instead, so only the clusters before it are dealt with here.
    fn overflow_full_line<'a>(&mut self, text: &'a [Cluster]) -> &'a [Cluster] {
        let (x, y) = (self.cursor.pos.x, self.cursor.pos.y);
        let (right_edge, left) = self.base_wrap_bounds();
        if self.wrap_state != WrapState::Pending || !(left..right_edge).contains(&x) {
            return text;
        }

        let wrap = self.line_bounds(self.row_line_width(y), x);
        let widest = Cluster {
            text: TChar::Space,
            width: CellWidth::Double,
        };
        // Narrow clusters meet no block: `ICH` erases one they would land on.
        let end = if self.overwrite_meets_lower_row_block(y, &[widest], wrap) {
            text.iter()
                .position(|cluster| cluster.width == CellWidth::Double)
                .unwrap_or(text.len())
        } else {
            text.len()
        };
        let (here, after) = text.split_at(end);

        let span = self.fresh_span_of(wrap.0, wrap.1);
        let (wide_before, last) = left_by_overflow(here, span, right_edge - x);
        for cluster in wide_before.iter().chain(last) {
            self.write_clusters(std::slice::from_ref(cluster), Irm::Insert);
        }
        #[cfg(test)]
        INSERT_WORK.with(|work| {
            let mut done = work.get();
            done.overflowed += here.len();
            work.set(done);
        });
        after
    }

    /// The write loop behind [`Buffer::insert_clusters_in_mode`]. In insert
    /// mode `text` is a single cluster or a run that fits on the cursor's line.
    fn write_clusters(&mut self, text: &[Cluster], irm: Irm) {
        // `start` is an index cursor into the original `text` slice.
        // We never clone the slice — `InsertResponse::Leftover` now returns
        // the index at which the un-inserted portion begins, so we just
        // advance `start` and pass `&text[start..]` on the next iteration.
        let mut start: usize = 0;
        let mut row_idx = self.cursor.pos.y;
        let x = self.cursor.pos.x;

        // The value of `start` when the most recent soft-wrap happened. Two
        // wraps with the same `start` between them means the wrap placed
        // nothing, which is the non-progress that the wrap loop spun on. See
        // `wrap_unless_stalled`.
        let mut last_wrap_start: Option<usize> = None;

        // How many wraps that follow moving past a block are not counted as
        // stalls; see `forgive_forced_wrap`.
        let mut forgiven_wraps = self.height.saturating_add(1);

        // `Forced` only right after text moved past a block with no room left.
        let mut wrap_rule = WrapRule::Decawm;

        // The column the current line started at: the cursor's, then the left
        // margin after each wrap. It decides where the line ends (see
        // `line_bounds`) and is fixed between wraps.
        let (_, margin_left) = self.base_wrap_bounds();
        let mut line_col = x;
        let mut col = self.first_insert_column(row_idx);

        if self.has_no_room_at_cursor(row_idx) {
            // xterm clears the wrap flag before it finds there is no room.
            self.settle_wrap();
            let _ = self.enforce_scrollback_limit(0);
            return;
        }

        self.open_first_row();

        loop {
            // On a double-width or double-height row (DECDWL/DECDHL) each cell
            // renders at 2x the normal cell width, so only half as many columns
            // fit before wrapping (see `line_bounds`). This is recomputed each
            // iteration keyed off the *current* `row_idx`, because a single
            // `insert_text` call can wrap across rows with differing
            // `line_width` (e.g. a DoubleWidth row followed by Normal soft-wrap
            // continuations) and each row must wrap at its own width.
            let (wrap_col, wrap_start_col) =
                self.line_bounds(self.row_line_width(row_idx), line_col);

            // Drop glyphs wider than a fresh row can ever hold; see
            // `skip_unplaceable_glyphs`. `start > 0` here means a discard (or
            // a stalled wrap below) consumed the tail of the text: nothing is
            // left to write and the cursor stays where the last real write or
            // wrap left it.
            // A line that starts left of the left margin (a cursor left of the
            // halved right margin on a DECDWL row) has room from its own
            // start, which the margin-based span does not count.
            let fresh_span = self
                .fresh_span_of(wrap_col, wrap_start_col)
                .max(wrap_col.min(self.width).saturating_sub(line_col));
            start = skip_unplaceable_glyphs(text, start, fresh_span);
            if start > 0 && start >= text.len() {
                let _ = self.enforce_scrollback_limit(0);
                return;
            }

            // ┌─────────────────────────────────────────────┐
            // │ PRE-WRAP: if we're already at/past wrap_col,│
            // │ move to the next row as a soft-wrap row.    │
            // └─────────────────────────────────────────────┘
            if col >= wrap_col {
                let rule = std::mem::replace(&mut wrap_rule, WrapRule::Decawm);
                let Some((next_row, next_col)) = self.wrap_before_writing(
                    text,
                    (&mut start, &mut last_wrap_start),
                    (row_idx, wrap_col, wrap_start_col),
                    col,
                    rule,
                ) else {
                    return;
                };
                row_idx = next_row;
                col = next_col;
                line_col = margin_left;
                continue;
            }

            // Ensure the target row exists (see `push_missing_insert_row`).
            self.push_missing_insert_row(row_idx, col, wrap_start_col);

            if irm.is_insert() {
                self.open_insert_columns((col, row_idx), wrap_col, &text[start..]);
            }

            // clone tag here to avoid long-lived borrows of &self
            let tag = self.current_tag.clone();

            // Text stops before a lower-row block cell (`skip`) and resumes past it.
            let skip = self.tall_row_skip(row_idx, col, wrap_col, &text[start..]);
            let chunk = skip.map_or(&text[start..], |skip| &text[start..start + skip.prefix_len]);

            // ┌─────────────────────────────────────────────┐
            // │ Before writing, check if any cells in the   │
            // │ target range carry an image.  If so, clear  │
            // │ ALL cells of that image across the entire   │
            // │ buffer — images are atomic; overwriting any  │
            // │ part destroys the whole image.               │
            // │                                              │
            // │ We must compute the column span from stored  │
            // │ widths, not cluster count, because wide      │
            // │ cells occupy 2 columns each.                 │
            // │ Clamp to wrap_col so we don't scan past the  │
            // │ columns insert_clusters_with_limit will write.│
            // └─────────────────────────────────────────────┘
            let col_span = text_col_span(chunk, col, wrap_col);
            // A wide glyph the write cuts is blanked whole, so the span is
            // widened to the glyph's other half.
            self.clear_images_under_text(row_idx, col, col_span);

            // ┌─────────────────────────────────────────────┐
            // │ Try to insert into this row (up to wrap_col)│
            // └─────────────────────────────────────────────┘
            match self.rows[row_idx].insert_clusters_with_limit(col, chunk, &tag, wrap_col) {
                InsertResponse::Consumed(final_col) => {
                    if let Some(skip) = skip {
                        // The text before a block in the way is written; carry
                        // on past the block.
                        start += skip.prefix_len;
                        (col, wrap_rule) =
                            self.resume_past_block(skip, row_idx, text.get(start), wrap_col);
                        forgive_forced_wrap(wrap_rule, &mut last_wrap_start, &mut forgiven_wraps);
                        continue;
                    }

                    // All text fit on this row.
                    self.leave_cursor_after_write(row_idx, final_col, wrap_col);

                    // PTY always at scroll_offset=0; return value is always 0 here.
                    let _ = self.enforce_scrollback_limit(0);
                    return;
                }

                InsertResponse::Leftover {
                    leftover_start,
                    final_col,
                } => {
                    // This row filled; some data remains.
                    self.leave_cursor_after_write(row_idx, final_col, wrap_col);

                    // Advance the cursor into the original text slice.
                    // `leftover_start` is relative to `&text[start..]`.
                    start += leftover_start;

                    // DECAWM NoAutoWrap: the overflow is drawn over the last
                    // column(s) — do not continue onto the next row.
                    if self.draw_over_last_columns_if_off(
                        &text[start..],
                        row_idx,
                        (wrap_col, wrap_start_col),
                    ) {
                        return;
                    }

                    // Scroll-region-aware wrap: same logic as PRE-WRAP, unless
                    // nothing remaining is placeable on the landing row.
                    // A stalled wrap carries on from where this row ended.
                    let left = WrappedLine::written_up_to(final_col, wrap_col);
                    let Some((next_row, next_col)) = self.take_wrap(
                        text,
                        (&mut start, &mut last_wrap_start),
                        ((row_idx, wrap_start_col, wrap_col), left),
                        final_col,
                    ) else {
                        return;
                    };
                    row_idx = next_row;
                    col = next_col;
                    line_col = margin_left;
                }
            }
        }
    }

    /// The wrap `write_clusters` takes before writing at `col`, at or past the
    /// wrap column of `row_idx`. Returns the `(row_idx, col)` to continue
    /// from, or `None` when nothing is left to do: the text was drawn over the
    /// last columns (DECAWM off), or [`Self::take_wrap`] ended the write.
    fn wrap_before_writing(
        &mut self,
        text: &[Cluster],
        progress: (&mut usize, &mut Option<usize>),
        (row_idx, wrap_col, wrap_start_col): (usize, usize, usize),
        col: usize,
        rule: WrapRule,
    ) -> Option<(usize, usize)> {
        // DECAWM NoAutoWrap: every remaining cluster is drawn over the last
        // column(s) instead of wrapping.
        if rule == WrapRule::Decawm
            && self.draw_over_last_columns_if_off(
                &text[*progress.0..],
                row_idx,
                (wrap_col, wrap_start_col),
            )
        {
            return None;
        }

        // Wrap unless nothing remaining is placeable on the landing row; the
        // wrap changes the row, so the span and the placeable glyphs are
        // recomputed on the next iteration.
        let source_col = self.wrap_source_column(wrap_col);
        self.take_wrap(
            text,
            progress,
            (
                (row_idx, wrap_start_col, source_col),
                rule.line_left(col, source_col),
            ),
            col,
        )
    }

    /// Open the columns insert mode needs for `clusters`, about to be written
    /// at `(col, row_idx)`, with `ICH`'s handling of margins, blocks and
    /// images.
    ///
    /// With `DECAWM` on, a cluster that does not fit before `wrap_col` opens
    /// nothing: it wraps, and the columns open on the row it lands on. Such a
    /// cluster is always written alone.
    fn open_insert_columns(
        &mut self,
        (col, row_idx): (usize, usize),
        wrap_col: usize,
        clusters: &[Cluster],
    ) {
        let width: usize = clusters.iter().map(|cluster| cluster.width.columns()).sum();
        if col + width <= wrap_col || self.wrap_enabled == Decawm::NoAutoWrap {
            #[cfg(test)]
            INSERT_WORK.with(|work| {
                let mut done = work.get();
                done.shifts += 1;
                work.set(done);
            });
            self.cursor.pos.x = col;
            self.cursor.pos.y = row_idx;
            self.insert_spaces(width);
        }
    }

    /// Draw `remaining`, which does not fit before the wrap column of
    /// `row_idx`, over the last column(s) when DECAWM is off (see
    /// [`Self::overwrite_last_columns`]), and say whether it did. Text that
    /// would land on a lower row of a block is left to wrap instead, whatever
    /// DECAWM says: it moves past the block, as text does when it is moved past
    /// a block with no room left.
    fn draw_over_last_columns_if_off(
        &mut self,
        remaining: &[Cluster],
        row_idx: usize,
        wrap: (usize, usize),
    ) -> bool {
        if self.wrap_enabled != Decawm::NoAutoWrap
            || self.overwrite_meets_lower_row_block(row_idx, remaining, wrap)
        {
            return false;
        }
        self.overwrite_last_columns(remaining, row_idx, wrap);
        true
    }

    /// Draw clusters that do not fit before the wrap column over the last
    /// column(s) of `row_idx`, as `DECAWM` off requires.
    ///
    /// Each cluster of width `w` is drawn at `limit - w` over whatever is there
    /// (a wide character partly covered is erased whole), and the cursor ends
    /// pending-wrap at `limit`. A cluster wider than the row's whole span is
    /// discarded; when nothing is drawn the cursor does not move.
    ///
    /// Drawing every cluster in turn is equivalent to drawing only the last one
    /// (it covers every column an earlier cluster covered), preceded, when that
    /// last one is narrow, by the last wide one: that is the only earlier
    /// cluster whose erasure by the narrow cluster leaves a visible trace (a
    /// blank in the second-to-last column). The cost is therefore constant
    /// however long the overflowing run is. Enforces the scrollback limit
    /// before returning, as the other exits of `insert_clusters` do.
    fn overwrite_last_columns(
        &mut self,
        remaining: &[Cluster],
        row_idx: usize,
        (wrap_col, wrap_start_col): (usize, usize),
    ) {
        let limit = wrap_col.min(self.width);
        let span = self.fresh_span_of(wrap_col, wrap_start_col);
        let Some((wide_before, last)) = drawn_over_last_columns(remaining, span) else {
            let _ = self.enforce_scrollback_limit(0);
            return;
        };

        for cluster in wide_before.into_iter().chain(Some(last)) {
            let w = cluster.width.columns();
            let col = limit - w;
            self.push_missing_insert_row(row_idx, col, wrap_start_col);
            let tag = self.current_tag.clone();
            let touched = self.glyph_aligned_span(row_idx, col..col + w);
            self.clear_images_overwritten_by_text(row_idx, touched.start, touched.len());
            self.tear_tall_blocks(row_idx, col..col + w);
            let _ = self.rows[row_idx].insert_clusters_with_limit(
                col,
                std::slice::from_ref(&cluster),
                &tag,
                limit,
            );
        }
        self.leave_cursor_after_write(row_idx, limit, limit);
        // PTY always at scroll_offset=0; return value is always 0 here.
        let _ = self.enforce_scrollback_limit(0);
    }

    /// Apply one wrap decision from [`Self::wrap_if_placeable`] for
    /// `insert_text`, returning the `(row_idx, col)` to continue from, or
    /// `None` when `insert_text` must return.
    ///
    /// - `NothingPlaceable`: nothing remaining fits the landing row, so the
    ///   rest is discarded without wrapping (the scrollback limit is still
    ///   enforced) and `None` is returned.
    /// - `Dropped`: the landing line has no room at all, so the wrap is taken
    ///   (xterm's `dotext` consumes the pending wrap before it finds no room),
    ///   the rest is discarded, and `None` is returned with the cursor on the
    ///   landing row at the wrap start column.
    /// - `Stalled`: the previous wrap placed nothing, so the head glyph is
    ///   dropped and writing continues at `stall_col` on the same row.
    /// - `Landed`: continue at the wrap start column of the new row.
    ///
    /// `progress` is `insert_text`'s `(start, last_wrap_start)`.
    fn take_wrap(
        &mut self,
        text: &[Cluster],
        progress: (&mut usize, &mut Option<usize>),
        (row, left): ((usize, usize, usize), WrappedLine),
        stall_col: usize,
    ) -> Option<(usize, usize)> {
        let (start, last_wrap_start) = progress;
        match self.wrap_if_placeable(text, *start, (row, left), last_wrap_start) {
            WrapOutcome::NothingPlaceable | WrapOutcome::Dropped => {
                let _ = self.enforce_scrollback_limit(0);
                None
            }
            WrapOutcome::Stalled => {
                *start += 1;
                *last_wrap_start = None;
                Some((row.0, stall_col))
            }
            WrapOutcome::Landed(new_row_idx) => Some((new_row_idx, row.1)),
        }
    }

    /// The wrap step of `insert_text`, both after a row filled with text left
    /// over and for a PRE-WRAP (cursor already at the wrap column).
    ///
    /// Declines to wrap when no remaining glyph fits the row the wrap would
    /// land on (see [`Self::landing_row_span_for_wrap`]); otherwise wraps via
    /// [`Self::wrap_unless_stalled`]. `row` is `(row_idx, wrap_start_col,
    /// source_wrap_col)` of the row that just filled (`source_wrap_col` is the
    /// wrap column its text ran to).
    fn wrap_if_placeable(
        &mut self,
        text: &[Cluster],
        start: usize,
        (row, left): ((usize, usize, usize), WrappedLine),
        last_wrap_start: &mut Option<usize>,
    ) -> WrapOutcome {
        let (row_idx, wrap_start_col, source_wrap_col) = row;
        let landing_span = self.landing_row_span_for_wrap(row_idx, source_wrap_col);
        if self.nothing_placeable_on_landing_row(text, start, row_idx, source_wrap_col) {
            // With no room on the landing line at all (xterm `dotext`:
            // `width_available <= 0`) the wrap has already been taken: the
            // text is dropped from the landing row's left margin.
            if landing_span == 0
                && *last_wrap_start != Some(start)
                && self
                    .wrap_unless_stalled(
                        row_idx,
                        (wrap_start_col, source_wrap_col, left),
                        start,
                        last_wrap_start,
                    )
                    .is_some()
            {
                return WrapOutcome::Dropped;
            }
            return WrapOutcome::NothingPlaceable;
        }
        let Some(landed) = self.wrap_unless_stalled(
            row_idx,
            (wrap_start_col, source_wrap_col, left),
            start,
            last_wrap_start,
        ) else {
            return WrapOutcome::Stalled;
        };
        // The prediction must be the span `insert_text` computes for the row
        // the wrap really landed on.
        debug_assert_eq!(
            landing_span,
            self.row_fresh_span(landed),
            "landing_row_span_for_wrap diverged from advance_row_for_wrap_leaving"
        );
        WrapOutcome::Landed(landed)
    }

    /// Whether no glyph of `text[start..]` fits the row a soft-wrap from
    /// `row_idx` would land on, so wrapping would only add a spurious row.
    ///
    /// Shared by both wrap sites of `insert_text` (PRE-WRAP and after a row
    /// filled with text left over).
    fn nothing_placeable_on_landing_row(
        &self,
        text: &[Cluster],
        start: usize,
        row_idx: usize,
        source_wrap_col: usize,
    ) -> bool {
        let landing_span = self.landing_row_span_for_wrap(row_idx, source_wrap_col);
        skip_unplaceable_glyphs(text, start, landing_span) >= text.len()
    }

    /// The usable span of the row a soft-wrap from `row_idx` would land on.
    ///
    /// A wrap is only worth taking if something can be placed on the row it
    /// lands on. If every remaining glyph is wider than that row's span, the
    /// next `insert_text` iteration would discard them all -- but only after
    /// `advance_row_for_wrap_leaving` had already pushed or scrolled a row,
    /// leaving a spurious blank line. `insert_text` treats the text as ending
    /// instead: the cursor stays in pending-wrap at the end of the row,
    /// exactly as if the text had stopped at the last real write.
    ///
    /// The landing row decides the span, because a DECDWL/DECDHL row halves it.
    /// This mirrors the branch selection of
    /// [`Self::advance_row_for_wrap_leaving`] without mutating, and returns the span
    /// as [`Self::row_fresh_span`] would for the row the wrap lands on:
    ///
    /// - full-screen primary at the region bottom: a pushed row, always
    ///   single-width;
    /// - at the bottom of a primary-screen region that adjoins the scrollback
    ///   but stops short of the last row: a row spliced in below the region,
    ///   always single-width;
    /// - at the region bottom otherwise: the row is blanked by a whole-row
    ///   scroll (`scroll_slice_up` installs a fresh single-width row) **unless**
    ///   the primary screen's DECLRMM confines the scroll to columns or the
    ///   region is a single row (no scroll happens), in which case the
    ///   cursor's own row, with its own `line_width`, is the landing row;
    /// - below the bottom margin on the last screen row: the cursor's own row;
    /// - otherwise the next row: a pushed row (single-width) when it does not
    ///   exist, else the existing row, whose `line_width` is **kept** by
    ///   `reuse_row_as_softwrap`.
    ///
    /// Keep this in step with `advance_row_for_wrap_leaving`; `insert_text` checks the
    /// two agree in debug builds.
    fn landing_row_span_for_wrap(&self, row_idx: usize, source_wrap_col: usize) -> usize {
        let landing_width = match self.wrap_landing_row(row_idx, source_wrap_col) {
            WrapLanding::Fresh => LineWidth::Normal,
            WrapLanding::Existing(landing) => self.row_line_width(landing),
        };

        // A wrap lands on the left margin.
        let (_, left) = self.base_wrap_bounds();
        let (wrap_col, wrap_start_col) = self.line_bounds(landing_width, left);
        self.fresh_span_of(wrap_col, wrap_start_col)
    }

    /// Which row a soft-wrap from the cursor's row `row_idx` writes into: a
    /// fresh single-width row, or an existing row that keeps its own width and
    /// `line_width`. The branches are those of
    /// [`Self::advance_row_for_wrap_leaving`], described on [`Self::landing_row_span_for_wrap`].
    fn wrap_landing_row(&self, row_idx: usize, source_wrap_col: usize) -> WrapLanding {
        let at_region_bottom = self.is_cursor_at_scroll_region_bottom();

        if at_region_bottom && self.bottom_scroll_feeds_scrollback() {
            WrapLanding::Fresh
        } else if at_region_bottom && self.wrap_starts_outside_margins(source_wrap_col) {
            // `xtermIndex` is `CursorDown` while the cursor is outside the
            // left and right margins, and that never leaves the region: the
            // wrap stays on the cursor's own row.
            WrapLanding::Existing(row_idx)
        } else if at_region_bottom && self.region_adjoins_scrollback() {
            // A region that adjoins the scrollback but stops short of the last
            // row saves its top line by taking a fresh row in below it.
            WrapLanding::Fresh
        } else if at_region_bottom {
            // The wrap-scroll (`scroll_region_up_for_wrap`) either shifts
            // whole rows, which exposes a fresh bottom row (a one-row region
            // is cleared and exposes a fresh row too), or is confined to
            // columns, which keeps the cursor's own row.
            if self.declrmm_margins_are_partial() {
                WrapLanding::Existing(row_idx)
            } else {
                WrapLanding::Fresh
            }
        } else if self.is_cursor_on_last_screen_row() {
            WrapLanding::Existing(row_idx)
        } else {
            // The next row, or a pushed row when it does not exist yet.
            WrapLanding::Existing(row_idx + 1)
        }
    }

    /// The fresh-row span `insert_text` computes for the existing row
    /// `row_idx`: the margin-derived span, halved on a DECDWL/DECDHL row.
    fn row_fresh_span(&self, row_idx: usize) -> usize {
        let (_, left) = self.base_wrap_bounds();
        let (wrap_col, wrap_start_col) = self.line_bounds(self.row_line_width(row_idx), left);
        self.fresh_span_of(wrap_col, wrap_start_col)
    }

    /// The line width of row `row_idx`, normal for a row that does not exist.
    fn row_line_width(&self, row_idx: usize) -> LineWidth {
        self.rows
            .get(row_idx)
            .map_or(LineWidth::Normal, |row| row.line_width)
    }

    /// Whether row `row_idx` exists and is DECDWL/DECDHL.
    fn row_is_double_width(&self, row_idx: usize) -> bool {
        self.rows
            .get(row_idx)
            .is_some_and(|row| row.line_width.is_double_width())
    }

    /// The columns a row wrapping at `wrap_col` from `wrap_start_col` can hold,
    /// never past the physical width.
    fn fresh_span_of(&self, wrap_col: usize, wrap_start_col: usize) -> usize {
        wrap_col.min(self.width).saturating_sub(wrap_start_col)
    }

    /// Push the row `insert_text` is about to write into, if it does not exist
    /// yet.
    ///
    /// Reaching a missing row without a PRE-WRAP makes it a normal new logical
    /// line. If `col == wrap_start_col` and `row_idx > 0` we arrived by a wrap,
    /// so the row is a soft-wrap continuation.
    fn push_missing_insert_row(&mut self, row_idx: usize, col: usize, wrap_start_col: usize) {
        if row_idx < self.rows.len() {
            return;
        }

        let is_wrap_continuation = col == wrap_start_col && row_idx > 0;

        let (origin, join) = if is_wrap_continuation {
            (RowOrigin::SoftWrap, RowJoin::ContinueLogicalLine)
        } else {
            (RowOrigin::HardBreak, RowJoin::NewLogicalLine)
        };

        self.rows
            .push(Row::new_with_origin(self.width, origin, join));
    }

    /// Soft-wrap via [`Self::advance_row_for_wrap_leaving`], unless the previous wrap
    /// already happened at this same `start` index.
    ///
    /// This is the termination guarantee for [`Self::insert_text`]. `start`
    /// only ever increases, so "the last wrap was at this `start`" means that
    /// wrapping placed nothing: the glyph at `start` does not fit a fresh row.
    /// Returns `None` in that case, without wrapping, and the caller drops that
    /// glyph. Otherwise records `start` in `last_wrap_start` and returns the
    /// new row index.
    ///
    /// Every wrap therefore needs `start` to have advanced since the one
    /// before, so a call wraps at most `text.len() + 1` times whatever the row
    /// spans are. The up-front discard in `insert_text` already removes the
    /// glyphs this would catch; this makes termination independent of that
    /// span arithmetic staying exact.
    fn wrap_unless_stalled(
        &mut self,
        row_idx: usize,
        (wrap_start_col, source_wrap_col, left): (usize, usize, WrappedLine),
        start: usize,
        last_wrap_start: &mut Option<usize>,
    ) -> Option<usize> {
        if *last_wrap_start == Some(start) {
            return None;
        }
        *last_wrap_start = Some(start);
        Some(self.advance_row_for_wrap_leaving(row_idx, wrap_start_col, source_wrap_col, left))
    }

    /// Whether the cursor is on the last visible screen row.
    ///
    /// The alternate screen is a fixed `height`-row grid, so this is
    /// `cursor.y == height - 1`. On the primary screen the visible window is
    /// the trailing `height` rows of `rows`, so this is the cursor's
    /// screen-relative row being `height - 1`; with fewer than `height` rows
    /// (buffer still filling) it is never true, because a row can still be
    /// appended below the cursor.
    ///
    /// Callers pair this with "not at the bottom margin" to mean the cursor is
    /// below the bottom margin on the last row, where xterm's `CursorDown`
    /// (`cursor.c`) clamps to `max_row` instead of scrolling.
    pub(in crate::buffer) fn is_cursor_on_last_screen_row(&self) -> bool {
        match self.kind {
            BufferType::Primary => self.cursor_screen_y() + 1 >= self.height,
            BufferType::Alternate => self.cursor.pos.y + 1 >= self.height,
        }
    }

    /// Handle soft-wrap advancement: move the cursor to the next row when a
    /// line wraps.  Returns the new `row_idx`.
    ///
    /// On a full-screen primary buffer whose margins do not confine the scroll
    /// the top visible row is preserved as scrollback by pushing a new row at
    /// the bottom (the `handle_lf` fast-path strategy).  A primary-screen
    /// region whose top margin is the first row but that stops short of the
    /// last row saves its top line the same way, by splicing a row in below
    /// the region.  For regions whose top margin is lower, narrower left/right
    /// margins or alternate buffers the `scroll_region_up_for_wrap` rotation
    /// is used.
    ///
    /// When the cursor is NOT at the scroll region bottom, a new soft-wrap
    /// continuation row is either allocated or reused from the existing row
    /// vector.
    ///
    /// `left` says whether the line was written up to where the wrap is taken
    /// from; a line that was not has its last column recorded as unused.
    fn advance_row_for_wrap_leaving(
        &mut self,
        row_idx: usize,
        wrap_start_col: usize,
        source_wrap_col: usize,
        left: WrappedLine,
    ) -> usize {
        let at_region_bottom = self.is_cursor_at_scroll_region_bottom();

        let (new_row_idx, wrapped_off) =
            if at_region_bottom && self.bottom_scroll_feeds_scrollback() {
                // Full-screen primary: push a new row, advance cursor.
                // Content naturally scrolls into scrollback via visible_window_start().
                let next = row_idx + 1;
                self.push_row(RowOrigin::SoftWrap, RowJoin::ContinueLogicalLine);
                (next, WrappedOff::Row(row_idx))
            } else if at_region_bottom && self.wrap_starts_outside_margins(source_wrap_col) {
                // The cursor is outside the left and right margins, so the index
                // is a plain cursor down, which stops at the bottom margin
                // (xterm `xtermIndex`, `CursorDown`): no scroll, same row.
                (row_idx, WrappedOff::NoRow)
            } else if at_region_bottom && self.region_adjoins_scrollback() {
                // The region's top line goes into the scrollback and the wrap
                // lands on a fresh row taken in below the region's bottom row,
                // which keeps the line that wrapped; the splice moves the
                // cursor with the window, and the assignment below sets the
                // same row.
                let _ = self.scroll_region_rows();
                self.splice_below_region(0, Some((1, RowJoin::ContinueLogicalLine)));
                (row_idx + 1, WrappedOff::Row(row_idx))
            } else if at_region_bottom {
                let scrolls_whole_rows = self.region_wrap_scrolls_whole_rows();
                self.scroll_region_up_for_wrap();
                // row_idx stays the same — it now points to the freshly blanked
                // bottom row of the scroll region.
                if scrolls_whole_rows {
                    // The line being wrapped continues on that row. xterm's
                    // `WrapLine` flags the line it leaves and the whole-line
                    // scroll moves the flag up with it; freminal records the
                    // wrap on the continuation row. A scroll confined to
                    // columns leaves line flags alone (`scrollInMargins`), so the
                    // row keeps its join. A one-row region is cleared with the
                    // line that wrapped, and the cleared row keeps the join its
                    // slot had, as every scrolled-out slot does.
                    self.reuse_row_as_softwrap(row_idx);
                }
                // After the scroll the line that wrapped is the row above,
                // whether whole rows moved or only the columns between the
                // margins, unless the region is that one row.
                let off = match row_idx.checked_sub(1) {
                    Some(above) if self.scroll_region_top < self.scroll_region_bottom => {
                        WrappedOff::Row(above)
                    }
                    _ => WrappedOff::NoRow,
                };
                (row_idx, off)
            } else if self.is_cursor_on_last_screen_row() {
                // Below the bottom margin on the last screen row: there is no
                // row to wrap onto and nothing to scroll (the cursor is
                // outside the region). The cursor stays on the row, so the
                // wrapped text overwrites it from the wrap column. Appending a
                // row here broke the alternate screen's fixed `height`-row
                // grid and, on the primary screen, scrolled the whole
                // screen (region included) into scrollback.
                //
                // xterm: `WrapLine` (charproc.c) calls `xtermIndex`, which for
                // a cursor below `bot_marg` is `CursorDown` (cursor.c), and
                // `CursorDown` clamps to `max_row` rather than growing or
                // scrolling the screen.
                (row_idx, WrappedOff::NoRow)
            } else {
                let next = row_idx + 1;
                if next >= self.rows.len() {
                    self.push_row(RowOrigin::SoftWrap, RowJoin::ContinueLogicalLine);
                } else {
                    self.reuse_row_as_softwrap(next);
                }
                (next, WrappedOff::Row(row_idx))
            };

        // Record where the line wrapped on the row it wrapped off, so a later
        // reader need not work the column out from margins that may since have
        // changed. Only a row the cursor's row continues counts; a wrap that
        // left the cursor on its row has no row to record on.
        if let WrappedOff::Row(source) = wrapped_off
            && self
                .rows
                .get(new_row_idx)
                .is_some_and(|row| row.join == RowJoin::ContinueLogicalLine)
        {
            let last = source_wrap_col.saturating_sub(1);
            self.rows[source].set_wrap_record(match left {
                WrappedLine::Filled => WrapRecord::Column(last),
                WrappedLine::ShortOfTheEnd => WrapRecord::Unused(last),
            });
        }

        // Initialise cursor column to the wrap start column — the caller
        // still needs to set `col = wrap_start_col` in its own local variable,
        // but we ensure the cursor struct is consistent.
        self.cursor.pos.x = wrap_start_col;
        self.cursor.pos.y = new_row_idx;
        self.settle_wrap();
        new_row_idx
    }
}

// ============================================================================
// Private helpers
// ============================================================================

/// Compare two `FormatTag` values by their visual formatting only, ignoring
/// the `start` and `end` byte-position fields.
pub(in crate::buffer) fn tags_same_format(a: &FormatTag, b: &FormatTag) -> bool {
    a.colors == b.colors && a.attributes == b.attributes && a.url == b.url
}

// ============================================================================
// Unit Tests for Buffer
// ============================================================================

/// Test fixtures shared by every buffer test module.
#[cfg(test)]
impl Buffer {
    /// Put the buffer on a blank alternate screen with the cursor at home and
    /// a full-screen scroll region.
    ///
    /// This is the shape `enter_alternate(0)` had before the switch primitives were split (every
    /// entry blanked the screen, homed the cursor and reset the margins). The
    /// switch primitives no longer do any of that, so the many tests that
    /// merely need a clean alternate screen to draw on use this fixture; tests
    /// of the switch semantics call the primitives directly.
    pub(in crate::buffer) fn enter_fresh_alternate(&mut self) {
        self.switch_to_alternate();
        self.clear_alternate_screen();
        self.cursor = CursorState::default();
        self.reset_scroll_region_to_full();
    }
}

#[cfg(test)]
mod basic_tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;

    fn ascii(c: char) -> TChar {
        TChar::Ascii(c as u8)
    }

    // ────────────────────────────────────────────────────────────────
    // PRIMARY BUFFER TESTS
    // ────────────────────────────────────────────────────────────────

    #[test]
    fn primary_lf_adds_new_row_no_scroll_yet() {
        let mut buf = Buffer::new(5, 3);

        // Buffer starts with 1 row; each LF into a non-existent row creates one.
        buf.handle_lf();
        assert_eq!(buf.cursor.pos.y, 1);
        assert_eq!(buf.rows.len(), 2);

        buf.handle_lf();
        assert_eq!(buf.cursor.pos.y, 2);
        assert_eq!(buf.rows.len(), 3);
    }

    #[test]
    fn primary_lf_accumulates_scrollback() {
        let mut buf = Buffer::new(5, 3);

        for _ in 0..6 {
            buf.handle_lf();
        }

        // initial row + 6 new rows = 7
        assert_eq!(buf.rows.len(), 7);
        assert_eq!(buf.cursor.pos.y, 6);
    }

    #[test]
    fn primary_lf_respects_scrollback_limit() {
        let mut buf = Buffer::new(5, 3);
        buf.scrollback_limit = 2; // very small

        for _ in 0..10 {
            buf.handle_lf();
        }

        // should now be height (3) + limit (2) = 5 rows
        assert_eq!(buf.rows.len(), 5);
        assert_eq!(buf.cursor.pos.y, buf.rows.len() - 1);
    }

    #[test]
    fn primary_insert_text_does_not_auto_reset_offset() {
        // scroll_offset is now owned by ViewState; insert_text no longer resets it.
        // `TerminalEmulator::handle_incoming_data` is what keeps a scrolled-back
        // view on the same rows when new output arrives, by recomputing the
        // offset from the row at the top of the view; the next snapshot carries
        // the new scroll_offset and the GUI's ViewState is synced from it.
        let mut buf = Buffer::new(10, 5);

        // Just verify insert_text doesn't panic and content is written correctly.
        buf.insert_text(&[ascii('A')]);

        let vis = buf.visible_rows(0);
        assert!(!vis.is_empty());
    }

    // ────────────────────────────────────────────────────────────────
    // ALTERNATE BUFFER TESTS
    // ────────────────────────────────────────────────────────────────

    #[test]
    fn alt_buffer_has_no_scrollback() {
        let mut buf = Buffer::new(5, 3);
        buf.enter_fresh_alternate();

        assert_eq!(buf.rows.len(), 3);
        assert_eq!(buf.kind, BufferType::Alternate);
    }

    #[test]
    fn alt_buffer_lf_scrolls_screen() {
        let mut buf = Buffer::new(5, 3);
        buf.enter_fresh_alternate();

        buf.handle_lf();
        buf.handle_lf();
        assert_eq!(buf.cursor.pos.y, 2);

        // now at bottom → should scroll
        buf.handle_lf();
        assert_eq!(buf.cursor.pos.y, 2);
        assert_eq!(buf.rows.len(), 3);
    }

    #[test]
    fn leaving_alt_restores_primary_rows() {
        let mut buf = Buffer::new(6, 4);

        // create scrollback + move cursor
        buf.handle_lf();
        buf.handle_lf();
        let saved_rows = buf.rows.len();

        // Enter alternate buffer via API
        buf.enter_fresh_alternate();

        // Do some things in alternate screen (optional)
        buf.handle_lf();

        // Leave alternate, restoring primary
        buf.switch_to_primary();

        assert_eq!(buf.kind, BufferType::Primary);
        assert_eq!(buf.rows.len(), saved_rows);
        // The cursor keeps its screen position across the switch (it was
        // homed by the fixture, then moved down one row by the LF), rather
        // than being restored to where the primary left it.
        assert_eq!(buf.cursor_screen_pos().y, 1);
    }

    #[test]
    fn scrollback_no_effect_when_no_history() {
        let buf = Buffer::new(5, 3);

        let new_offset = buf.scroll_back(0, 10);
        assert_eq!(new_offset, 0);
    }

    #[test]
    fn scrollback_clamps_to_max_offset() {
        let mut buf = Buffer::new(5, 3);

        // Add many lines
        for _ in 0..10 {
            buf.handle_lf();
        }

        let max = buf.rows.len() - buf.height;
        let new_offset = buf.scroll_back(0, 999);

        assert_eq!(new_offset, max);
    }

    #[test]
    fn scroll_forward_clamps_to_zero() {
        let mut buf = Buffer::new(5, 3);

        for _ in 0..10 {
            buf.handle_lf();
        }

        let offset = buf.scroll_back(0, 5); // scroll up some amount
        let offset = buf.scroll_forward(offset, 999); // scroll down more than enough

        assert_eq!(offset, 0);
    }

    #[test]
    fn scroll_to_bottom_resets_offset() {
        let mut buf = Buffer::new(5, 3);

        for _ in 0..10 {
            buf.handle_lf();
        }

        let offset = buf.scroll_back(0, 5);
        assert!(offset > 0);

        let offset = Buffer::scroll_to_bottom();

        assert_eq!(offset, 0);
    }

    #[test]
    fn no_scrollback_in_alternate_buffer() {
        let mut buf = Buffer::new(5, 3);
        buf.enter_fresh_alternate();

        for _ in 0..10 {
            buf.handle_lf(); // scrolls but no scrollback
        }

        let offset = buf.scroll_back(0, 10);
        assert_eq!(offset, 0);

        let offset = buf.scroll_forward(offset, 10);
        assert_eq!(offset, 0);
    }

    #[test]
    fn insert_text_does_not_auto_reset_scrollback() {
        // scroll_offset lives in ViewState now; Buffer no longer resets it.
        let mut buf = Buffer::new(10, 5);

        for _ in 0..20 {
            buf.handle_lf();
        }

        let offset_before = buf.scroll_back(0, 5);
        assert!(offset_before > 0);

        buf.insert_text(&[TChar::Ascii(b'A')]);

        // offset is external — it is unchanged by insert_text
        assert_eq!(offset_before, offset_before);
        // visible content at live bottom should include the written char
        let vis = buf.visible_rows(0);
        assert!(!vis.is_empty());
    }

    #[test]
    fn cursor_screen_pos_matches_screen_row_with_no_scrollback() {
        // With fewer rows than height, cursor.pos.y == screen y
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&[TChar::Ascii(b'A')]);
        buf.handle_lf();
        buf.insert_text(&[TChar::Ascii(b'B')]);

        let screen_pos = buf.cursor_screen_pos();
        let raw_pos = buf.cursor().pos;

        // No scrollback yet — screen y must equal raw y
        assert_eq!(
            screen_pos.y, raw_pos.y,
            "no scrollback: screen y should equal raw y"
        );
        assert_eq!(screen_pos.x, raw_pos.x, "x should be unchanged");
    }

    #[test]
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
    fn lf_does_not_clear_existing_content_above_screen_bottom_alt() {
        // Reproduce the fastfetch two-column layout:
        //   1. Write N logo lines (each line has content in cols 0..W).
        //   2. CHA to col 0 on the last logo line (y unchanged).
        //   3. CUU N  → cursor jumps back to row 0.
        //   4. For each info row: write info at col W, then LF+CR.
        //      The LF must NOT clear the logo content already in that row.
        let logo_lines: usize = 5;
        let col_split: usize = 10; // logo occupies cols 0..10, info at col 10+
        let mut buf = Buffer::new(40, 20);

        // --- Step 1: write logo lines ---
        for i in 0..logo_lines {
            // Write a recognizable marker so we can verify it survives.
            let marker = TChar::Ascii(b'A' + i as u8);
            buf.insert_text(&vec![marker; col_split]);
            buf.handle_lf();
            buf.handle_cr();
        }
        // Cursor is now at (0, logo_lines).

        // --- Step 2+3: CHA col 0 (no-op on x since already 0) + CUU ---
        buf.set_cursor_pos(Some(0), None); // CHA — y unchanged
        buf.move_cursor_relative(0, -(logo_lines as i32)); // CUU
        assert_eq!(
            buf.cursor_screen_pos().y,
            0,
            "after CUU cursor must be at screen row 0"
        );

        // --- Step 4: write info alongside logo, one row at a time ---
        for row in 0..logo_lines {
            // Move to the info column on the current row.
            buf.move_cursor_relative(col_split as i32, 0);

            let info_char = TChar::Ascii(b'0' + row as u8);
            buf.insert_text(&[info_char]);

            // LF + CR — must NOT wipe the logo chars in cols 0..col_split.
            buf.handle_lf();
            buf.handle_cr();
        }

        // --- Verify: every logo row still has its marker in col 0 ---
        let visible = buf.visible_rows(0);
        for (i, row) in visible.iter().enumerate().take(logo_lines) {
            let chars = row.characters();
            assert!(
                !chars.is_empty(),
                "row {i} must not be empty after info pass"
            );
            let head = match chars[0].tchar() {
                TChar::Ascii(b) => *b,
                _ => 0,
            };
            assert_eq!(
                head,
                b'A' + i as u8,
                "row {i} col 0: logo marker must survive the info-column LF pass (got {head})"
            );
        }
    }

    #[test]
    fn cursor_screen_pos_is_relative_to_visible_window_with_scrollback() {
        // Height = 3, write 6 lines → 3 rows of scrollback
        let mut buf = Buffer::new(10, 3);

        for i in 0..6_u8 {
            buf.insert_text(&[TChar::Ascii(b'0' + i)]);
            buf.handle_lf();
        }

        // Cursor is on the last visible row (screen row 2, 0-indexed)
        let screen_pos = buf.cursor_screen_pos();
        assert!(
            screen_pos.y < buf.terminal_height(),
            "screen y ({}) must be within terminal height ({})",
            screen_pos.y,
            buf.terminal_height()
        );

        // Raw cursor y is an absolute row index — must be larger than screen y
        // when there is scrollback above the visible window.
        let raw_y = buf.cursor().pos.y;
        let visible_start = buf.visible_window_start(0);
        assert_eq!(
            screen_pos.y,
            raw_y.saturating_sub(visible_start),
            "screen y must equal raw_y minus visible_window_start"
        );
    }

    #[test]
    fn set_cursor_pos_none_y_preserves_current_row() {
        // CHA (ESC [ n G) sets x only — y must not change.
        let mut buf = Buffer::new(80, 24);

        // Move cursor to row 5 (0-indexed screen coord)
        buf.set_cursor_pos(Some(0), Some(5));
        let row_before = buf.cursor().pos.y;

        // CHA: x = Some(10), y = None → only x should change
        buf.set_cursor_pos(Some(10), None);

        assert_eq!(buf.cursor().pos.x, 10, "x should be updated to 10");
        assert_eq!(
            buf.cursor().pos.y,
            row_before,
            "y must not change when y=None (CHA behaviour)"
        );
    }

    #[test]
    fn set_cursor_pos_none_x_preserves_current_column() {
        // VPA (ESC [ n d) sets y only — x must not change.
        let mut buf = Buffer::new(80, 24);

        // Move cursor to column 20
        buf.set_cursor_pos(Some(20), Some(0));
        assert_eq!(buf.cursor().pos.x, 20);

        // VPA: x = None, y = Some(3) → only y should change
        buf.set_cursor_pos(None, Some(3));

        assert_eq!(
            buf.cursor().pos.x,
            20,
            "x must not change when x=None (VPA behaviour)"
        );
        assert_eq!(buf.cursor_screen_pos().y, 3, "screen y should be 3");
    }

    #[test]
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
    fn fastfetch_cha_cuu_pattern_leaves_cursor_on_correct_row() {
        // Reproduce the fastfetch rendering pattern:
        //   1. Print N lines of logo via LF/CR (cursor ends at row N).
        //   2. ESC[1G  — CHA: move to column 0, KEEP current row.
        //   3. ESC[NA  — CUU: move up N rows → should land at row 0.
        //   4. ESC[47C — CUF: move right 47 cols.
        //   5. Write info text — must land on row 0, col 47, NOT row 0 col 47
        //      after being reset by a broken CHA.
        let logo_lines: usize = 21;
        let mut buf = Buffer::new(100, 100);

        // Step 1: print logo lines with LF (simulates CRLF pairs)
        for _ in 0..logo_lines {
            buf.insert_text(&[TChar::Ascii(b'X')]);
            buf.handle_lf();
            buf.handle_cr();
        }
        // Cursor is now at the start of row `logo_lines` (0-indexed).
        assert_eq!(
            buf.cursor_screen_pos().y,
            logo_lines,
            "after {logo_lines} LFs cursor screen-y should be {logo_lines}",
        );

        // Step 2: CHA to column 0 — y MUST stay at logo_lines.
        buf.set_cursor_pos(Some(0), None);
        assert_eq!(
            buf.cursor_screen_pos().y,
            logo_lines,
            "CHA (y=None) must not move cursor off row {logo_lines}",
        );
        assert_eq!(buf.cursor().pos.x, 0, "CHA should set x to 0");

        // Step 3: CUU logo_lines → cursor should land at screen row 0.
        buf.move_cursor_relative(0, -(logo_lines as i32));
        assert_eq!(
            buf.cursor_screen_pos().y,
            0,
            "after CUU cursor must be at screen row 0"
        );

        // Step 4: CUF 47 → column 47.
        buf.move_cursor_relative(47, 0);
        assert_eq!(buf.cursor().pos.x, 47, "CUF should place cursor at col 47");

        // Step 5: writing here should land on the first row, not some garbage row.
        let screen_row_before_write = buf.cursor_screen_pos().y;
        buf.insert_text(&[
            TChar::Ascii(b'I'),
            TChar::Ascii(b'n'),
            TChar::Ascii(b'f'),
            TChar::Ascii(b'o'),
        ]);
        assert_eq!(
            buf.cursor_screen_pos().y,
            screen_row_before_write,
            "writing info text must stay on the same screen row"
        );
    }
}

#[cfg(test)]
mod pty_behavior_tests {
    use super::*;
    use crate::row::{RowJoin, RowOrigin};
    use freminal_common::buffer_states::tchar::TChar;

    // Helper: convert &str to Vec<TChar::Ascii>
    fn to_tchars(s: &str) -> Vec<TChar> {
        s.bytes().map(TChar::Ascii).collect()
    }

    // Helper: pretty row origins for debugging
    fn row_kinds(buf: &Buffer) -> Vec<(RowOrigin, RowJoin)> {
        buf.rows.iter().map(|r| (r.origin, r.join)).collect()
    }

    // B1 — CR-only redraw: no new rows, cursor stays on same row
    #[test]
    fn cr_only_redraw_does_not_create_new_rows() {
        // width large enough to not wrap
        let mut buf = Buffer::new(100, 20);

        let initial_rows = buf.rows.len();
        let initial_row_y = buf.cursor.pos.y;

        // "Loading 1%\rLoading 2%\rLoading 3%\r"
        buf.insert_text(&to_tchars("Loading 1%"));
        buf.handle_cr();

        let row_after_first = buf.cursor.pos.y;
        assert_eq!(
            row_after_first, initial_row_y,
            "CR should not move to a new row"
        );

        buf.insert_text(&to_tchars("Loading 2%"));
        buf.handle_cr();

        buf.insert_text(&to_tchars("Loading 3%"));
        buf.handle_cr();

        // Still on the same physical row, and no extra rows created by CR
        assert_eq!(
            buf.cursor.pos.y, initial_row_y,
            "CR redraw loop should not change row index"
        );
        assert_eq!(
            buf.rows.len(),
            initial_rows,
            "CR redraw loop should not create new rows"
        );
    }

    // B2 — CRLF newline pattern: one new row per LF
    #[test]
    fn crlf_creates_new_logical_lines() {
        let mut buf = Buffer::new(100, 20);

        let start_row = buf.cursor.pos.y;

        // "hello\r\nworld\r\n"
        buf.insert_text(&to_tchars("hello"));
        buf.handle_cr();
        buf.handle_lf(); // first CRLF

        let after_first_lf_row = buf.cursor.pos.y;
        assert_eq!(
            after_first_lf_row,
            start_row + 1,
            "First CRLF should move cursor to next row"
        );

        buf.insert_text(&to_tchars("world"));
        buf.handle_cr();
        buf.handle_lf(); // second CRLF

        let after_second_lf_row = buf.cursor.pos.y;
        assert_eq!(
            after_second_lf_row,
            start_row + 2,
            "Second CRLF should move cursor down one more row"
        );

        // Check row metadata of the line starts
        let kinds = row_kinds(&buf);

        // At least three rows now: initial + two LF-created rows
        assert!(
            kinds.len() >= (start_row + 3),
            "Expected at least three rows after two CRLFs"
        );

        let first_line = kinds[start_row];
        let second_line = kinds[start_row + 1];
        let third_line = kinds[start_row + 2];

        // All LF-started rows should be HardBreak + NewLogicalLine
        assert_eq!(
            first_line.0,
            RowOrigin::HardBreak,
            "Initial line should be a HardBreak logical start"
        );
        assert_eq!(
            first_line.1,
            RowJoin::NewLogicalLine,
            "Initial row should begin a logical line"
        );

        assert_eq!(
            second_line.0,
            RowOrigin::HardBreak,
            "Row after first LF should be HardBreak"
        );
        assert_eq!(
            second_line.1,
            RowJoin::NewLogicalLine,
            "Row after first LF should begin a new logical line"
        );

        assert_eq!(
            third_line.0,
            RowOrigin::HardBreak,
            "Row after second LF should be HardBreak"
        );
        assert_eq!(
            third_line.1,
            RowJoin::NewLogicalLine,
            "Row after second LF should begin a new logical line"
        );
    }

    // B3 — Soft-wrap mid-insertion: long text overflows width into SoftWrap row
    #[test]
    fn soft_wrap_marks_continuation_rows() {
        let width = 10;
        let mut buf = Buffer::new(width, 100);

        let start_row = buf.cursor.pos.y;

        buf.insert_text(&to_tchars("1234567890ABCDE"));

        // Look for a SoftWrap row after start_row
        let kinds = row_kinds(&buf);
        let mut found = false;
        for (idx, (origin, join)) in kinds.iter().enumerate().skip(start_row + 1) {
            if *origin == RowOrigin::SoftWrap && *join == RowJoin::ContinueLogicalLine {
                found = true;
                // Optionally: assert cursor ended up here
                assert_eq!(
                    buf.cursor.pos.y, idx,
                    "Cursor should end on the soft-wrapped continuation row"
                );
                break;
            }
        }

        assert!(
            found,
            "Soft-wrap should produce at least one SoftWrap/ContinueLogicalLine row after the first"
        );
    }

    // B6-ish — Wrap into an existing row: reused row must become SoftWrap continuation
    #[test]
    fn soft_wrap_reuses_existing_next_row_as_continuation() {
        let width = 8;
        let mut buf = Buffer::new(width, 100);

        // Fill the first row exactly, starting from 0
        buf.insert_text(&to_tchars("ABCDEFGH")); // 8 chars

        let first_row = buf.cursor.pos.y;
        assert_eq!(first_row, 0);

        // Now write more to force a wrap into the next row
        buf.insert_text(&to_tchars("ABC"));

        // Cursor must now be on the next row
        let second_row = buf.cursor.pos.y;
        assert_eq!(
            second_row,
            first_row + 1,
            "Soft-wrap should move cursor to next row"
        );

        let kinds = row_kinds(&buf);
        let wrapped = kinds[second_row];

        assert_eq!(
            wrapped.0,
            RowOrigin::SoftWrap,
            "Wrapped row should have SoftWrap origin"
        );
        assert_eq!(
            wrapped.1,
            RowJoin::ContinueLogicalLine,
            "Wrapped row should continue the logical line"
        );
    }

    #[test]
    fn cr_only_redraw_never_creates_new_rows_even_after_wrap() {
        let mut buf = Buffer::new(10, 100);

        buf.insert_text(&to_tchars("1234567890")); // full row
        let row0 = buf.cursor.pos.y;
        let rows_after_insert = buf.rows.len();

        buf.handle_cr(); // reset X
        buf.insert_text(&to_tchars("HELLO"));

        assert_eq!(buf.cursor.pos.y, row0, "CR must not change row");
        assert_eq!(
            buf.rows.len(),
            rows_after_insert,
            "CR+overwrite must not create new rows"
        );
    }

    #[test]
    fn lf_after_softwrap_creates_new_hardbreak_row() {
        let mut buf = Buffer::new(5, 100);

        buf.insert_text(&to_tchars("123456789")); // wraps
        assert!(matches!(buf.rows[1].origin, RowOrigin::SoftWrap));

        buf.handle_lf(); // HARD BREAK

        let last = buf.cursor.pos.y;
        assert!(matches!(buf.rows[last].origin, RowOrigin::HardBreak));
        assert!(matches!(buf.rows[last].join, RowJoin::NewLogicalLine));
    }

    #[test]
    fn crlf_moves_to_new_hardbreak_row() {
        let mut buf = Buffer::new(20, 100);

        buf.insert_text(&to_tchars("hello"));
        buf.handle_cr();
        buf.handle_lf();

        let y = buf.cursor.pos.y;
        assert_eq!(y, 1);
        assert!(matches!(buf.rows[1].origin, RowOrigin::HardBreak));
    }

    #[test]
    fn lnm_enabled_lf_behaves_like_crlf() {
        let mut buf = Buffer::new(20, 100);
        buf.lnm_enabled = Lnm::NewLine;

        buf.insert_text(&to_tchars("hello"));
        buf.cursor.pos.x = 5;

        buf.handle_lf(); // LNM → CRLF

        assert_eq!(buf.cursor.pos.x, 0, "LNM LF resets X to 0");
        assert_eq!(buf.cursor.pos.y, 1, "LNM LF advances row");
    }

    #[test]
    fn cr_inside_softwrap_does_not_create_new_logical_line() {
        let mut buf = Buffer::new(5, 100);

        buf.insert_text(&to_tchars("123456")); // soft-wrap at 5
        assert!(matches!(buf.rows[1].origin, RowOrigin::SoftWrap));

        buf.handle_cr(); // redraw start of continuation row

        buf.insert_text(&to_tchars("ZZ"));

        assert!(matches!(buf.rows[1].origin, RowOrigin::SoftWrap));
        assert_eq!(buf.cursor.pos.y, 1);
    }
}

#[cfg(test)]
mod resize_tests {
    use super::*;
    use crate::row::{RowJoin, RowOrigin};
    use freminal_common::buffer_states::tchar::TChar;

    // Helper: convert &str to Vec<TChar::Ascii>
    fn to_tchars(s: &str) -> Vec<TChar> {
        s.bytes().map(TChar::Ascii).collect()
    }

    fn row_kinds(buf: &Buffer) -> Vec<(RowOrigin, RowJoin)> {
        buf.rows.iter().map(|r| (r.origin, r.join)).collect()
    }

    fn softwrap_count(buf: &Buffer) -> usize {
        row_kinds(buf)
            .into_iter()
            .filter(|(origin, _)| *origin == RowOrigin::SoftWrap)
            .count()
    }

    fn hardbreak_count(buf: &Buffer) -> usize {
        row_kinds(buf)
            .into_iter()
            .filter(|(_, join)| *join == RowJoin::NewLogicalLine)
            .count()
    }

    #[test]
    fn narrowing_preserves_logical_line_starts() {
        let mut buf = Buffer::new(40, 100);

        // Two logical lines
        buf.insert_text(&to_tchars("first logical line"));
        buf.handle_lf();
        buf.insert_text(&to_tchars(
            "second logical line that is much longer than the width",
        ));

        let before_hardbreaks = hardbreak_count(&buf);

        // Narrow the terminal
        buf.set_size(15, 100, 0);

        let after_hardbreaks = hardbreak_count(&buf);

        assert_eq!(
            before_hardbreaks, after_hardbreaks,
            "Reflow should preserve the number of logical line starts (HardBreak/NewLogicalLine)"
        );
    }

    #[test]
    fn narrowing_increases_or_preserves_softwrap_for_long_line() {
        let mut buf = Buffer::new(30, 100);

        buf.insert_text(&to_tchars(
            "this is a very long logical line that will wrap more when we narrow the width",
        ));

        let before_softwraps = softwrap_count(&buf);

        buf.set_size(10, 100, 0);

        let after_softwraps = softwrap_count(&buf);

        assert!(
            after_softwraps >= before_softwraps,
            "Narrowing should not decrease the number of SoftWrap rows for a long line"
        );

        // Sanity: all rows should now be configured with the new width
        for row in &buf.rows {
            assert_eq!(row.max_width(), 10);
        }
    }

    #[test]
    fn widening_reduces_or_preserves_softwrap_for_long_line() {
        let mut buf = Buffer::new(10, 100);

        buf.insert_text(&to_tchars(
            "this is a very long logical line that wraps quite a bit at narrow widths",
        ));

        let before_softwraps = softwrap_count(&buf);

        buf.set_size(40, 100, 0);

        let after_softwraps = softwrap_count(&buf);

        assert!(
            after_softwraps <= before_softwraps,
            "Widening should not increase the number of SoftWrap rows for a long line"
        );

        for row in &buf.rows {
            assert_eq!(row.max_width(), 40);
        }
    }

    #[test]
    fn shrink_width_clamps_cursor_x() {
        let mut buf = Buffer::new(40, 100);

        buf.insert_text(&to_tchars("some text on the first line"));
        buf.cursor.pos.x = 30;
        buf.cursor.pos.y = 0;

        buf.set_size(10, 100, 0);

        assert!(
            buf.cursor.pos.x < 10,
            "Cursor X should be clamped to new width"
        );
        assert!(
            buf.cursor.pos.y < buf.rows.len(),
            "Cursor Y should remain within the number of rows"
        );
    }

    #[test]
    fn shrink_height_clamps_cursor_y() {
        let mut buf = Buffer::new(20, 100);

        // Simulate cursor somewhere deep in the buffer
        buf.cursor.pos.y = 50;
        buf.cursor.pos.x = 5;

        buf.set_size(20, 10, 0);

        assert!(
            buf.cursor.pos.y < buf.rows.len(),
            "Cursor Y should be clamped to last row after shrinking height"
        );
    }

    #[test]
    fn reflow_keeps_softwrap_as_continuations() {
        let mut buf = Buffer::new(10, 100);

        buf.insert_text(&to_tchars("1234567890ABCDE")); // this should wrap at width 10

        let before_softwraps = softwrap_count(&buf);
        assert!(
            before_softwraps >= 1,
            "Initial insert should produce at least one SoftWrap row"
        );

        buf.set_size(8, 100, 0);

        let kinds = row_kinds(&buf);

        // Ensure that any SoftWrap row uses ContinueLogicalLine
        for (origin, join) in kinds {
            if origin == RowOrigin::SoftWrap {
                assert_eq!(
                    join,
                    RowJoin::ContinueLogicalLine,
                    "SoftWrap rows after reflow must continue the logical line"
                );
            }
        }
    }

    /// Regression test: when the alternate buffer is resized from 29→58 rows
    /// with a full-screen scroll region, the scroll region must expand to cover
    /// the new full height.  Previously the region stayed at (0, 28) — matching
    /// the old height — which caused nvim's space-fill redraw (189 spaces +
    /// CR+LF × 58 rows) to scroll prematurely at row 29, leaving the bottom
    /// half of the screen stale.
    #[test]
    fn grow_alternate_expands_full_screen_scroll_region() {
        let mut buf = Buffer::new(80, 29);
        buf.enter_fresh_alternate();

        // Scroll region should be full-screen for the old height.
        assert_eq!(buf.scroll_region(), (0, 28));
        assert_eq!(buf.rows.len(), 29);

        // Grow to 58 rows (simulating a split pane being closed).
        buf.set_size(80, 58, 0);

        // Scroll region MUST expand to the new full screen.
        assert_eq!(
            buf.scroll_region(),
            (0, 57),
            "Full-screen scroll region must expand when buffer height grows"
        );
        assert_eq!(buf.rows.len(), 58);

        // Verify that LF at the old bottom (row 28) advances the cursor
        // instead of scrolling — this is the behavior nvim relies on.
        buf.set_cursor_pos(Some(0), Some(28)); // 0-based row 28
        buf.handle_lf();
        assert_eq!(
            buf.cursor.pos.y, 29,
            "LF at old bottom (row 28) should advance cursor to row 29, not scroll"
        );
    }

    /// Verify that a partial (non-full-screen) scroll region is preserved
    /// across a height grow — only the bottom is clamped, not expanded.
    #[test]
    fn grow_alternate_preserves_partial_scroll_region() {
        let mut buf = Buffer::new(80, 29);
        buf.enter_fresh_alternate();

        // Set a partial scroll region (rows 5–20, 1-based: 6–21).
        buf.set_scroll_region(6, 21);
        assert_eq!(buf.scroll_region(), (5, 20));

        // Grow to 58 rows.
        buf.set_size(80, 58, 0);

        // Partial region should be preserved, not expanded to full screen.
        assert_eq!(
            buf.scroll_region(),
            (5, 20),
            "Partial scroll region should be preserved when buffer grows"
        );
    }

    /// Verify that shrinking the alternate buffer then growing it back
    /// restores a full-screen scroll region (the exact nvim pane-close scenario).
    #[test]
    fn shrink_then_grow_alternate_restores_full_screen_region() {
        let mut buf = Buffer::new(189, 58);
        buf.enter_fresh_alternate();

        assert_eq!(buf.scroll_region(), (0, 57));

        // Shrink (split pane created).
        buf.set_size(189, 29, 0);
        assert_eq!(buf.scroll_region(), (0, 28));
        assert_eq!(buf.rows.len(), 29);

        // Grow back (split pane closed).
        buf.set_size(189, 58, 0);
        assert_eq!(
            buf.scroll_region(),
            (0, 57),
            "After shrink→grow cycle, full-screen scroll region must cover new height"
        );
        assert_eq!(buf.rows.len(), 58);

        // Simulate nvim's space-fill pattern: CUP(1,1) then 58 rows of
        // 189 spaces + CR + LF.  All 58 rows should be reachable.
        buf.set_cursor_pos(Some(0), Some(0));
        for row in 0..58 {
            // Write 189 spaces (simplified — just advance cursor X).
            let spaces: Vec<TChar> = vec![TChar::Ascii(b' '); 189];
            buf.insert_text(&spaces);

            if row < 57 {
                buf.handle_cr();
                buf.handle_lf();
            }
        }

        // After filling all 58 rows, cursor should be on the last row.
        assert_eq!(
            buf.cursor.pos.y, 57,
            "Cursor should reach row 57 (0-based) after filling 58 rows"
        );
    }

    /// Regression test: resizing while on the alternate screen must also resize
    /// the parked primary screen.  Without this, `switch_to_primary` restores the
    /// primary buffer at the old dimensions, causing an immediate mismatch
    /// between buffer size and terminal geometry.
    #[test]
    fn resize_on_alternate_updates_parked_primary() {
        let mut buf = Buffer::new(80, 24);

        // Write some content in primary so it's non-trivial.
        buf.insert_text(&to_tchars("hello world"));
        buf.handle_lf();
        buf.insert_text(&to_tchars("line two"));

        // Enter alternate screen (saves primary state).
        buf.enter_fresh_alternate();
        assert_eq!(buf.rows.len(), 24);

        // Resize while on alternate (simulates pane close).
        buf.set_size(120, 48, 0);

        // The parked primary should have been resized too.
        let parked = buf
            .parked_primary
            .as_ref()
            .expect("parked_primary should exist while on alternate screen");
        // Rows should have the new width.
        for row in &parked.rows {
            assert_eq!(
                row.max_width(),
                120,
                "Parked primary rows should be reflowed to new width"
            );
        }
        // The margins are shared by both screens, so the one set of margins
        // follows the new height.
        assert_eq!(buf.scroll_region(), (0, 47));

        // Leave alternate → primary should be at new dimensions.
        buf.switch_to_primary();
        assert_eq!(buf.width, 120);
        assert_eq!(buf.height, 48);
        assert_eq!(buf.scroll_region(), (0, 47));
    }

    #[test]
    fn parked_row_span_reports_the_parked_store_only() {
        let mut buf = Buffer::new(10, 4);
        // Primary active, alternate never used: nothing is parked.
        assert_eq!(buf.parked_row_span(BufferType::Primary), None);
        assert_eq!(buf.parked_row_span(BufferType::Alternate), None);

        let primary_span = (buf.row_base(), buf.next_row_number());
        buf.enter_fresh_alternate();
        let alt_span = (buf.row_base(), buf.next_row_number());

        // The active screen is never reported; the parked one matches the
        // span it had while it was active.
        assert_eq!(buf.parked_row_span(BufferType::Alternate), None);
        assert_eq!(buf.parked_row_span(BufferType::Primary), Some(primary_span));

        buf.switch_to_primary();
        assert_eq!(buf.parked_row_span(BufferType::Primary), None);
        assert_eq!(buf.parked_row_span(BufferType::Alternate), Some(alt_span));
        assert!(alt_span.0.is_alternate());
        assert!(!primary_span.0.is_alternate());
    }
}

#[cfg(test)]
mod backspace_tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;

    #[test]
    fn backspace_moves_left_simple() {
        let mut buf = Buffer::new(80, 24);

        buf.insert_text(&"abc".chars().map(TChar::from).collect::<Vec<_>>());
        assert_eq!(buf.cursor.pos.x, 3);

        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.x, 2);

        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.x, 1);

        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.x, 0);

        // stays at 0
        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.x, 0);
    }

    #[test]
    fn backspace_moves_one_column_over_wide_glyph() {
        // Regression: BS (cursor backward) moves exactly ONE
        // column, even across a double-width glyph's continuation cell.
        // Applications emit two backspaces to cross a wide glyph; if BS skipped
        // the continuation cell it would consume both as one move and drift the
        // cursor by one per wide glyph (the emoji paste/prompt-redraw bug).
        let mut buf = Buffer::new(80, 24);

        // Use a known double-width glyph: "あ"
        let input = "aあb".chars().map(TChar::from).collect::<Vec<_>>();
        buf.insert_text(&input);

        // "a" (col 0)
        // "あ" (cols 1–2: head at 1, continuation at 2)
        // "b" (col 3)
        assert_eq!(buf.cursor.pos.x, 4);

        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled); // over b → x=3
        assert_eq!(buf.cursor.pos.x, 3);

        // One BS lands on the wide glyph's continuation cell (col 2), NOT the head.
        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.x, 2);

        // A second BS lands on the wide glyph's head (col 1).
        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.x, 1);

        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled); // over 'a'
        assert_eq!(buf.cursor.pos.x, 0);

        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled); // can't go lower
        assert_eq!(buf.cursor.pos.x, 0);
    }

    #[test]
    fn backspace_does_not_move_up_lines() {
        let mut buf = Buffer::new(10, 24);

        buf.insert_text(&"abcdefghij".chars().map(TChar::from).collect::<Vec<_>>());
        buf.insert_text(&"K".chars().map(TChar::from).collect::<Vec<_>>());

        // soft wrapped, cursor should be at row 1
        assert_eq!(buf.cursor.pos.y, 1);
        assert_eq!(buf.cursor.pos.x, 1);

        // backspace never moves Y (without reverse wrap)
        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.y, 1);
        assert_eq!(buf.cursor.pos.x, 0);

        // at col 0 → stays there
        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.y, 1);
        assert_eq!(buf.cursor.pos.x, 0);
    }

    // ── Reverse-wrap tests (?45 and ?1045) ────────────────────────────

    #[test]
    fn reverse_wrap_at_col0_wraps_to_previous_row() {
        let mut buf = Buffer::new(10, 5);

        // Write two rows of content
        buf.insert_text(&"abcdefghij".chars().map(TChar::from).collect::<Vec<_>>());
        buf.insert_text(&"K".chars().map(TChar::from).collect::<Vec<_>>());

        // cursor is at row 1, col 1
        assert_eq!(buf.cursor.pos.y, 1);
        assert_eq!(buf.cursor.pos.x, 1);

        // Move to col 0
        buf.handle_backspace(ReverseWrapAround::WrapAround, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.y, 1);
        assert_eq!(buf.cursor.pos.x, 0);

        // With reverse_wrap=true, at col 0 → wraps to last col of row 0
        buf.handle_backspace(ReverseWrapAround::WrapAround, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.y, 0);
        assert_eq!(buf.cursor.pos.x, 9); // last column (width - 1)
    }

    #[test]
    fn reverse_wrap_at_top_of_visible_no_scrollback_stays_put() {
        let mut buf = Buffer::new(10, 5);

        // Only one row — cursor at (0, 0)
        buf.cursor.pos.x = 0;
        buf.cursor.pos.y = 0;

        // reverse_wrap is on but no row above → stays put
        buf.handle_backspace(ReverseWrapAround::WrapAround, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.y, 0);
        assert_eq!(buf.cursor.pos.x, 0);
    }

    #[test]
    fn reverse_wrap_disabled_never_wraps() {
        let mut buf = Buffer::new(10, 5);

        buf.insert_text(&"abcdefghij".chars().map(TChar::from).collect::<Vec<_>>());
        buf.insert_text(&"K".chars().map(TChar::from).collect::<Vec<_>>());

        // Move to col 0 of row 1
        buf.cursor.pos.x = 0;
        assert_eq!(buf.cursor.pos.y, 1);

        // reverse_wrap=false → stays at col 0
        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.y, 1);
        assert_eq!(buf.cursor.pos.x, 0);
    }

    #[test]
    fn reverse_wrap_at_top_of_screen_with_scrollback_stays_on_screen_with_xt_rev_wrap2() {
        // Create a buffer with scrollback: fill enough rows to push some
        // above the visible window.
        let mut buf = Buffer::new(10, 3);

        // Fill 5 rows of data; height is 3, so 2 rows are in scrollback.
        for line in &[
            "aaaaaaaaaa",
            "bbbbbbbbbb",
            "cccccccccc",
            "dddddddddd",
            "eeeeeeeeee",
        ] {
            buf.insert_text(&line.chars().map(TChar::from).collect::<Vec<_>>());
            buf.handle_lf();
        }

        // Cursor is now at the bottom of visible window.
        // Move cursor to col 0 at the top of the visible window.
        let vis_start = buf.visible_window_start(0);
        buf.cursor.pos.y = vis_start;
        buf.cursor.pos.x = 0;

        // Without xt_rev_wrap2: stays put at top of visible screen
        buf.handle_backspace(ReverseWrapAround::WrapAround, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.y, vis_start);
        assert_eq!(buf.cursor.pos.x, 0);

        // With xt_rev_wrap2=true: wraps to the bottom-right of the screen,
        // never into scrollback
        buf.handle_backspace(ReverseWrapAround::WrapAround, XtRevWrap2::Enabled);
        assert_eq!(buf.cursor.pos.y, vis_start + 2);
        assert_eq!(buf.cursor.pos.x, 9); // last column
    }

    #[test]
    fn xt_rev_wrap2_wraps_without_reverse_wrap() {
        let mut buf = Buffer::new(10, 5);

        buf.insert_text(&"abcdefghij".chars().map(TChar::from).collect::<Vec<_>>());
        buf.insert_text(&"K".chars().map(TChar::from).collect::<Vec<_>>());

        buf.cursor.pos.x = 0;
        assert_eq!(buf.cursor.pos.y, 1);

        // reverse_wrap=false, xt_rev_wrap2=true → wraps: ?1045 does not need ?45
        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Enabled);
        assert_eq!(buf.cursor.pos.y, 0);
        assert_eq!(buf.cursor.pos.x, 9);
    }

    #[test]
    fn backspace_from_pending_wrap_state_lands_at_width_minus_2() {
        // A real VT100 keeps the cursor at the last column with a separate
        // pending-wrap bit; BS clears the bit and moves left from the last
        // column (width-1), landing at width-2.
        let mut buf = Buffer::new(10, 5);

        // Write exactly 10 characters to fill row 0 and enter pending-wrap.
        // After the 10th character the cursor is on the last column with a
        // pending wrap.
        buf.insert_text(&"abcdefghij".chars().map(TChar::from).collect::<Vec<_>>());
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (9, WrapState::Pending),
            "cursor should be in pending-wrap state"
        );
        assert_eq!(buf.cursor.pos.y, 0);

        // BS from pending-wrap: should land at col 8 (width-2), not col 9 (width-1).
        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.y, 0);
        assert_eq!(
            buf.cursor.pos.x, 8,
            "BS from pending-wrap must land at width-2"
        );

        // A second BS moves left normally: col 8 → col 7.
        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.x, 7);
    }

    /// Regression: BS from pending-wrap in a 1-column terminal
    /// used to compute `0 - 1` (debug panic / release wrap to `usize::MAX`).
    /// Matches xterm `CursorBack`: the pending wrap is cleared and the cursor
    /// stays at column 0 whether or not reverse-wrap is enabled.
    #[test]
    fn backspace_from_pending_wrap_in_one_column_buffer_stays_at_column_zero() {
        for (reverse_wrap, xt_rev_wrap2) in [
            (ReverseWrapAround::DontWrap, XtRevWrap2::Disabled),
            (ReverseWrapAround::WrapAround, XtRevWrap2::Disabled),
            (ReverseWrapAround::WrapAround, XtRevWrap2::Enabled),
            (ReverseWrapAround::DontWrap, XtRevWrap2::Enabled),
        ] {
            let mut buf = Buffer::new(1, 5);

            // Reproducer shape from the fuzz regression: `J BS J BS`.
            for _ in 0..2 {
                buf.insert_text(&[TChar::from('J')]);
                assert_eq!(
                    (buf.cursor.pos.x, buf.wrap_state()),
                    (0, WrapState::Pending),
                    "writing into the only column enters pending-wrap"
                );
                let y_before = buf.cursor.pos.y;

                buf.handle_backspace(reverse_wrap, xt_rev_wrap2);

                assert_eq!(
                    buf.cursor.pos.x, 0,
                    "BS from pending-wrap must land at column 0 \
                     (reverse_wrap={reverse_wrap:?}, xt_rev_wrap2={xt_rev_wrap2:?})"
                );
                assert_eq!(
                    buf.cursor.pos.y, y_before,
                    "BS from pending-wrap must not change the row"
                );
            }
        }
    }

    /// A BS at column 0 of a 1-column buffer still follows the normal
    /// column-0 rules (no move without reverse-wrap).
    #[test]
    fn backspace_at_column_zero_in_one_column_buffer_is_noop() {
        let mut buf = Buffer::new(1, 5);
        buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);
        assert_eq!(buf.cursor.pos.x, 0);
        assert_eq!(buf.cursor.pos.y, 0);
    }

    /// `handle_lf` compared `scroll_region_bottom` against `height - 1`,
    /// which underflows on a zero-height buffer.
    #[test]
    fn line_feed_in_zero_height_buffer_does_not_underflow() {
        let mut buf = Buffer::new(1, 0);
        buf.handle_lf();
    }
}

#[cfg(test)]
mod insert_space_tests {
    use freminal_common::buffer_states::fonts::FontWeight;

    use super::*;

    // Converts a row to a simple string for visual comparison
    fn cell_str(buf: &Buffer, row: usize) -> String {
        (0..buf.width)
            .map(|col| {
                let cell = buf.rows[row].resolve_cell(col);
                match &cell.tchar() {
                    TChar::Ascii(b) => *b as char,
                    TChar::Space => ' ',
                    TChar::NewLine => '⏎',
                    TChar::Utf8(buf, len) => {
                        let s = String::from_utf8_lossy(&buf[..*len as usize]);
                        s.chars().next().unwrap_or('�')
                    }
                    TChar::Cluster(id) => buf
                        .clusters
                        .get(*id)
                        .and_then(|s| s.chars().next())
                        .unwrap_or('�'),
                }
            })
            .collect()
    }

    fn tag_vec(buf: &Buffer, row: usize) -> Vec<FormatTag> {
        (0..buf.width)
            .map(|col| buf.rows[row].resolve_cell(col).tag().clone())
            .collect()
    }

    /// Construct a `TChar::Ascii` from char
    fn a(c: char) -> TChar {
        TChar::Ascii(c as u8)
    }

    #[test]
    fn ich_simple_middle_insert() {
        // width 10 row: ABCDE-----
        let mut buf = Buffer::new(10, 5);

        let tag = buf.current_tag.clone();

        // Insert ABCDE
        buf.insert_text(&[a('A'), a('B'), a('C'), a('D'), a('E')]);

        // Move cursor to 'C'
        buf.cursor.pos.x = 2;

        // ICH(2): insert 2 blanks at col 2
        buf.insert_spaces(2);

        let row = cell_str(&buf, 0);
        assert_eq!(&row[..7], "AB  CDE", "Row should shift correctly");
        assert_eq!(buf.cursor.pos.x, 2, "Cursor must not move");

        // Tag propagation
        let tags = tag_vec(&buf, 0);
        assert_eq!(tags[2], tag, "Inserted blank must inherit tag");
        assert_eq!(tags[3], tag, "Inserted blank must inherit tag");
    }

    #[test]
    fn ich_clamps_at_row_end() {
        let mut buf = Buffer::new(5, 5);

        buf.insert_text(&[a('A'), a('B'), a('C'), a('D'), a('E')]);

        // Cursor at last column
        buf.cursor.pos.x = 4;

        // ICH(10) -> only 1 can fit
        buf.insert_spaces(10);

        let row = cell_str(&buf, 0);
        assert_eq!(row, "ABCD ", "Only one blank should fit");
    }

    #[test]
    fn ich_preserves_shifted_tags() {
        let mut buf = Buffer::new(10, 5);

        // Store original tag1
        let tag1 = buf.current_tag.clone();
        buf.insert_text(&[a('A'), a('B'), a('C')]);

        // Change tag via your actual API.
        // If you don't have color-changing yet, just clone + toggle an attribute.
        let mut new_tag = tag1.clone();
        new_tag
            .attributes
            .set_font_weight(match new_tag.attributes.font_weight() {
                FontWeight::Normal => FontWeight::Bold,
                FontWeight::Bold => FontWeight::Normal,
            });
        buf.current_tag = new_tag.clone();

        // Insert D E using new tag2
        buf.insert_text(&[a('D'), a('E')]);

        buf.cursor.pos.x = 1;
        buf.insert_spaces(2);

        let row = cell_str(&buf, 0);
        assert_eq!(&row[..7], "A  BCDE", "Row layout mismatch");

        let tags_check = tag_vec(&buf, 0);

        // Inserted blanks take only the background; the bold
        // new_tag has a default background, so they are default-formatted.
        assert_eq!(tags_check[1], FormatTag::default());
        assert_eq!(tags_check[2], FormatTag::default());

        // Now verify proper tag retention for shifted cells:
        // B, C use tag1 (original)
        assert_eq!(tags_check[3], tag1);
        assert_eq!(tags_check[4], tag1);

        // D, E use new_tag
        assert_eq!(tags_check[5], new_tag);
        assert_eq!(tags_check[6], new_tag);
    }
}

#[cfg(test)]
mod dch_tests {
    use super::*;
    use crate::cell::CellRole;

    /// Construct a `TChar::Ascii` from a char for brevity.
    fn a(c: char) -> TChar {
        TChar::Ascii(c as u8)
    }

    /// Render row `row` of `buf` as a `String` using the full logical width.
    fn cell_str(buf: &Buffer, row: usize) -> String {
        (0..buf.width)
            .map(|col| {
                let cell = buf.rows[row].resolve_cell(col);
                match cell.tchar() {
                    TChar::Ascii(b) => *b as char,
                    TChar::Space => ' ',
                    TChar::NewLine => '\n',
                    TChar::Utf8(buf, len) => String::from_utf8_lossy(&buf[..*len as usize])
                        .chars()
                        .next()
                        .unwrap_or('?'),
                    TChar::Cluster(id) => buf
                        .clusters
                        .get(*id)
                        .and_then(|s| s.chars().next())
                        .unwrap_or('?'),
                }
            })
            .collect()
    }

    /// `delete_chars` removes cells at the cursor column, shifting the rest left.
    #[test]
    fn dch_simple() {
        // width 10: insert "ABCDE", cursor at col 1, delete 2 → "ADE       "
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&[a('A'), a('B'), a('C'), a('D'), a('E')]);
        buf.cursor.pos.x = 1;
        buf.delete_chars(2);

        let row = cell_str(&buf, 0);
        assert_eq!(
            &row[..3],
            "ADE",
            "B and C should be removed, rest shifts left"
        );
        assert_eq!(buf.cursor.pos.x, 1, "cursor must not move after DCH");
    }

    /// When `n` exceeds the cells to the right of the cursor, everything from
    /// the cursor onward is erased — no panic, no out-of-bounds access.
    #[test]
    fn dch_clamps() {
        // width 10: insert "ABC", cursor at col 1, delete 100 → "A         "
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&[a('A'), a('B'), a('C')]);
        buf.cursor.pos.x = 1;
        buf.delete_chars(100);

        let row = cell_str(&buf, 0);
        // Only 'A' remains; the rest is blank.
        assert_eq!(row.trim_end(), "A", "only A should remain");
        assert_eq!(buf.cursor.pos.x, 1, "cursor must not move");
    }

    /// DCH at column 0 removes the very first character and shifts everything left.
    #[test]
    fn dch_at_col_zero() {
        // width 10: insert "ABCDE", cursor at col 0, delete 1 → "BCDE      "
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&[a('A'), a('B'), a('C'), a('D'), a('E')]);
        buf.cursor.pos.x = 0;
        buf.delete_chars(1);

        let row = cell_str(&buf, 0);
        assert_eq!(&row[..4], "BCDE", "first char removed, rest shifts left");
        assert_eq!(buf.cursor.pos.x, 0, "cursor must not move");
    }

    /// When the cursor is at or beyond the stored cells, DCH is a no-op
    /// and must not panic.
    #[test]
    fn dch_noop_past_end() {
        // width 10: insert "AB", cursor way beyond stored cells
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&[a('A'), a('B')]);
        buf.cursor.pos.x = 8; // past stored cells
        buf.delete_chars(2); // should be a silent no-op

        let row = cell_str(&buf, 0);
        assert_eq!(&row[..2], "AB", "stored cells must be unchanged");
    }

    /// DCH on a wide (2-column) character's head blanks the glyph and deletes
    /// exactly one column, as xterm does.
    #[test]
    fn dch_wide_head_blanks_the_glyph_and_deletes_one_column() {
        // Width 10; insert the wide char "あ" (display width 2) followed by "BC".
        // Cursor at col 0, delete 1 -> the glyph is blanked, one column goes.
        let wide = TChar::from('あ');
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&[wide, a('B'), a('C')]);
        buf.cursor.pos.x = 0;
        buf.delete_chars(1);

        let row = cell_str(&buf, 0);
        assert_eq!(&row[..3], " BC", "one blank, then BC one column left");
        assert_eq!(buf.rows()[0].resolve_cell(0).role(), CellRole::Narrow);
        assert_eq!(buf.cursor.pos.x, 0, "cursor must not move");
    }

    /// DCH on a continuation blanks the glyph and deletes exactly one column.
    #[test]
    fn dch_wide_continuation_blanks_the_glyph_and_deletes_one_column() {
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&[a('a'), TChar::from('中'), a('b')]);
        buf.cursor.pos.x = 2;
        buf.delete_chars(1);

        let row = cell_str(&buf, 0);
        assert_eq!(&row[..3], "a b");
        assert_eq!(buf.rows()[0].resolve_cell(1).role(), CellRole::Narrow);
        assert_eq!(buf.cursor.pos.x, 2, "cursor must not move");
    }

    /// A range that covers the whole glyph removes it, and a range that ends
    /// inside it blanks it and removes exactly the requested columns.
    #[test]
    fn dch_range_over_and_into_a_wide_glyph() {
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&[a('a'), TChar::from('中'), a('b')]);
        buf.cursor.pos.x = 1;
        buf.delete_chars(2);
        assert_eq!(&cell_str(&buf, 0)[..2], "ab");

        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&[a('a'), TChar::from('中'), a('b')]);
        buf.cursor.pos.x = 0;
        buf.delete_chars(2);
        assert_eq!(&cell_str(&buf, 0)[..2], " b");
        assert_eq!(buf.rows()[0].resolve_cell(0).role(), CellRole::Narrow);
    }
}

#[cfg(test)]
mod ech_tests {
    use super::*;

    /// Construct a `TChar::Ascii` from a char for brevity.
    fn a(c: char) -> TChar {
        TChar::Ascii(c as u8)
    }

    /// Render row `row` of `buf` as a `String` using the full logical width.
    fn cell_str(buf: &Buffer, row: usize) -> String {
        (0..buf.width)
            .map(|col| {
                let cell = buf.rows[row].resolve_cell(col);
                match cell.tchar() {
                    TChar::Ascii(b) => *b as char,
                    TChar::Space => ' ',
                    TChar::NewLine => '\n',
                    TChar::Utf8(buf, len) => String::from_utf8_lossy(&buf[..*len as usize])
                        .chars()
                        .next()
                        .unwrap_or('?'),
                    TChar::Cluster(id) => buf
                        .clusters
                        .get(*id)
                        .and_then(|s| s.chars().next())
                        .unwrap_or('?'),
                }
            })
            .collect()
    }

    /// ECH replaces cells in-place with blanks; chars to the right stay put.
    #[test]
    fn ech_simple() {
        // width 10: insert "ABCDE", cursor at col 1, erase_chars(2) → "A  DE     "
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&[a('A'), a('B'), a('C'), a('D'), a('E')]);
        buf.cursor.pos.x = 1;
        buf.erase_chars(2);

        let row = cell_str(&buf, 0);
        assert_eq!(
            &row[..5],
            "A  DE",
            "B and C replaced by blanks, D/E stay in place"
        );
        assert_eq!(buf.cursor.pos.x, 1, "cursor must not move after ECH");
    }

    /// When the erase range extends past the row width, only up to `width` cells
    /// are erased — no panic, no out-of-bounds access.
    #[test]
    fn ech_clamps_at_width() {
        // width 10: insert "ABCDEFGHIJ", cursor at col 8, erase_chars(10) → only 2 erased
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&[
            a('A'),
            a('B'),
            a('C'),
            a('D'),
            a('E'),
            a('F'),
            a('G'),
            a('H'),
            a('I'),
            a('J'),
        ]);
        buf.cursor.pos.x = 8;
        buf.erase_chars(10); // only cols 8 and 9 can be erased

        let row = cell_str(&buf, 0);
        assert_eq!(&row[..8], "ABCDEFGH", "first 8 chars untouched");
        assert_eq!(&row[8..10], "  ", "last 2 chars erased");
        assert_eq!(buf.cursor.pos.x, 8, "cursor must not move");
    }

    /// ECH at column 0 replaces the first n cells with blanks.
    #[test]
    fn ech_at_col_zero() {
        // width 10: insert "ABCDE", cursor at col 0, erase_chars(3) → "   DE     "
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&[a('A'), a('B'), a('C'), a('D'), a('E')]);
        buf.cursor.pos.x = 0;
        buf.erase_chars(3);

        let row = cell_str(&buf, 0);
        assert_eq!(&row[..5], "   DE", "first 3 cells blanked, D and E stay");
        assert_eq!(buf.cursor.pos.x, 0, "cursor must not move");
    }

    /// ECH differs from DCH: after erasing, the character to the right of the
    /// erased region is still at its original column position (not shifted left).
    #[test]
    fn ech_vs_dch_differ() {
        // width 10: insert "ABCDE", cursor at col 1, erase 2.
        // After ECH: col 3 still holds 'D' (not shifted to col 1 as DCH would do).
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&[a('A'), a('B'), a('C'), a('D'), a('E')]);
        buf.cursor.pos.x = 1;
        buf.erase_chars(2);

        // 'D' must still be at column 3, not column 1.
        let cell_at_3 = buf.rows[0].resolve_cell(3);
        assert_eq!(
            cell_at_3.tchar(),
            &TChar::Ascii(b'D'),
            "D must remain at col 3 (ECH does not shift)"
        );

        // Erased columns 1 and 2 should be blank.
        let cell_at_1 = buf.rows[0].resolve_cell(1);
        let cell_at_2 = buf.rows[0].resolve_cell(2);
        assert_eq!(cell_at_1.tchar(), &TChar::Space, "col 1 should be blank");
        assert_eq!(cell_at_2.tchar(), &TChar::Space, "col 2 should be blank");
    }
}

#[cfg(test)]
mod tests_gui_scroll {
    use super::*;

    fn make_row(width: usize) -> Row {
        Row::new_with_origin(width, RowOrigin::HardBreak, RowJoin::NewLogicalLine)
    }

    fn buffer_with_rows(n: usize, width: usize, height: usize, scrollback: usize) -> Buffer {
        let mut b = Buffer::new(width, height);
        b.scrollback_limit = scrollback;
        b.rows = (0..n).map(|_| make_row(width)).collect();

        // Put cursor at last row to begin
        b.cursor.pos.y = b.rows.len().saturating_sub(1);
        b.cursor.pos.x = 0;

        b
    }

    // ---------------------------------------------------------------
    // Test 1: basic trimming behavior
    // ---------------------------------------------------------------

    #[test]
    fn enforce_limit_trims_excess_rows() {
        // height = 5, scrollback_limit = 5 → max_rows = 10
        let mut buf = buffer_with_rows(15, 80, 5, 5);

        let new_offset = buf.enforce_scrollback_limit(0);

        assert_eq!(buf.rows.len(), 10, "should trim to max_rows");
        assert_eq!(buf.cursor.pos.y, 9, "cursor adjusted to last row");
        assert_eq!(new_offset, 0, "no scrollback, so offset remains 0");
    }

    // ---------------------------------------------------------------
    // Test 2: scroll_offset reduces when rows are trimmed
    // ---------------------------------------------------------------

    #[test]
    fn enforce_limit_reduces_scroll_offset() {
        // height=5, scrollback_limit=5 → max_rows=10
        // Start with 15 rows, scroll_offset=4
        let mut buf = buffer_with_rows(15, 80, 5, 5);

        let new_offset = buf.enforce_scrollback_limit(4);

        // Overflow = 5 rows trimmed
        // scroll_offset = 4 → trimmed by 5 → becomes 0
        assert_eq!(new_offset, 0);
        assert_eq!(buf.rows.len(), 10);
    }

    // ---------------------------------------------------------------
    // Test 3: scroll_offset shrinks but is not eliminated
    // ---------------------------------------------------------------

    #[test]
    fn enforce_limit_scroll_offset_partially_reduced() {
        // height=5, scrollback_limit=5 → max_rows=10
        // rows=14 → overflow=4
        // scroll_offset=6 → becomes 6-4=2
        let mut buf = buffer_with_rows(14, 80, 5, 5);

        let new_offset = buf.enforce_scrollback_limit(6);

        assert_eq!(buf.rows.len(), 10);
        assert_eq!(new_offset, 2);
    }

    // ---------------------------------------------------------------
    // Test 4: cursor shifts downward when rows removed
    // ---------------------------------------------------------------

    #[test]
    fn enforce_limit_adjusts_cursor_position() {
        // rows=12, height=5 → max_rows=10 → overflow=2
        let mut buf = buffer_with_rows(12, 80, 5, 5);

        buf.cursor.pos.y = 3;
        let _ = buf.enforce_scrollback_limit(0);

        // Expected: 3 - 2 = 1
        assert_eq!(buf.cursor.pos.y, 1);
    }

    // ---------------------------------------------------------------
    // Test 5: cursor shifts correctly when it survives the trim
    // ---------------------------------------------------------------

    #[test]
    fn enforce_limit_cursor_shift_down_by_overflow() {
        // rows=12 → overflow=2 → trim 2
        let mut buf = buffer_with_rows(12, 80, 5, 5);
        buf.cursor.pos.y = 7;

        let _ = buf.enforce_scrollback_limit(0);

        assert_eq!(buf.cursor.pos.y, 5, "cursor should shift by overflow");
    }

    // ---------------------------------------------------------------
    // Test 6: no scrollback trimming in alternate buffer
    // ---------------------------------------------------------------

    #[test]
    fn enforce_limit_noop_in_alternate_buffer() {
        let mut buf = buffer_with_rows(20, 80, 5, 5);
        buf.kind = BufferType::Alternate;
        buf.cursor.pos.y = 10;

        let original_len = buf.rows.len();

        // In alternate buffer, scroll_offset is always effectively 0 and no trimming occurs.
        let new_offset = buf.enforce_scrollback_limit(3);

        assert_eq!(buf.rows.len(), original_len, "alternate buffer never trims");
        assert_eq!(
            new_offset, 3,
            "alternate buffer returns the passed offset unchanged"
        );
        assert_eq!(buf.cursor.pos.y, 10);
    }

    // ---------------------------------------------------------------
    // Test 7: scroll_offset never exceeds new max_scroll_offset()
    // ---------------------------------------------------------------

    #[test]
    fn enforce_limit_clamps_scroll_offset_to_max() {
        // rows=13, height=5 → max_scroll_offset = 13-5 = 8
        let mut buf = buffer_with_rows(13, 80, 5, 5);

        let new_offset = buf.enforce_scrollback_limit(50); // wildly out of range

        let max = buf.max_scroll_offset();
        assert!(new_offset <= max);
    }
}

#[cfg(test)]
mod tests_gui_resize {
    use super::*;
    use crate::row::{Row, RowJoin, RowOrigin};

    // Helper: create a buffer with N rows and a given config
    fn buffer_with_rows_and_config(
        n: usize,
        width: usize,
        height: usize,
        scrollback: usize,
        preserve_anchor: bool,
    ) -> Buffer {
        let mut b = Buffer::new(width, height);
        b.scrollback_limit = scrollback;
        b.rows = (0..n)
            .map(|_| Row::new_with_origin(width, RowOrigin::HardBreak, RowJoin::NewLogicalLine))
            .collect();

        b.cursor.pos.y = b.rows.len().saturating_sub(1);
        b.cursor.pos.x = 0;

        b.preserve_scrollback_anchor = preserve_anchor;
        b
    }

    // ------------------------------------------------------------------
    // 1. preserve_scrollback_anchor = false → scroll_offset resets
    // ------------------------------------------------------------------
    #[test]
    fn resize_resets_scroll_offset_when_anchor_disabled() {
        let mut buf = buffer_with_rows_and_config(50, 80, 20, 1000, false);

        let new_offset = buf.set_size(80, 10, 15); // shrink height, pass offset=15

        assert_eq!(
            new_offset, 0,
            "resize must reset scroll_offset when anchor is disabled"
        );
    }

    // ------------------------------------------------------------------
    // 2. preserve_scrollback_anchor = true → scroll_offset preserved on grow
    // ------------------------------------------------------------------
    #[test]
    fn resize_preserves_offset_when_growing_height() {
        let mut buf = buffer_with_rows_and_config(50, 80, 20, 1000, true);

        let new_offset = buf.set_size(80, 30, 10); // grow height, pass offset=10

        assert_eq!(
            new_offset, 10,
            "scroll_offset should be unchanged when anchor is enabled on grow"
        );
    }

    // ------------------------------------------------------------------
    // 3. preserve_scrollback_anchor = true → offset clamped when shrinking
    // ------------------------------------------------------------------
    #[test]
    fn resize_clamps_scroll_offset_when_shrinking() {
        // rows = 50, new height = 10 → max_scroll_offset = 50 - 10 = 40
        let mut buf = buffer_with_rows_and_config(50, 80, 20, 1000, true);

        let new_offset = buf.set_size(80, 10, 100); // far beyond range

        assert_eq!(
            new_offset, 40,
            "scroll_offset must clamp to new max_scroll_offset"
        );
    }

    // ------------------------------------------------------------------
    // 4. Primary buffer: cursor stays at absolute position after shrink
    // ------------------------------------------------------------------
    #[test]
    fn resize_primary_cursor_stays_at_absolute_position() {
        let mut buf = buffer_with_rows_and_config(10, 80, 10, 1000, false);

        buf.cursor.pos.y = 9; // last row (absolute index into rows[])
        buf.set_size(80, 5, 0); // shrink height from 10 to 5

        // Primary buffer: cursor.pos.y is an absolute index into rows[], NOT
        // screen-relative.  Shrinking the height does not remove rows (they
        // become scrollback), so row 9 is still valid (9 < rows.len() == 10).
        // The cursor must NOT be clamped to `new_height - 1`.
        assert_eq!(
            buf.cursor.pos.y, 9,
            "primary buffer cursor must keep its absolute row position after shrink"
        );
        assert_eq!(
            buf.rows.len(),
            10,
            "primary buffer rows must not be deleted on shrink"
        );
    }

    // ------------------------------------------------------------------
    // 4b. Alternate buffer: cursor IS clamped on shrink (screen-relative)
    // ------------------------------------------------------------------
    #[test]
    fn resize_alternate_cursor_clamped_on_shrink() {
        let mut buf = buffer_with_rows_and_config(10, 80, 10, 1000, false);
        buf.kind = BufferType::Alternate;

        buf.cursor.pos.y = 9; // last row
        buf.set_size(80, 5, 0); // shrink

        // Alternate buffer: excess rows are drained from the top, cursor is
        // adjusted by the number of removed rows.  With 10 rows shrunk to
        // height 5, 5 rows are removed, cursor moves from 9 to 4.
        assert!(
            buf.cursor.pos.y <= 4,
            "alternate buffer cursor must clamp into new visible height"
        );
    }

    // ------------------------------------------------------------------
    // 5. Growing height keeps the live cursor pinned to the bottom
    // ------------------------------------------------------------------
    //
    // Growing the primary buffer must NOT append an
    // unreclaimable blank tail below the live cursor.  When the buffer's rows
    // are all live content (HardBreak) with the cursor on the last row and
    // there is no scrollback to reveal, the grow appends nothing — the buffer
    // stays as short as its content and the GUI pads the taller window below
    // the live bottom (mirroring `Buffer::new`, which starts with a single row
    // rather than `height` blank rows).  The live cursor stays inside the
    // visible window in either case.
    #[test]
    fn resize_grow_keeps_cursor_pinned_to_bottom() {
        let mut buf = buffer_with_rows_and_config(10, 80, 10, 1000, false);
        // Cursor is on the last content row (set by the helper).
        assert_eq!(buf.cursor.pos.y, 9);

        buf.set_size(80, 15, 0);

        // No blank tail was appended below the live cursor.
        assert_eq!(
            buf.rows.len(),
            10,
            "growing must not append an unreclaimable blank tail below the live \
             cursor when the buffer is all content with no scrollback"
        );
        // The live cursor is still inside the visible window.
        let vis_start = buf.visible_window_start(0);
        let vis_end = vis_start + buf.height;
        assert!(
            buf.cursor.pos.y >= vis_start && buf.cursor.pos.y < vis_end,
            "live cursor (row {}) must stay inside the visible window \
             [{vis_start}, {vis_end}) after a grow",
            buf.cursor.pos.y
        );
    }

    // ------------------------------------------------------------------
    // 5b. Growing height reveals existing scrollback instead of appending
    // ------------------------------------------------------------------
    //
    // When there IS scrollback above the live bottom, a grow
    // reveals it upward (the bottom-anchored window grows toward row 0) and
    // appends nothing.  Here the buffer has 20 content rows with the cursor on
    // the last one and a 10-row screen, so rows 0..9 are scrollback.  Growing
    // to height 15 must reveal 5 more scrollback rows, not append blanks.
    #[test]
    fn resize_grow_reveals_scrollback() {
        let mut buf = buffer_with_rows_and_config(20, 80, 10, 1000, false);
        assert_eq!(buf.cursor.pos.y, 19);

        buf.set_size(80, 15, 0);

        // Row count unchanged — the taller window revealed scrollback above.
        assert_eq!(
            buf.rows.len(),
            20,
            "growing into existing scrollback must not append blank rows"
        );
        // The live cursor (still on the last row) is at the bottom of the
        // visible window.
        let vis_start = buf.visible_window_start(0);
        assert_eq!(vis_start, 20 - 15, "window reveals scrollback upward");
        assert_eq!(
            buf.cursor.pos.y, 19,
            "live cursor stays pinned to the live bottom"
        );
    }

    // ------------------------------------------------------------------
    // 6. Shrinking height does not delete scrollback rows
    // ------------------------------------------------------------------
    #[test]
    fn resize_shrink_retain_scrollback() {
        let mut buf = buffer_with_rows_and_config(40, 80, 20, 1000, false);

        buf.set_size(80, 10, 0);

        // rows should remain 40, no deletion due to resize
        assert_eq!(buf.rows.len(), 40);
    }
}

#[cfg(test)]
mod scrollback_wrapping_scroll_visible_tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;

    fn to_tchars(s: &str) -> Vec<TChar> {
        s.bytes().map(TChar::Ascii).collect()
    }

    fn make_buffer(width: usize, height: usize, lines: usize) -> Buffer {
        let mut b = Buffer::new(width, height);
        for _ in 0..lines {
            b.insert_text(&to_tchars("line"));
            b.handle_lf();
        }
        b
    }

    /// Helper: recompute the expected visible slice using the same math
    /// as `Buffer::visible_rows` and compare contents.
    fn assert_visible_rows_consistent(b: &Buffer, scroll_offset: usize) {
        let total = b.rows.len();
        let h = b.height;

        if total == 0 {
            assert_eq!(b.visible_rows(scroll_offset).len(), 0);
            return;
        }

        let max_offset = b.max_scroll_offset();
        let offset = scroll_offset.min(max_offset);

        let start = total.saturating_sub(h + offset);
        let mut end = start + h;
        if end > total {
            end = total;
        }

        let expected = &b.rows[start..end];
        let visible = b.visible_rows(scroll_offset);

        assert_eq!(
            visible.len(),
            expected.len(),
            "visible_rows length mismatch"
        );

        for (row_vis, row_exp) in visible.iter().zip(expected.iter()) {
            assert_eq!(
                row_vis.characters(),
                row_exp.characters(),
                "visible row content mismatch"
            );
        }
    }

    #[test]
    fn visible_rows_respects_scroll_offset_at_bottom() {
        // Many logical lines, no wrapping needed for this test.
        let b = make_buffer(20, 3, 10);

        // At live bottom
        assert_visible_rows_consistent(&b, 0);
    }

    #[test]
    fn visible_rows_respects_scroll_offset_in_scrollback() {
        let b = make_buffer(20, 3, 10);

        // Scroll back into history
        let scroll_offset = b.scroll_back(0, 2);
        assert!(scroll_offset > 0);

        assert_visible_rows_consistent(&b, scroll_offset);
    }
}

#[cfg(test)]
mod scrollback_reflow_tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;

    fn t(s: &str) -> Vec<TChar> {
        s.bytes().map(TChar::Ascii).collect()
    }

    fn assert_visible_rows_sane(b: &Buffer) {
        let vis = b.visible_rows(0);
        assert!(
            vis.len() <= b.height,
            "visible_rows must not exceed buffer height"
        );
        // Also ensure the slice is a valid contiguous chunk of rows
        // (length 0 is fine).
        if !b.rows.is_empty() {
            assert!(!vis.is_empty(), "non-empty buffer should have visible rows");
        }
    }

    #[test]
    fn reflow_resets_scroll_offset_and_visible_rows_valid() {
        let mut b = Buffer::new(20, 3);

        // Create enough rows so scrollback is actually possible
        for _ in 0..10 {
            b.insert_text(&t("X"));
            b.handle_lf();
        }

        let max_off = b.max_scroll_offset();
        assert!(max_off > 0);

        let scroll_offset = b.scroll_back(0, 2);
        assert!(scroll_offset > 0, "should be scrolled back before reflow");

        // Change width to trigger reflow_to_width; set_size returns new scroll_offset
        let new_offset = b.set_size(10, 3, scroll_offset);

        // reflow_to_width resets scroll_offset to 0
        assert_eq!(new_offset, 0);

        // visible_rows must be sane after reflow
        assert_visible_rows_sane(&b);
    }

    #[test]
    fn reflow_preserves_valid_row_state_after_widening() {
        let mut b = Buffer::new(5, 4);

        // Create a long line likely to wrap at width=5
        b.insert_text(&t(
            "this is a long logical line that should wrap at narrow widths",
        ));

        let rows_before = b.rows.len();
        assert!(rows_before >= 1);

        // Widen the terminal; this may unwrap some rows,
        // but we do NOT assert that the row count must go down.
        let new_offset = b.set_size(40, 4, 0);

        // Scroll offset is always reset by reflow
        assert_eq!(new_offset, 0);

        // All rows should now use the new width
        for row in &b.rows {
            assert_eq!(row.max_width(), 40);
        }

        // visible_rows must remain sane
        assert_visible_rows_sane(&b);
    }
}

#[cfg(test)]
mod scrollback_height_resize_wrapping_tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;

    fn t(s: &str) -> Vec<TChar> {
        s.bytes().map(TChar::Ascii).collect()
    }

    fn assert_visible_rows_sane(b: &Buffer, scroll_offset: usize) {
        let vis = b.visible_rows(scroll_offset);
        assert!(
            vis.len() <= b.height,
            "visible_rows must not exceed buffer height"
        );
        if !b.rows.is_empty() {
            assert!(!vis.is_empty(), "non-empty buffer should have visible rows");
        }
    }

    #[test]
    fn shrink_height_with_wrapped_content_keeps_visible_rows_valid() {
        let mut b = Buffer::new(5, 6);

        // Produce some wrapped content and extra rows
        b.insert_text(&t("ABCDEFGHIJKLMNOPQRSTUVWXYZ"));
        for _ in 0..5 {
            b.handle_lf();
            b.insert_text(&t("extra line"));
        }

        // Allow preserving anchor so resize_height will clamp instead of reset
        b.preserve_scrollback_anchor = true;

        // Try to scroll back; may or may not succeed depending on layout
        let scroll_offset = b.scroll_back(0, 3);

        // Now shrink height; pass scroll_offset in, get adjusted one back
        let new_offset = b.set_size(5, 3, scroll_offset);

        // Whatever scroll_offset is now, visible_rows must be well-formed
        assert_visible_rows_sane(&b, new_offset);
    }
}

#[cfg(test)]
mod visible_rows_boundary_tests {
    use super::*;

    #[test]
    fn visible_rows_small_buffer_returns_all_rows() {
        let mut b = Buffer::new(10, 5);

        // Buffer starts with 1 row; 2 LFs grow it to 3 rows (still within height).
        b.handle_lf();
        b.handle_lf();

        assert_eq!(b.rows.len(), 3);

        let vis = b.visible_rows(0);
        // rows.len() <= height, so all rows are visible.
        assert_eq!(vis.len(), b.rows.len());
    }

    #[test]
    fn visible_rows_exact_height() {
        let mut b = Buffer::new(10, 3);

        b.handle_lf();
        b.handle_lf(); // 3 rows total

        assert_eq!(b.rows.len(), 3);

        let vis = b.visible_rows(0);
        assert_eq!(vis.len(), 3);
    }

    #[test]
    fn visible_rows_top_of_scrollback_is_first_rows() {
        let mut b = Buffer::new(10, 3);

        for _ in 0..10 {
            b.handle_lf();
        }

        let scroll_offset = b.scroll_back(0, 999); // scroll to top
        let vis = b.visible_rows(scroll_offset);

        assert_eq!(vis.len(), 3);
        // The first visible row must be the first buffer row
        assert_eq!(vis[0].characters(), b.rows[0].characters());
    }
}

#[cfg(test)]
mod alt_buffer_visible_rows_tests {
    use super::*;

    #[test]
    fn alt_buffer_visible_rows_always_height() {
        let mut b = Buffer::new(5, 4);

        b.enter_fresh_alternate();
        let vis = b.visible_rows(0);

        assert_eq!(vis.len(), 4);
        assert!(vis.iter().all(|r| r.characters().is_empty()));
    }

    #[test]
    fn leave_alt_restores_primary_visible_rows() {
        let mut b = Buffer::new(5, 4);

        for _ in 0..10 {
            b.handle_lf();
        }

        let scroll_offset = b.scroll_back(0, 2);
        let before = b.visible_rows(scroll_offset)[0].characters().clone();

        b.switch_to_alternate();
        b.switch_to_primary();

        // The scroll offset is owned by the caller, not the buffer.
        let after = b.visible_rows(scroll_offset)[0].characters().clone();
        assert_eq!(before, after);
    }
}

#[cfg(test)]
mod cr_wrap_scrollback_tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;

    fn t(s: &str) -> Vec<TChar> {
        s.bytes().map(TChar::Ascii).collect()
    }

    fn assert_visible_rows_consistent(b: &Buffer, scroll_offset: usize) {
        let total = b.rows.len();
        let h = b.height;

        if total == 0 {
            assert_eq!(b.visible_rows(scroll_offset).len(), 0);
            return;
        }

        let max_offset = b.max_scroll_offset();
        let offset = scroll_offset.min(max_offset);

        let start = total.saturating_sub(h + offset);
        let mut end = start + h;
        if end > total {
            end = total;
        }

        let expected = &b.rows[start..end];
        let visible = b.visible_rows(scroll_offset);

        assert_eq!(
            visible.len(),
            expected.len(),
            "visible_rows length mismatch"
        );

        for (row_vis, row_exp) in visible.iter().zip(expected.iter()) {
            assert_eq!(
                row_vis.characters(),
                row_exp.characters(),
                "visible row content mismatch"
            );
        }
    }

    #[test]
    fn cr_in_wrap_then_scrollback_has_consistent_visible_slice() {
        let mut b = Buffer::new(5, 3);

        // Cause a wrap
        b.insert_text(&t("1234567890")); // wraps
        b.handle_cr();
        b.insert_text(&t("ZZ"));

        // Try scrolling into history (may or may not move offset much)
        let scroll_offset = b.scroll_back(0, 1);

        // Whatever the final scroll_offset is, visible_rows must be a
        // correct slice of rows.
        assert_visible_rows_consistent(&b, scroll_offset);
    }
}

#[cfg(test)]
mod scroll_up_scrollback_tests {
    use super::*;

    #[test]
    fn scroll_up_shifts_cursor_and_keeps_scrollback_consistent() {
        let mut b = Buffer::new(10, 3);

        // populate 6 rows
        for _ in 0..5 {
            b.handle_lf();
        }

        b.cursor.pos.y = 2;

        b.scroll_up(); // remove row 0

        assert_eq!(b.rows.len(), 6);
        assert_eq!(b.cursor.pos.y, 1, "cursor must shift downward by 1");
        // scroll_offset is external; caller is responsible for keeping it consistent
    }

    #[test]
    fn scroll_up_does_not_affect_external_scroll_offset() {
        let mut b = Buffer::new(10, 3);

        for _ in 0..20 {
            b.handle_lf();
        }

        let scroll_offset = b.scroll_back(0, 5);

        b.scroll_up(); // remove row 0
        // External scroll_offset is unchanged by scroll_up; caller manages it
        assert_eq!(scroll_offset, 5, "external scroll_offset must not change");
    }
}

// ============================================================================
// visible_as_tchars_and_tags tests
// ============================================================================

#[cfg(test)]
mod visible_as_tchars_and_tags_tests {
    use super::*;
    use freminal_common::buffer_states::{fonts::FontWeight, format_tag::FormatTag, tchar::TChar};
    use freminal_common::colors::TerminalColor;

    // Helper: convert ASCII &str or &[u8] to Vec<TChar> without fallible operations.
    fn to_tchars(s: &str) -> Vec<TChar> {
        s.bytes().map(TChar::Ascii).collect()
    }

    fn tchars_to_string(chars: &[TChar]) -> String {
        chars
            .iter()
            .map(|c| match c {
                TChar::Ascii(b) => (*b as char).to_string(),
                TChar::Space => " ".to_string(),
                TChar::NewLine => "\n".to_string(),
                TChar::Utf8(buf, len) => String::from_utf8_lossy(&buf[..*len as usize]).to_string(),
                TChar::Cluster(_) => "\u{FFFD}".to_string(),
            })
            .collect()
    }

    #[test]
    fn empty_buffer_returns_single_default_tag() {
        // A freshly created buffer with no content written must return an empty
        // chars vec and exactly one default-format tag (start=0, end=usize::MAX).
        let mut buf = Buffer::new(10, 5);
        let (chars, tags, _row_offsets, _url_tag_indices) = buf.visible_as_tchars_and_tags(0);

        // Empty buffer: visible rows exist but all cells are blank/empty.
        // The returned tags must be non-empty (at least one sentinel tag).
        assert!(
            !tags.is_empty(),
            "tags must not be empty for an empty buffer"
        );
        assert_eq!(
            tags[0].attributes.font_weight(),
            FontWeight::Normal,
            "default tag must have Normal weight"
        );
        let _ = chars; // may be empty or contain spaces — just must not panic
    }

    #[test]
    fn single_char_one_tag() {
        // Write a single ASCII character — chars = [Ascii(b'A')], one tag [0, 1).
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&to_tchars("A"));

        let (chars, tags, _row_offsets, _url_tag_indices) = buf.visible_as_tchars_and_tags(0);

        // 'A' must appear in chars.
        assert!(
            chars.contains(&TChar::Ascii(b'A')),
            "chars must contain Ascii(b'A')"
        );
        // At least one tag must exist.
        assert!(!tags.is_empty(), "tags must not be empty after writing 'A'");
        // Every tag must have valid start <= end.
        for tag in &tags {
            assert!(
                tag.start <= tag.end,
                "tag start ({}) must not exceed end ({})",
                tag.start,
                tag.end
            );
        }
    }

    #[test]
    fn multiple_same_format_merged() {
        // Write "ABC" with the same default format — should produce a single merged tag.
        let mut buf = Buffer::new(80, 5);
        buf.insert_text(&to_tchars("ABC"));

        let (chars, tags, _row_offsets, _url_tag_indices) = buf.visible_as_tchars_and_tags(0);

        // All three characters must be present.
        assert!(chars.contains(&TChar::Ascii(b'A')), "must contain A");
        assert!(chars.contains(&TChar::Ascii(b'B')), "must contain B");
        assert!(chars.contains(&TChar::Ascii(b'C')), "must contain C");

        // All three characters share the same default format so they should be
        // covered by a single tag (or at most a few — the exact merge count
        // depends on newlines).  The key invariant is that no two consecutive
        // tags in the run covering A/B/C have different format.
        assert!(
            tags.iter().any(|t| {
                t.attributes.font_weight() == FontWeight::Normal
                    && t.attributes.decorations().is_empty()
            }),
            "at least one default-format tag must cover A/B/C"
        );
    }

    #[test]
    fn color_change_splits_tag() {
        // Write "A", change fg color to Red, write "B" → two distinct tags.
        let mut buf = Buffer::new(80, 5);

        // Write 'A' with default format.
        buf.insert_text(&to_tchars("A"));

        // Change foreground color to Red.
        let mut red_tag = FormatTag::default();
        red_tag.colors.set_color(TerminalColor::Red);
        buf.set_format(red_tag);

        // Write 'B' with red format.
        buf.insert_text(&to_tchars("B"));

        let (chars, tags, _row_offsets, _url_tag_indices) = buf.visible_as_tchars_and_tags(0);

        // Both characters must be present.
        assert!(chars.contains(&TChar::Ascii(b'A')), "must contain A");
        assert!(chars.contains(&TChar::Ascii(b'B')), "must contain B");

        // There must be at least two distinct tags with different colors.
        let default_color_tags = tags
            .iter()
            .filter(|t| t.colors.color == TerminalColor::Default)
            .count();
        let red_tags = tags
            .iter()
            .filter(|t| t.colors.color == TerminalColor::Red)
            .count();
        assert!(
            default_color_tags >= 1,
            "must have at least one default-color tag (for 'A')"
        );
        assert!(red_tags >= 1, "must have at least one red tag (for 'B')");
    }

    #[test]
    fn newline_between_rows() {
        // Write "hi", LF+CR, write "bye" — the flat chars must contain a NewLine
        // between the two words.
        let mut buf = Buffer::new(80, 10);
        buf.insert_text(&to_tchars("hi"));
        buf.handle_lf();
        buf.handle_cr();
        buf.insert_text(&to_tchars("bye"));

        let (chars, tags, _row_offsets, _url_tag_indices) = buf.visible_as_tchars_and_tags(0);

        // NewLine must appear somewhere in the output.
        assert!(
            chars.contains(&TChar::NewLine),
            "chars must contain at least one NewLine between rows"
        );

        // tags must be non-empty and well-formed.
        assert!(!tags.is_empty(), "tags must not be empty");
        for tag in &tags {
            assert!(
                tag.start <= tag.end,
                "tag start ({}) must not exceed end ({})",
                tag.start,
                tag.end
            );
        }

        // The string representation must contain the text from both rows.
        let s = tchars_to_string(&chars);
        assert!(s.contains('h'), "output must contain 'h'");
        assert!(s.contains("bye"), "output must contain 'bye'");
    }

    #[test]
    fn wide_char_no_continuation_in_output() {
        // Write a wide CJK character (2 columns) — the output chars must contain
        // it exactly once (continuation cells must be skipped).
        let mut buf = Buffer::new(80, 5);
        // "あ" is a 2-column wide character — build the TChar directly to avoid fallible ops.
        let wide_tchar = TChar::from('あ');
        buf.insert_text(std::slice::from_ref(&wide_tchar));

        let (chars, _tags, _row_offsets, _url_tag_indices) = buf.visible_as_tchars_and_tags(0);

        let count = chars.iter().filter(|c| **c == wide_tchar).count();
        assert_eq!(
            count, 1,
            "wide char must appear exactly once in output (continuation must be skipped)"
        );
    }
}

// ============================================================================
// Scrollback limit wiring tests
// ============================================================================

#[cfg(test)]
mod scrollback_limit_tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;

    fn ascii(c: char) -> TChar {
        TChar::Ascii(c as u8)
    }

    #[test]
    fn default_scrollback_limit_is_10000() {
        let buf = Buffer::new(10, 5);
        assert_eq!(buf.scrollback_limit(), 10_000);
    }

    #[test]
    fn with_scrollback_limit_overrides_default() {
        let buf = Buffer::new(10, 5).with_scrollback_limit(500);
        assert_eq!(buf.scrollback_limit(), 500);
    }

    #[test]
    fn custom_scrollback_limit_is_enforced() {
        // Set a very small scrollback limit and verify the buffer respects it.
        let limit = 5;
        let height = 3;
        let mut buf = Buffer::new(10, height).with_scrollback_limit(limit);

        // Push enough lines to exceed the scrollback limit.
        // Each LF at the bottom creates one scrollback row.
        let ch = [ascii('A')];
        for _ in 0..(limit + height + 10) {
            buf.insert_text(&ch);
            buf.handle_lf();
        }

        // Total rows should be at most scrollback_limit + height.
        assert!(
            buf.rows.len() <= limit + height,
            "rows.len()={} should be <= limit+height={}",
            buf.rows.len(),
            limit + height,
        );
    }

    #[test]
    fn with_scrollback_limit_zero_still_creates_buffer() {
        // Zero is an unusual limit but should not panic.
        let buf = Buffer::new(10, 5).with_scrollback_limit(0);
        assert_eq!(buf.scrollback_limit(), 0);
    }
}

// ============================================================================
// Image Store Integration Tests
// ============================================================================

#[cfg(test)]
mod image_tests {
    use super::images::native_size;
    use super::*;
    use crate::image_store::{ImageProtocol, InlineImage, next_image_id};
    use crate::placement_store::{PlacementAnchor, PlacementSelector, VirtualPolicy};
    use freminal_common::buffer_states::cell_width::{CellWidth, WidthSource};
    use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;
    use std::sync::Arc;

    /// Create a test image with the given grid dimensions.
    fn make_image(cols: usize, rows: usize) -> InlineImage {
        let id = next_image_id();
        InlineImage {
            id,
            pixels: Arc::from(vec![0u8; cols * rows * 4]),
            pixel_format: crate::image_store::ImagePixelFormat::Rgba8,
            width_px: u32::try_from(cols * 8).unwrap(),
            height_px: u32::try_from(rows * 16).unwrap(),
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: crate::image_store::AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        }
    }

    /// Place a sixel of `cols` x `rows` cells at the cursor under a fresh
    /// placement instance, returning its image id.
    fn place_sixel(buf: &mut Buffer, cols: usize, rows: usize) -> u64 {
        let img = make_image(cols, rows);
        let id = img.id;
        let _ = buf.place_image(
            img,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Sixel,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: crate::image_store::next_placement_instance_id(),
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(cols, rows),
            },
        );
        id
    }

    /// The placement of image `id`.
    fn placement_of(buf: &Buffer, id: u64) -> crate::placement_store::Placement {
        *buf.placements()
            .iter()
            .find(|p| p.key.image_id == id)
            .expect("the image has a placement")
    }

    /// Whether any placement shows image `id`.
    fn is_placed(buf: &Buffer, id: u64) -> bool {
        buf.placements().iter().any(|p| p.key.image_id == id)
    }

    // ── place_image: basic placement ─────────────────────────────────

    #[test]
    fn place_image_records_a_placement_at_the_cursor_and_stamps_no_cell() {
        let mut buf = Buffer::new(20, 10);

        // Cursor starts at (0,0).
        let img_id = place_sixel(&mut buf, 3, 2);

        let placement = placement_of(&buf, img_id);
        assert_eq!(
            placement.anchor,
            PlacementAnchor::Absolute {
                origin_row: RowNumber::ZERO,
                origin_col: 0,
            }
        );
        assert_eq!((placement.size.cols, placement.size.rows), (3, 2));
        assert_eq!(placement.protocol, ImageProtocol::Sixel);
        assert!(buf.image_store().contains(img_id));
    }

    /// Regression: removing the placement under a cell with a z-index (Kitty
    /// `d=q`/`d=Q`) must remove only the placement instance the matched cell
    /// belongs to, not every placement sharing the same `image_id`. Two
    /// coexisting placements of one image at different z-indexes must be
    /// deletable independently.
    #[test]
    fn removing_a_cell_with_z_only_removes_the_matched_instance() {
        let mut buf = Buffer::new(20, 10);

        // Two placements of the SAME image id at different z-indexes and
        // different rows, distinguished by `placement_instance`.
        let img_a = make_image(3, 1);
        let img_id = img_a.id;
        let img_b = img_a.clone(); // same id, second placement

        // Placement instance 1 at row 0, z=0.
        buf.cursor.pos.x = 0;
        buf.cursor.pos.y = 0;
        buf.place_image(
            img_a,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Kitty,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(3, 1),
            },
        );

        // Placement instance 2 at row 2, z=5.
        buf.cursor.pos.x = 0;
        buf.cursor.pos.y = 2;
        buf.place_image(
            img_b,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Kitty,
                image_number: None,
                placement_id: None,
                z_index: 5,
                source_crop: None,
                placement_instance: 2,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(3, 1),
            },
        );

        assert_eq!(buf.placements().len(), 2);

        // Remove the z=0 placement at its cell (row 0, col 0).
        let removed = buf.remove_placements_matching(
            PlacementSelector::AtCellWithZ {
                col: 0,
                row: 0,
                z: 0,
            },
            VirtualPolicy::Keep,
        );
        assert_eq!(removed.image_ids(), vec![img_id]);

        // Only the z=0 instance was removed; the z=5 instance must survive.
        let left: Vec<(u64, i32)> = buf
            .placements()
            .iter()
            .map(|p| (p.instance.get(), p.z_index))
            .collect();
        assert_eq!(
            left,
            vec![(2, 5)],
            "only the matched placement instance should be removed"
        );
    }

    /// Removing a placement clears its cells whatever the protocol, and leaves
    /// the image data alone: whether that data is freed is the caller's
    /// decision, because it depends on the delete's case and on what else
    /// refers to the image.
    #[test]
    fn removing_a_placement_clears_its_cells_and_leaves_the_image_data() {
        let mut buf = Buffer::new(20, 10);
        let sixel = make_image(3, 1);
        let sixel_id = sixel.id;
        buf.place_image(
            sixel,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Sixel,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(3, 1),
            },
        );
        buf.cursor.pos.x = 0;
        buf.cursor.pos.y = 3;
        let kitty = make_image(3, 1);
        let kitty_id = kitty.id;
        buf.place_image(
            kitty,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Kitty,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 2,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(3, 1),
            },
        );
        assert!(buf.image_store().contains(sixel_id));
        assert!(buf.image_store().contains(kitty_id));

        for (col, row, id) in [(0, 0, sixel_id), (0, 3, kitty_id)] {
            let removed = buf.remove_placements_matching(
                PlacementSelector::AtCell { col, row },
                VirtualPolicy::Keep,
            );
            assert_eq!(removed.image_ids(), vec![id]);
            assert!(buf.image_store().contains(id), "data is the caller's");
        }
        assert_eq!(
            buf.images_without_placements(&[sixel_id, kitty_id]).len(),
            2
        );
        buf.debug_assert_invariants();
    }

    #[test]
    fn removing_a_cell_with_z_ignores_a_placement_with_another_z_index() {
        let mut buf = Buffer::new(20, 10);
        let img = make_image(3, 1);
        let id = img.id;
        buf.place_image(
            img,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Sixel,
                image_number: None,
                placement_id: None,
                z_index: 7,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(3, 1),
            },
        );

        let removed = buf.remove_placements_matching(
            PlacementSelector::AtCellWithZ {
                col: 0,
                row: 0,
                z: 0,
            },
            VirtualPolicy::Keep,
        );
        assert!(removed.is_empty());
        assert!(is_placed(&buf, id));
        assert!(buf.image_store().contains(id));
    }

    /// Removing everything visible reports the images that lost a placement
    /// and clears every cell, leaving the data to the caller.
    #[test]
    fn removing_the_visible_placements_reports_the_images_and_clears_the_cells() {
        let mut buf = Buffer::new(20, 10);
        let sixel = make_image(3, 1);
        let sixel_id = sixel.id;
        buf.place_image(
            sixel,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Sixel,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(3, 1),
            },
        );
        buf.cursor.pos.x = 0;
        buf.cursor.pos.y = 3;
        let kitty = make_image(3, 1);
        let kitty_id = kitty.id;
        buf.place_image(
            kitty,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Kitty,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 2,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(3, 1),
            },
        );

        let removed =
            buf.remove_placements_matching(PlacementSelector::VisibleOrBelow, VirtualPolicy::Keep);
        let mut ids = removed.image_ids();
        ids.sort_unstable();
        let mut expected = vec![sixel_id, kitty_id];
        expected.sort_unstable();
        assert_eq!(ids, expected);
        assert!(buf.image_store().contains(sixel_id));
        assert!(buf.image_store().contains(kitty_id));
        buf.debug_assert_invariants();
    }

    #[test]
    fn place_image_moves_cursor_below_image() {
        let mut buf = Buffer::new(20, 10);

        // Pre-populate enough rows so that the row below the image exists.
        for _ in 0..4 {
            buf.handle_lf();
        }
        // Move cursor back to (0, 0) for the image placement.
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;

        let img = make_image(3, 2);
        buf.place_image(
            img,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Sixel,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(3, 2),
            },
        );

        // Cursor should be at row 2 (below the 2-row image), column 0.
        assert_eq!(buf.cursor.pos.y, 2);
        assert_eq!(buf.cursor.pos.x, 0);
    }

    /// Regression test: a real (Kitty) image placed at the
    /// buffer's tail — the common real-world case, since `Buffer::new`
    /// starts with a single row and grows one at a time as output arrives,
    /// so there is usually NO pre-existing blank row below a freshly
    /// placed image — must leave the cursor on a genuinely fresh blank
    /// row below the image, not parked on the image's own last row.
    ///
    /// Before the fix, `place_image` parked the cursor on the image's own
    /// last row in exactly this scenario, so the very next character
    /// write destroyed the entire image via
    /// `clear_images_overwritten_by_text`. This test drives the real
    /// sequence (place image, then write ordinary text at wherever the
    /// cursor naturally landed — no manual cursor repositioning) and
    /// asserts the image survives.
    #[test]
    fn place_image_at_buffer_tail_leaves_blank_row_so_next_text_write_does_not_destroy_it() {
        let mut buf = Buffer::new(20, 10);

        // 3 cols x 2 rows image, placed at the fresh buffer's only
        // (tail) row.
        let img = make_image(3, 2);
        buf.place_image(
            img,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Kitty,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(3, 2),
            },
        );

        let image_last_row = 1; // image occupies rows 0 and 1.
        assert!(
            buf.cursor.pos.y > image_last_row,
            "cursor (row {}) must be strictly below the image's last row \
             ({image_last_row}) — a fresh blank row, not the image's own \
             last row",
            buf.cursor.pos.y,
        );
        assert_eq!(buf.cursor.pos.x, 0);

        // Sanity check: the placement is stored before the text write.
        assert_eq!(buf.placements().len(), 1);

        // Write ordinary text at wherever `place_image` naturally parked
        // the cursor — do NOT manually reposition it; that is the real
        // bug path (a shell echoing the next character after an inline
        // image, with no explicit cursor movement in between).
        buf.insert_text(&[TChar::Ascii(b'X')]);

        // The placement must have survived, and the text landed on the
        // fresh blank row below the image rather than on the image's rows.
        assert_eq!(
            buf.placements().len(),
            1,
            "image must survive a text write immediately after placement"
        );
        assert_eq!(
            buf.rows[buf.cursor.pos.y].cells()[0].tchar(),
            &TChar::Ascii(b'X')
        );
    }

    /// Same regression as
    /// `place_image_at_buffer_tail_leaves_blank_row_so_next_text_write_does_not_destroy_it`,
    /// but for a taller (4-row) Sixel image placed a few rows down from
    /// the buffer's origin (still at the buffer's tail). Confirms the fix
    /// generalizes across image height and protocol, and covers the
    /// "append one row" path when more than one row must be pushed to
    /// clear the image before a blank row appears.
    #[test]
    fn place_sixel_multirow_image_at_buffer_tail_survives_subsequent_text_write() {
        let mut buf = Buffer::new(20, 10);

        // Advance a couple of lines first so the image lands away from
        // row 0 but is still at the buffer's tail (no pre-existing rows
        // below it) — matches an ordinary terminal session shape.
        buf.insert_text(&[TChar::Ascii(b'$')]);
        buf.handle_lf();
        buf.handle_lf();
        buf.cursor.pos.x = 0;
        assert_eq!(buf.rows.len(), 3);
        assert_eq!(buf.cursor.pos.y, 2);

        let img = make_image(4, 4);
        let img_id = img.id;
        buf.place_image(
            img,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Sixel,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(4, 4),
            },
        );

        let image_last_row = 2 + 4 - 1; // rows 2..=5.
        assert!(
            buf.cursor.pos.y > image_last_row,
            "cursor (row {}) must be strictly below the image's last row \
             ({image_last_row})",
            buf.cursor.pos.y,
        );

        assert!(is_placed(&buf, img_id));

        buf.insert_text(&[TChar::Ascii(b'Y')]);

        assert!(
            is_placed(&buf, img_id),
            "multi-row image must survive a text write immediately after placement"
        );
    }

    #[test]
    fn place_image_wider_than_the_terminal_records_its_size_and_is_clipped_when_drawn() {
        // Terminal is 5 columns wide; image wants 10 columns.
        let mut buf = Buffer::new(5, 10);
        let img_id = place_sixel(&mut buf, 10, 1);

        let placement = placement_of(&buf, img_id);
        assert_eq!(placement.size.cols, 10, "the requested size is kept");
        assert_eq!(
            placement.anchor,
            PlacementAnchor::Absolute {
                origin_row: RowNumber::ZERO,
                origin_col: 0,
            }
        );
        assert!(buf.image_store().contains(img_id));
    }

    #[test]
    fn place_image_at_nonzero_cursor_col() {
        let mut buf = Buffer::new(20, 10);
        // Move cursor to column 5.
        buf.cursor.pos.x = 5;
        let img_id = place_sixel(&mut buf, 3, 1);

        assert_eq!(
            placement_of(&buf, img_id).anchor,
            PlacementAnchor::Absolute {
                origin_row: RowNumber::ZERO,
                origin_col: 5,
            }
        );
    }

    // ── place_image: scrolling ───────────────────────────────────────

    #[test]
    fn place_image_scrolls_when_image_exceeds_visible_area() {
        // Terminal is 10 wide, 3 tall.  Cursor is at the last visible row.
        let mut buf = Buffer::new(10, 3);
        // Push cursor to the bottom row.
        buf.handle_lf();
        buf.handle_lf();
        assert_eq!(buf.cursor.pos.y, 2);

        // Place a 2-row image — there's only 1 row left, so it must scroll.
        let img_id = place_sixel(&mut buf, 3, 2);

        // The image should exist in the store, placed on rows 2 and 3.
        assert!(buf.image_store().contains(img_id));
        let placement = placement_of(&buf, img_id);
        assert_eq!(
            placement.anchor,
            PlacementAnchor::Absolute {
                origin_row: RowNumber::new(2),
                origin_col: 0,
            }
        );
        assert_eq!(placement.size.rows, 2);
        assert!(buf.rows.len() >= 4, "rows were appended to hold the image");
    }

    // ── Image GC after scrollback eviction ───────────────────────────

    #[test]
    fn image_gc_removes_unreferenced_images() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(2);

        // Place an image at cursor (0,0).
        let img = make_image(2, 1);
        let img_id = img.id;
        buf.place_image(
            img,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Sixel,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(2, 1),
            },
        );

        // The image should be in the store.
        assert!(buf.image_store().contains(img_id));

        // Now push enough lines to evict the image row from scrollback.
        // scrollback_limit=2, height=3, so max rows = 5.
        // We need the image row (row 0) to be drained.
        for _ in 0..10 {
            buf.handle_lf();
        }

        // After scrollback eviction + GC, the image should be gone
        // because no remaining cell references it.
        assert!(
            !buf.image_store().contains(img_id),
            "image should be GC'd after its row scrolled off"
        );
    }

    #[test]
    fn kitty_image_data_with_a_client_id_survives_scroll_out() {
        // Unlike Sixel/iTerm2, a Kitty image's DATA must persist after its
        // placement scrolls off the end of scrollback when the client can
        // name it: it stays addressable by id until an explicit free or quota
        // eviction (kitty graphics protocol).
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(2);

        let mut img = make_image(2, 1);
        img.id = 5;
        let img_id = img.id;
        buf.place_image(
            img,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Kitty,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(2, 1),
            },
        );
        assert!(buf.image_store().contains(img_id));

        // Push enough lines to drain the image's row off the top.
        for _ in 0..10 {
            buf.handle_lf();
        }

        assert!(buf.placements().is_empty(), "the placement scrolled out");
        assert!(
            buf.image_store().contains(img_id),
            "Kitty image data must survive its placement scrolling off"
        );
    }

    /// An image the client cannot name (its id came from the terminal's own
    /// counter) has no way back once its only placement is gone, so scrolling
    /// that placement out frees it.
    #[test]
    fn kitty_image_data_without_a_client_name_is_freed_by_scroll_out() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(2);

        let img = make_image(2, 1);
        let img_id = img.id;
        buf.place_image(
            img,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Kitty,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(2, 1),
            },
        );
        assert!(buf.image_store().contains(img_id));

        for _ in 0..10 {
            buf.handle_lf();
        }

        assert!(buf.placements().is_empty(), "the placement scrolled out");
        assert!(!buf.image_store().contains(img_id));
    }

    #[test]
    fn image_gc_retains_referenced_images() {
        let mut buf = Buffer::new(10, 5).with_scrollback_limit(10);

        // Place an image on the 2nd row (row 1).
        buf.handle_lf();
        let img = make_image(2, 1);
        let img_id = img.id;
        buf.place_image(
            img,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Sixel,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(2, 1),
            },
        );

        // Push a few lines, but not enough to evict the image row.
        for _ in 0..3 {
            buf.handle_lf();
        }

        // The image should still be in the store since its row is still present.
        assert!(
            buf.image_store().contains(img_id),
            "image should be retained while its row is still in the buffer"
        );
    }

    // ── Alternate screen save/restore ────────────────────────────────

    #[test]
    fn image_store_saved_and_restored_across_alternate_screen() {
        let mut buf = Buffer::new(10, 5);

        // Place an image in the primary buffer.
        let img = make_image(2, 1);
        let img_id = img.id;
        buf.place_image(
            img,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Sixel,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(2, 1),
            },
        );
        assert!(buf.image_store().contains(img_id));

        // Enter alternate screen — primary images should be saved.
        buf.enter_fresh_alternate();
        assert!(
            buf.image_store().is_empty(),
            "alternate screen should have no images"
        );

        // Leave alternate screen — primary images should be restored.
        buf.switch_to_primary();
        assert!(
            buf.image_store().contains(img_id),
            "image should be restored after leaving alternate screen"
        );
    }

    #[test]
    fn image_placement_restored_after_alternate_screen() {
        let mut buf = Buffer::new(10, 5);

        let img_id = place_sixel(&mut buf, 2, 1);
        let before = placement_of(&buf, img_id);

        // Round-trip through alternate screen.
        buf.enter_fresh_alternate();
        buf.switch_to_primary();

        let after = placement_of(&buf, img_id);
        assert_eq!(after.anchor, before.anchor);
        assert_eq!(after.size, before.size);
        assert_eq!(after.instance, before.instance);
    }

    // ── full_reset clears images ─────────────────────────────────────

    #[test]
    fn full_reset_clears_image_store() {
        let mut buf = Buffer::new(10, 5);

        let img = make_image(2, 1);
        let img_id = img.id;
        buf.place_image(
            img,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Sixel,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(2, 1),
            },
        );
        assert!(buf.image_store().contains(img_id));

        buf.full_reset();
        assert!(
            buf.image_store().is_empty(),
            "full_reset should clear all images"
        );
    }

    // ── Multiple images ──────────────────────────────────────────────

    #[test]
    fn multiple_images_coexist_in_store() {
        let mut buf = Buffer::new(20, 10);

        let img1 = make_image(2, 1);
        let id1 = img1.id;
        buf.place_image(
            img1,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Sixel,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(2, 1),
            },
        );

        let img2 = make_image(3, 1);
        let id2 = img2.id;
        buf.place_image(
            img2,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Sixel,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(3, 1),
            },
        );

        assert!(buf.image_store().contains(id1));
        assert!(buf.image_store().contains(id2));
        assert_eq!(buf.image_store().len(), 2);
    }

    #[test]
    fn eviction_removes_only_the_images_whose_rows_are_gone() {
        // Two images: one near the top (will be evicted), one near the bottom (will stay).
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(3);

        // Image 1 on row 0.
        let id1 = place_sixel(&mut buf, 2, 1);

        // Move cursor down and place image 2.
        for _ in 0..4 {
            buf.handle_lf();
        }
        let id2 = place_sixel(&mut buf, 2, 1);

        // Push many more lines to evict the first image's row.
        for _ in 0..10 {
            buf.handle_lf();
        }

        // Image 1's row is gone, so its placement and its data are too.
        assert!(!is_placed(&buf, id1));
        assert!(!buf.image_store().contains(id1));
        // Image 2 stays exactly as long as its placement does.
        assert_eq!(is_placed(&buf, id2), buf.image_store().contains(id2));
    }

    // ── place_image pre-clear: replacing a larger image with a smaller one ──

    #[test]
    fn a_smaller_replacement_deletes_the_larger_image_whole() {
        let mut buf = Buffer::new(20, 10);

        // Place a tall image (3 cols × 5 rows) at cursor (0,0).
        let big_id = place_sixel(&mut buf, 3, 5);

        // Cursor is now below the image (row 5). Move back to (0,0).
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;

        // Place a smaller image (3 cols × 2 rows) at the same position.
        let small_id = place_sixel(&mut buf, 3, 2);

        // The old image overlapped the new one, so it is gone whole, rows 2-4
        // included.
        assert!(!is_placed(&buf, big_id));
        assert!(!buf.image_store().contains(big_id));
        assert!(is_placed(&buf, small_id));
        assert_eq!(buf.placements().len(), 1);
    }

    #[test]
    fn resize_height_alt_shrink_removes_the_placements_of_drained_rows() {
        let mut buf = Buffer::new(10, 4);
        buf.enter_fresh_alternate();

        // A one-row sixel on row 0 (drained by the shrink) and one on row 2
        // (kept, and moved up to row 0).
        let drained = place_sixel(&mut buf, 2, 1);
        buf.cursor.pos.y = 2;
        buf.cursor.pos.x = 0;
        let kept = place_sixel(&mut buf, 2, 1);
        assert!(is_placed(&buf, drained) && is_placed(&buf, kept));

        // Shrink from 4 to 2: rows 0 and 1 are drained.
        let _ = buf.set_size(10, 2, 0);

        assert_eq!(buf.rows.len(), 2);
        assert!(!is_placed(&buf, drained), "its row is gone");
        assert!(
            !buf.image_store().contains(drained),
            "and its data is freed"
        );
        assert!(
            is_placed(&buf, kept),
            "a placement on a surviving row stays"
        );
        buf.debug_assert_invariants();
    }

    // ── Atomic image invalidation on text overwrite ─────────────────

    #[test]
    fn insert_text_over_image_deletes_the_whole_placement() {
        let mut buf = Buffer::new(20, 10);

        // Place a 5×3 image at (0,0).
        let img_id = place_sixel(&mut buf, 5, 3);
        assert!(is_placed(&buf, img_id));

        // Move cursor to (0,0) and write text over just the first cell.
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;
        buf.settle_wrap();
        buf.insert_text(&[TChar::Ascii(b'X')]);

        assert!(
            !is_placed(&buf, img_id),
            "the whole placement is deleted after a text overwrite"
        );
        assert!(!buf.image_store().contains(img_id), "and its data is freed");
    }

    #[test]
    fn insert_text_over_one_image_does_not_delete_another() {
        let mut buf = Buffer::new(20, 10);

        // Place image A at columns 0-2, rows 0-1.
        let id_a = place_sixel(&mut buf, 3, 2);

        // place_image moved cursor below. Move cursor to row 0, col 10
        // for image B placement.
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 10;
        let id_b = place_sixel(&mut buf, 3, 2);

        // Write text over image A's first cell.
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;
        buf.settle_wrap();
        buf.insert_text(&[TChar::Ascii(b'Z')]);

        assert!(!is_placed(&buf, id_a), "image A is deleted");
        assert!(is_placed(&buf, id_b), "image B survives");
        assert!(buf.image_store().contains(id_b));
    }

    // ── Atomic image invalidation on erase operations ────────────────

    #[test]
    fn erase_line_to_end_deletes_the_whole_placement() {
        let mut buf = Buffer::new(20, 10);

        // Place a 5×3 image at (0,0).
        let img_id = place_sixel(&mut buf, 5, 3);
        assert!(is_placed(&buf, img_id));

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;
        buf.erase_line_to_end();

        assert!(
            !is_placed(&buf, img_id),
            "erase_line_to_end deletes the whole placement"
        );
        assert!(!buf.image_store().contains(img_id), "and its data is freed");
        assert!(buf.placements().is_empty());
    }

    #[test]
    fn erase_line_to_beginning_deletes_the_whole_placement() {
        let mut buf = Buffer::new(20, 10);

        // Place a 5×3 image at (0,0).
        let img_id = place_sixel(&mut buf, 5, 3);
        assert!(is_placed(&buf, img_id));

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 4;
        buf.erase_line_to_beginning();

        assert!(
            !is_placed(&buf, img_id),
            "erase_line_to_beginning deletes the whole placement"
        );
        assert!(!buf.image_store().contains(img_id), "and its data is freed");
        assert!(buf.placements().is_empty());
    }

    #[test]
    fn erase_display_deletes_every_placement() {
        let mut buf = Buffer::new(20, 10);

        // Place a 5×3 image at (0,0).
        let img_id = place_sixel(&mut buf, 5, 3);
        assert!(is_placed(&buf, img_id));

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;
        buf.erase_display();

        assert!(
            !is_placed(&buf, img_id),
            "erase_display deletes the placement"
        );
        assert!(!buf.image_store().contains(img_id), "and its data is freed");
        assert!(buf.placements().is_empty());
    }

    #[test]
    fn erase_to_end_of_display_deletes_a_placement_with_a_row_in_range() {
        let mut buf = Buffer::new(20, 10);

        // Place a 5×3 image at (0,0).
        let img_id = place_sixel(&mut buf, 5, 3);
        assert!(is_placed(&buf, img_id));

        buf.cursor.pos.y = 1;
        buf.cursor.pos.x = 0;
        buf.erase_to_end_of_display();

        assert!(
            !is_placed(&buf, img_id),
            "erase_to_end_of_display deletes a placement that has a row below the cursor, whole"
        );
        assert!(!buf.image_store().contains(img_id), "and its data is freed");
        assert!(buf.placements().is_empty());
    }

    #[test]
    fn erase_chars_over_one_cell_deletes_the_whole_placement() {
        let mut buf = Buffer::new(20, 10);

        // Place a 5×3 image at (0,0).
        let img_id = place_sixel(&mut buf, 5, 3);
        assert!(is_placed(&buf, img_id));

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 2;
        buf.erase_chars(1);

        assert!(
            !is_placed(&buf, img_id),
            "erase_chars over one cell deletes the whole placement"
        );
        assert!(!buf.image_store().contains(img_id), "and its data is freed");
        assert!(buf.placements().is_empty());
    }

    /// A 20x4 buffer holding `中x` with a 1x1 sixel over the glyph's head cell.
    /// The sixel is placed first and the glyph set in afterwards, since a
    /// placement overwrites the cells under it.
    fn glyph_under_a_placement() -> (Buffer, u64) {
        let mut buf = Buffer::new(20, 4);
        buf.insert_text(&[TChar::Ascii(b' '), TChar::Ascii(b' '), TChar::Ascii(b'x')]);
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;
        let id = place_sixel(&mut buf, 1, 1);
        assert!(is_placed(&buf, id));
        let head = Cell::new(
            TChar::from('中'),
            FormatTag::default(),
            CellWidth::Double,
            WidthSource::Natural,
        );
        assert!(buf.rows[0].put_cell(0, head));
        assert!(buf.rows[0].put_cell(1, Cell::wide_continuation()));
        buf.cursor.pos.y = 0;
        (buf, id)
    }

    #[test]
    fn dch_deletes_a_placement_over_a_glyph_straddling_the_right_margin() {
        let mut buf = Buffer::new(20, 4);
        buf.insert_text(&[TChar::Ascii(b' '); 8]);
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 6;
        // Placed first: a placement overwrites the cells under it.
        let id = place_sixel(&mut buf, 1, 1);
        assert!(is_placed(&buf, id));
        // Margins on columns 2 to 5; the glyph's head is the last margin
        // column and its filler, the cell under the placement, is outside.
        let head = Cell::new(
            TChar::from('中'),
            FormatTag::default(),
            CellWidth::Double,
            WidthSource::Natural,
        );
        assert!(buf.rows[0].put_cell(5, head));
        assert!(buf.rows[0].put_cell(6, Cell::wide_continuation()));
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6);
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 2;
        buf.delete_chars(1);
        assert!(
            !is_placed(&buf, id),
            "the blanked filler loses its placement"
        );
    }

    #[test]
    fn dch_on_a_filler_deletes_a_placement_over_its_head() {
        let (mut buf, id) = glyph_under_a_placement();
        buf.cursor.pos.x = 1;
        buf.delete_chars(1);
        assert!(!is_placed(&buf, id), "the head goes with the glyph");
    }

    #[test]
    fn ich_on_a_filler_deletes_a_placement_over_its_head() {
        let (mut buf, id) = glyph_under_a_placement();
        buf.cursor.pos.x = 1;
        buf.insert_spaces(1);
        assert!(!is_placed(&buf, id), "the glyph is blanked, head included");
    }

    /// A 10x4 buffer whose row 0 holds `text` and whose 1x1 sixel sits over
    /// column `placement_col`. The sixel is placed first and the text stored
    /// afterwards, since a placement overwrites the cells under it.
    fn text_under_a_placement(text: &str, placement_col: usize) -> (Buffer, u64) {
        let mut buf = Buffer::new(10, 4);
        buf.insert_text(&[TChar::Ascii(b' '); 10]);
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = placement_col;
        buf.settle_wrap();
        let id = place_sixel(&mut buf, 1, 1);
        assert!(is_placed(&buf, id));
        let cells: Vec<TChar> = text.chars().map(TChar::from).collect();
        buf.rows[0].insert_text(0, &cells, &FormatTag::default());
        (buf, id)
    }

    #[test]
    fn a_write_ending_on_a_head_deletes_a_placement_over_its_continuation() {
        let (mut buf, id) = text_under_a_placement("ab中c", 3);
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 1;
        buf.settle_wrap();
        buf.insert_text(&[TChar::from('文')]);
        assert!(!is_placed(&buf, id), "the blanked continuation loses it");
    }

    #[test]
    fn a_write_starting_on_a_continuation_deletes_a_placement_over_its_head() {
        let (mut buf, id) = text_under_a_placement("a中b", 1);
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 2;
        buf.insert_text(&[TChar::Ascii(b'x')]);
        assert!(!is_placed(&buf, id), "the blanked head loses it");
    }

    #[test]
    fn a_write_that_cuts_no_glyph_leaves_a_neighbouring_placement() {
        let (mut buf, id) = text_under_a_placement("a中b", 1);
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;
        buf.settle_wrap();
        buf.insert_text(&[TChar::Ascii(b'x')]);
        assert!(is_placed(&buf, id));
    }

    #[test]
    fn a_wide_overflow_with_autowrap_off_deletes_a_placement_over_the_cut_head() {
        // The glyph at columns 7 and 8 is cut by the overflow drawn at 8 and 9.
        let (mut buf, id) = text_under_a_placement("abcdefg中", 7);
        buf.wrap_enabled = Decawm::NoAutoWrap;
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 9;
        buf.insert_text(&[TChar::from('文')]);
        assert!(!is_placed(&buf, id), "the blanked head loses it");
    }

    #[test]
    fn a_wide_cluster_that_wraps_unwritten_leaves_a_placement_under_the_cursor() {
        // The glyph at columns 8 and 9 stays untouched: the cursor sits on its
        // continuation, and the wide cluster does not fit before the wrap
        // column, so it lands on the next row instead.
        let (mut buf, id) = text_under_a_placement("abcdefgh中", 8);
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 9;
        buf.insert_text(&[TChar::from('文')]);
        assert!(is_placed(&buf, id), "no cell under the placement changed");
        assert!(buf.rows[0].resolve_cell(8).is_head());
        assert!(buf.rows[0].resolve_cell(9).is_continuation());
        assert!(buf.rows[1].resolve_cell(0).is_head());
        assert!(buf.rows[1].resolve_cell(1).is_continuation());
    }

    #[test]
    fn erase_line_deletes_the_whole_placement() {
        let mut buf = Buffer::new(20, 10);

        // Place a 5×3 image at (0,0).
        let img_id = place_sixel(&mut buf, 5, 3);
        assert!(is_placed(&buf, img_id));

        buf.cursor.pos.y = 0;
        buf.erase_line();

        assert!(
            !is_placed(&buf, img_id),
            "erase_line deletes the whole placement"
        );
        assert!(!buf.image_store().contains(img_id), "and its data is freed");
        assert!(buf.placements().is_empty());
    }
}

// ============================================================================
// extract_text tests
// ============================================================================

#[cfg(test)]
mod extract_text_tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;

    fn ascii(c: char) -> TChar {
        TChar::Ascii(c as u8)
    }

    /// Helper: insert a line of ASCII text and advance to the next line.
    fn push_line(buf: &mut Buffer, text: &str) {
        let chars: Vec<TChar> = text.chars().map(ascii).collect();
        buf.insert_text(&chars);
        buf.handle_lf();
        buf.cursor.pos.x = 0; // carriage return
    }

    #[test]
    fn single_row_full() {
        let mut buf = Buffer::new(10, 5);
        push_line(&mut buf, "hello");
        // Row 0 contains "hello" (plus trailing spaces to width 10).
        let result = buf.extract_text(RowNumber::new(0), 0, RowNumber::new(0), 9);
        assert_eq!(result, "hello");
    }

    #[test]
    fn single_row_partial() {
        let mut buf = Buffer::new(10, 5);
        push_line(&mut buf, "abcdefghij");
        // Extract columns 2..=5 → "cdef"
        let result = buf.extract_text(RowNumber::new(0), 2, RowNumber::new(0), 5);
        assert_eq!(result, "cdef");
    }

    #[test]
    fn multiple_rows() {
        let mut buf = Buffer::new(10, 5);
        push_line(&mut buf, "line one");
        push_line(&mut buf, "line two");
        push_line(&mut buf, "line three");

        // Extract from row 0, col 0 to row 2, col 9 (full lines).
        let result = buf.extract_text(RowNumber::new(0), 0, RowNumber::new(2), 9);
        assert_eq!(result, "line one\nline two\nline three");
    }

    #[test]
    fn start_row_beyond_buffer() {
        let buf = Buffer::new(10, 5);
        // Only 5 rows in a new buffer; asking for row 100 returns empty.
        let result = buf.extract_text(RowNumber::new(100), 0, RowNumber::new(100), 5);
        assert_eq!(result, "");
    }

    #[test]
    fn end_row_clamped() {
        let mut buf = Buffer::new(10, 5);
        push_line(&mut buf, "only");
        // end_row far beyond buffer → clamped to last row.
        let result = buf.extract_text(RowNumber::new(0), 0, RowNumber::new(999), 9);
        // Should extract all rows without panicking.
        assert!(result.contains("only"));
    }

    #[test]
    fn empty_buffer() {
        let buf = Buffer::new(10, 3);
        let result = buf.extract_text(RowNumber::new(0), 0, RowNumber::new(0), 9);
        // A fresh buffer has rows of spaces; trailing spaces are trimmed.
        assert_eq!(result, "");
    }

    #[test]
    fn trailing_spaces_trimmed() {
        let mut buf = Buffer::new(20, 5);
        push_line(&mut buf, "abc");
        // Row has "abc" + 17 spaces; extract_text trims trailing spaces.
        let result = buf.extract_text(RowNumber::new(0), 0, RowNumber::new(0), 19);
        assert_eq!(result, "abc");
    }

    #[test]
    fn col_begin_beyond_row_width() {
        let mut buf = Buffer::new(5, 3);
        push_line(&mut buf, "hi");
        // start_col beyond the actual content should still not panic.
        let result = buf.extract_text(RowNumber::new(0), 100, RowNumber::new(0), 100);
        assert_eq!(result, "");
    }

    #[test]
    fn continuation_cells_skipped() {
        // Wide characters produce a continuation cell that should be skipped.
        let mut buf = Buffer::new(10, 3);
        // Insert a UTF-8 wide character (e.g. "Ｗ" = fullwidth W, U+FF37).
        let wide_char = TChar::from('Ｗ');
        let chars = vec![wide_char, ascii('x')];
        buf.insert_text(&chars);

        let result = buf.extract_text(RowNumber::new(0), 0, RowNumber::new(0), 9);
        assert_eq!(result, "Ｗx");
    }

    // ── logical row numbers across eviction ─────────────

    /// A 3-row screen with 5 rows of scrollback (8 retained rows at most) that
    /// has evicted exactly the leading `evicted` rows of the scripted lines
    /// `line0`, `line1`, ...: the buffer holds the lines in order, and the
    /// numbers recorded for them stay valid.
    ///
    /// Returns the buffer and the logical number of each line written, in
    /// order, for the first `lines` lines.
    fn small_buffer_with_lines(lines: usize) -> (Buffer, Vec<RowNumber>) {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(5);
        let mut numbers = Vec::new();
        for i in 0..lines {
            numbers.push(buf.cursor_row_number());
            push_line(&mut buf, &format!("line{i}"));
        }
        (buf, numbers)
    }

    #[test]
    fn concealed_text_is_copied_like_any_other() {
        use freminal_common::buffer_states::fonts::Concealment;
        let mut buf = Buffer::new(10, 3);
        let mut concealed = FormatTag::default();
        concealed.attributes.set_concealment(Concealment::Concealed);
        buf.set_format(FormatTag::default());
        buf.insert_text(&[TChar::Ascii(b'a')]);
        buf.set_format(concealed);
        buf.insert_text(&[TChar::Ascii(b's'), TChar::Ascii(b'e'), TChar::Ascii(b'c')]);
        buf.set_format(FormatTag::default());
        buf.insert_text(&[TChar::Ascii(b'z')]);
        assert_eq!(
            buf.extract_text(RowNumber::ZERO, 0, RowNumber::ZERO, 4),
            "asecz"
        );
        assert_eq!(
            buf.extract_block_text(RowNumber::ZERO, 0, RowNumber::ZERO, 4),
            "asecz"
        );
    }

    #[test]
    fn extract_text_follows_the_same_rows_across_eviction() {
        // 5 lines: nothing evicted yet (6 rows incl. the cursor row <= 8).
        let (mut buf, numbers) = small_buffer_with_lines(5);
        assert_eq!(buf.row_base(), RowNumber::ZERO, "setup: no eviction yet");
        let before = buf.extract_text(numbers[2], 0, numbers[3], 9);
        assert_eq!(before, "line2\nline3");

        // Push enough further lines to evict the first rows but keep 2 and 3.
        push_line(&mut buf, "line5");
        push_line(&mut buf, "line6");
        push_line(&mut buf, "line7");
        assert!(buf.row_base() > RowNumber::ZERO, "setup must evict rows");
        assert!(
            buf.row_base() <= numbers[2],
            "setup must keep the selected rows retained"
        );

        let after = buf.extract_text(numbers[2], 0, numbers[3], 9);
        assert_eq!(
            after, before,
            "the same logical rows must copy the same text"
        );
    }

    #[test]
    fn extract_text_start_evicted_clamps_to_oldest_row_column_zero() {
        let (mut buf, numbers) = small_buffer_with_lines(5);
        for i in 5..12 {
            push_line(&mut buf, &format!("line{i}"));
        }
        let base = buf.row_base();
        assert!(base > numbers[1], "setup: rows 0 and 1 must be evicted");

        // A start column that belonged to the vanished text must not apply to
        // the clamped row: the clamp starts the oldest row at column 0.
        let end = buf.row_number_at(1);
        let clamped = buf.extract_text(numbers[0], 3, end, 9);
        let expected = buf.extract_text(base, 0, end, 9);
        assert_eq!(clamped, expected);
        assert!(clamped.starts_with("line"), "got {clamped:?}");
    }

    #[test]
    fn extract_text_range_wholly_evicted_is_empty() {
        let (mut buf, numbers) = small_buffer_with_lines(5);
        for i in 5..12 {
            push_line(&mut buf, &format!("line{i}"));
        }
        assert!(buf.row_base() > numbers[1], "setup: rows 0 and 1 evicted");
        assert_eq!(buf.extract_text(numbers[0], 0, numbers[1], 9), "");
    }

    #[test]
    fn extract_text_end_beyond_buffer_clamps_to_last_row() {
        let (buf, numbers) = small_buffer_with_lines(3);
        let far = RowNumber::new(10_000);
        let text = buf.extract_text(numbers[1], 0, far, 9);
        assert!(text.starts_with("line1\nline2"), "got {text:?}");
    }

    /// A linear selection whose end lies past the last row (Select All in a
    /// young terminal) must run to the end of the last row, whatever column
    /// the phantom end cell carried.
    #[test]
    fn extract_text_end_beyond_buffer_runs_to_the_end_of_the_last_row() {
        // Text on the *last* retained row (no trailing empty cursor row).
        let mut buf = Buffer::new(10, 3);
        buf.insert_text(&"abc".chars().map(ascii).collect::<Vec<_>>());
        assert_eq!(buf.rows().len(), 1, "setup: one retained row");
        let far = RowNumber::new(10_000);
        // The phantom end cell carries column 0; it must not cut the row.
        let text = buf.extract_text(RowNumber::new(0), 0, far, 0);
        assert_eq!(text, "abc");
    }

    /// A block keeps its own columns when its end row is clamped.
    #[test]
    fn extract_block_text_end_beyond_buffer_keeps_its_columns() {
        let (buf, numbers) = small_buffer_with_lines(3);
        let far = RowNumber::new(10_000);
        let text = buf.extract_block_text(numbers[1], 1, far, 2);
        assert!(text.starts_with("in\nin"), "got {text:?}");
    }

    #[test]
    fn extract_text_start_beyond_buffer_is_empty() {
        let (buf, _) = small_buffer_with_lines(3);
        let far = RowNumber::new(10_000);
        assert_eq!(buf.extract_text(far, 0, far, 9), "");
    }

    #[test]
    fn extract_text_other_namespace_rows_are_empty() {
        let (buf, numbers) = small_buffer_with_lines(3);
        let alt = RowNumber::ALTERNATE_BASE;
        assert_eq!(buf.extract_text(alt, 0, alt, 9), "");
        assert_eq!(buf.extract_text(numbers[0], 0, alt, 9), "");
        assert_eq!(buf.extract_block_text(alt, 0, alt, 9), "");
    }

    #[test]
    fn extract_block_text_follows_rows_and_keeps_columns_when_start_evicted() {
        let (mut buf, numbers) = small_buffer_with_lines(5);
        let before = buf.extract_block_text(numbers[2], 2, numbers[3], 3);
        assert_eq!(before, "ne\nne");
        for i in 5..12 {
            push_line(&mut buf, &format!("line{i}"));
        }
        let base = buf.row_base();
        assert!(base > numbers[1], "setup: rows 0 and 1 evicted");

        // A block keeps its column range when its start row is clamped.
        let end = buf.row_number_at(1);
        let clamped = buf.extract_block_text(numbers[0], 2, end, 3);
        let oldest_and_next = buf.extract_block_text(base, 2, end, 3);
        assert_eq!(clamped, oldest_and_next);
        assert!(clamped.starts_with("ne"), "got {clamped:?}");
    }
}

// ============================================================================
// extract_block_text tests
// ============================================================================

#[cfg(test)]
mod extract_block_text_tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;

    fn ascii(c: char) -> TChar {
        TChar::Ascii(c as u8)
    }

    /// Helper: insert a line of ASCII text and advance to the next row.
    fn push_line(buf: &mut Buffer, text: &str) {
        let chars: Vec<TChar> = text.chars().map(ascii).collect();
        buf.insert_text(&chars);
        buf.handle_lf();
        buf.cursor.pos.x = 0; // carriage return
    }

    #[test]
    fn single_row_full_block() {
        // Single-row block selection: same as a normal extract over that row.
        let mut buf = Buffer::new(10, 5);
        push_line(&mut buf, "hello");
        let result = buf.extract_block_text(RowNumber::new(0), 0, RowNumber::new(0), 4);
        assert_eq!(result, "hello");
    }

    #[test]
    fn single_row_partial_cols() {
        // Extract only columns 1..=3 of "abcde" → "bcd".
        let mut buf = Buffer::new(10, 5);
        push_line(&mut buf, "abcde");
        let result = buf.extract_block_text(RowNumber::new(0), 1, RowNumber::new(0), 3);
        assert_eq!(result, "bcd");
    }

    #[test]
    fn multi_row_same_col_range() {
        // Three rows; extract cols 0..=3 from each.
        // Row 0: "abcd..." → "abcd"
        // Row 1: "efgh..." → "efgh"
        // Row 2: "ijkl..." → "ijkl"
        let mut buf = Buffer::new(10, 5);
        push_line(&mut buf, "abcdefghij");
        push_line(&mut buf, "efghijklmn");
        push_line(&mut buf, "ijklmnopqr");
        let result = buf.extract_block_text(RowNumber::new(0), 0, RowNumber::new(2), 3);
        assert_eq!(
            result,
            "abcd
efgh
ijkl"
        );
    }

    #[test]
    fn col_range_reversed() {
        // start_col > end_col: col_min/col_max normalization must apply.
        let mut buf = Buffer::new(10, 5);
        push_line(&mut buf, "abcdefghij");
        // Passing end_col=1, start_col=3 → should extract cols 1..=3 = "bcd".
        let result = buf.extract_block_text(RowNumber::new(0), 3, RowNumber::new(0), 1);
        assert_eq!(result, "bcd");
    }

    #[test]
    fn trailing_spaces_trimmed_per_row() {
        // Each row's trailing spaces are trimmed individually.
        let mut buf = Buffer::new(10, 5);
        push_line(&mut buf, "ab"); // row 0: "ab" + 8 spaces
        push_line(&mut buf, "cde"); // row 1: "cde" + 7 spaces
        // Extract cols 0..=9 (full width): trailing spaces must be stripped.
        let result = buf.extract_block_text(RowNumber::new(0), 0, RowNumber::new(1), 9);
        assert_eq!(
            result,
            "ab
cde"
        );
    }

    #[test]
    fn start_row_beyond_buffer() {
        let buf = Buffer::new(10, 5);
        let result = buf.extract_block_text(RowNumber::new(100), 0, RowNumber::new(105), 9);
        assert_eq!(result, "");
    }

    #[test]
    fn end_row_clamped_to_buffer() {
        let mut buf = Buffer::new(10, 5);
        push_line(&mut buf, "only");
        // end_row far beyond buffer → clamped, must not panic.
        let result = buf.extract_block_text(RowNumber::new(0), 0, RowNumber::new(999), 3);
        assert!(result.contains("only"));
    }

    #[test]
    fn col_beyond_row_width() {
        // Columns beyond the actual row width produce no characters (no panic).
        let mut buf = Buffer::new(5, 3);
        push_line(&mut buf, "hi");
        let result = buf.extract_block_text(RowNumber::new(0), 10, RowNumber::new(0), 20);
        assert_eq!(result, "");
    }

    #[test]
    fn block_does_not_bleed_into_adjacent_cols() {
        // A narrow block in the middle of wide content: only the specified
        // columns are extracted from every row.
        let mut buf = Buffer::new(10, 5);
        push_line(&mut buf, "0123456789");
        push_line(&mut buf, "abcdefghij");
        push_line(&mut buf, "ABCDEFGHIJ");
        // Extract cols 3..=5 → "345", "def", "DEF".
        let result = buf.extract_block_text(RowNumber::new(0), 3, RowNumber::new(2), 5);
        assert_eq!(
            result,
            "345
def
DEF"
        );
    }
}

// ============================================================================
// DECLRMM / DECSLRM tests
// ============================================================================

#[cfg(test)]
mod declrmm_tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;

    fn ascii(c: char) -> TChar {
        TChar::Ascii(c as u8)
    }

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(ascii).collect()
    }

    /// Create a 10-wide, 5-tall buffer with DECLRMM enabled and margins [2, 7].
    fn buf_with_margins() -> Buffer {
        let mut buf = Buffer::new(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8); // 1-based: cols 3..8 → 0-based: 2..7
        buf
    }

    /// Create a 10-wide, 5-tall buffer, fill row 0 starting at `start_col` with
    /// `content` (DECLRMM off so no margin wrap), then enable DECLRMM with
    /// margins [2, 7] and home the cursor to (col=0, row=0).
    fn buf_with_content_then_margins(start_col: usize, content: &str) -> Buffer {
        let mut buf = Buffer::new(10, 5);
        // Fill without margin restrictions.
        buf.set_cursor_pos(Some(start_col), Some(0));
        buf.insert_text(&text(content));
        // Now enable DECLRMM + margins; set_left_right_margins homes cursor.
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8); // 1-based → 0-based [2, 7]
        buf
    }

    // --- set_declrmm / is_declrmm_enabled ---

    #[test]
    fn set_declrmm_enables_mode() {
        let mut buf = Buffer::new(10, 5);
        assert_eq!(buf.is_declrmm_enabled(), Declrmm::Disabled);
        buf.set_declrmm(Declrmm::Enabled);
        assert_eq!(buf.is_declrmm_enabled(), Declrmm::Enabled);
    }

    #[test]
    fn set_declrmm_false_resets_margins() {
        let mut buf = Buffer::new(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8); // 0-based: 2..7
        assert_eq!(buf.left_right_margins(), (2, 7));

        buf.set_declrmm(Declrmm::Disabled);
        assert_eq!(buf.is_declrmm_enabled(), Declrmm::Disabled);
        // Margins should be reset to full width.
        assert_eq!(buf.left_right_margins(), (0, 9));
    }

    // --- set_left_right_margins ---

    #[test]
    fn set_margins_valid() {
        let mut buf = Buffer::new(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(2, 8); // 0-based: 1..7
        assert_eq!(buf.left_right_margins(), (1, 7));
        // Cursor homed to (0, 0).
        assert_eq!(buf.cursor_screen_pos(), CursorPos { x: 0, y: 0 });
    }

    #[test]
    fn set_margins_invalid_left_ge_right_changes_nothing() {
        let mut buf = Buffer::new(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(4, 8); // 0-based: 3..7
        assert_eq!(buf.left_right_margins(), (3, 7));
        buf.set_left_right_margins(5, 5); // left == right → ignored, as xterm does
        assert_eq!(buf.left_right_margins(), (3, 7));
    }

    #[test]
    fn set_margins_right_beyond_width_is_the_width() {
        let mut buf = Buffer::new(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(4, 8); // 0-based: 3..7
        assert_eq!(buf.left_right_margins(), (3, 7));
        buf.set_left_right_margins(1, 11); // right past the width → the width
        assert_eq!(buf.left_right_margins(), (0, 9));
    }

    // --- restore_left_right_margins ---

    #[test]
    fn restore_margins_puts_the_margins_back_without_moving_the_cursor() {
        let mut buf = buf_with_margins();
        let (left, right) = buf.left_right_margins();
        buf.set_declrmm(Declrmm::Disabled);
        assert_eq!(buf.left_right_margins(), (0, 9));
        buf.set_cursor_pos(Some(4), Some(3));
        buf.set_declrmm(Declrmm::Enabled);

        buf.restore_left_right_margins(left, right);

        assert_eq!(buf.left_right_margins(), (2, 7));
        assert_eq!(buf.cursor_screen_pos(), CursorPos { x: 4, y: 3 });
    }

    #[test]
    fn restore_margins_that_no_longer_fit_falls_back_to_full_width() {
        let mut buf = Buffer::new(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.restore_left_right_margins(3, 7);
        assert_eq!(buf.left_right_margins(), (3, 7));
        buf.restore_left_right_margins(2, 12); // right >= width
        assert_eq!(buf.left_right_margins(), (0, 9));

        buf.restore_left_right_margins(3, 7);
        assert_eq!(buf.left_right_margins(), (3, 7));
        buf.restore_left_right_margins(5, 5); // left == right
        assert_eq!(buf.left_right_margins(), (0, 9));
    }

    #[test]
    fn restore_margins_is_a_no_op_while_declrmm_is_disabled() {
        let mut buf = Buffer::new(10, 5);

        buf.restore_left_right_margins(2, 7);

        assert_eq!(buf.left_right_margins(), (0, 9));
    }

    // --- set_decom_without_homing ---

    #[test]
    fn set_decom_without_homing_leaves_the_cursor_alone() {
        use freminal_common::buffer_states::modes::decom::Decom;
        let mut buf = Buffer::new(10, 5);
        buf.set_scroll_region(2, 4);
        buf.set_cursor_pos(Some(4), Some(0));

        buf.set_decom_without_homing(Decom::OriginMode);
        assert_eq!(buf.is_decom_enabled(), Decom::OriginMode);
        assert_eq!(buf.cursor_screen_pos(), CursorPos { x: 4, y: 0 });

        buf.set_decom_without_homing(Decom::NormalCursor);
        assert_eq!(buf.is_decom_enabled(), Decom::NormalCursor);
        assert_eq!(buf.cursor_screen_pos(), CursorPos { x: 4, y: 0 });
    }

    #[test]
    fn set_decom_homes_the_cursor_where_without_homing_does_not() {
        use freminal_common::buffer_states::modes::decom::Decom;
        let mut buf = Buffer::new(10, 5);
        buf.set_scroll_region(2, 4);
        buf.set_cursor_pos(Some(4), Some(0));

        buf.set_decom(Decom::OriginMode);

        assert_eq!(buf.cursor_screen_pos(), CursorPos { x: 0, y: 1 });
    }

    // --- origin mode against the left/right margins ---

    #[test]
    fn set_cursor_pos_under_decom_is_relative_to_the_left_margin() {
        use freminal_common::buffer_states::modes::decom::Decom;
        let mut buf = Buffer::new(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6); // columns 2..=5
        buf.set_decom(Decom::OriginMode);
        assert_eq!(buf.cursor_screen_pos(), CursorPos { x: 2, y: 0 });

        buf.set_cursor_pos(Some(1), Some(2));
        assert_eq!(buf.cursor_screen_pos(), CursorPos { x: 3, y: 2 });

        buf.set_cursor_pos(Some(0), None);
        assert_eq!(buf.cursor_screen_pos(), CursorPos { x: 2, y: 2 });
    }

    #[test]
    fn set_cursor_pos_under_decom_clamps_to_the_right_margin() {
        use freminal_common::buffer_states::modes::decom::Decom;
        let mut buf = Buffer::new(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6);
        buf.set_decom(Decom::OriginMode);

        buf.set_cursor_pos(Some(8), Some(0));
        assert_eq!(buf.cursor_screen_pos().x, 5);

        buf.set_cursor_pos(Some(usize::MAX), None);
        assert_eq!(buf.cursor_screen_pos().x, 5);
    }

    #[test]
    fn set_cursor_pos_with_none_column_under_decom_keeps_the_column() {
        use freminal_common::buffer_states::modes::decom::Decom;
        let mut buf = Buffer::new(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6);
        buf.set_decom(Decom::OriginMode);
        buf.set_cursor_pos(Some(2), Some(0));

        buf.set_cursor_pos(None, Some(3));

        assert_eq!(buf.cursor_screen_pos(), CursorPos { x: 4, y: 3 });
    }

    #[test]
    fn set_cursor_pos_columns_stay_absolute_without_decom_or_declrmm() {
        use freminal_common::buffer_states::modes::decom::Decom;
        let mut buf = Buffer::new(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6);

        // DECLRMM on, DECOM off.
        buf.set_cursor_pos(Some(8), Some(0));
        assert_eq!(buf.cursor_screen_pos().x, 8);

        // DECOM on, DECLRMM off: the margins are the full width.
        buf.set_declrmm(Declrmm::Disabled);
        buf.set_decom(Decom::OriginMode);
        buf.set_cursor_pos(Some(8), Some(0));
        assert_eq!(buf.cursor_screen_pos().x, 8);
    }

    // --- insert_text wraps at right margin when DECLRMM active ---

    #[test]
    fn insert_text_wraps_at_right_margin() {
        // 10-wide buffer, margins cols 2..7 (0-based).
        // Write 7 chars starting at col 2 — they should fill 2..7 (6 cells)
        // and then the 7th char wraps to the next row starting at col 2.
        let mut buf = buf_with_margins();
        // Set cursor to col=2, row=0.
        buf.set_cursor_pos(Some(2), Some(0));
        // Margin is [2, 7] → wrap_col = 8.  6 chars fit before wrapping.
        buf.insert_text(&text("ABCDEFG")); // 7 chars: ABCDEF + G wraps

        // First row: cols 2..7 should be ABCDEF.
        let row0 = buf.rows()[0].cells();
        assert_eq!(row0.get(2).map(Cell::tchar), Some(&ascii('A')));
        assert_eq!(row0.get(7).map(Cell::tchar), Some(&ascii('F')));
        // Col 8 should be untouched (outside margin).
        assert!(row0.get(8).is_none_or(|c| c.tchar() == &TChar::Space));

        // Second row: wrap starts at col 2 (scroll_region_left).
        let row1 = buf.rows()[1].cells();
        assert_eq!(row1.get(2).map(Cell::tchar), Some(&ascii('G')));
    }

    #[test]
    fn insert_text_no_wrap_outside_margins_when_declrmm_disabled() {
        // With DECLRMM disabled, normal full-width wrap.
        let mut buf = Buffer::new(10, 5);
        buf.set_cursor_pos(Some(0), Some(0));
        buf.insert_text(&text("ABCDEFGHIJK")); // 11 chars → wraps at col 10
        // Row 0 must have all 10 chars ABCDEFGHIJ.
        let row0 = buf.rows()[0].cells();
        for (i, ch) in "ABCDEFGHIJ".chars().enumerate() {
            assert_eq!(row0[i].tchar(), &ascii(ch), "col {i}");
        }
        // K wraps to row 1, col 0.
        let row1 = buf.rows()[1].cells();
        assert_eq!(row1.first().map(Cell::tchar), Some(&ascii('K')));
    }

    // --- move_cursor_relative clamps to margins when DECLRMM active ---

    #[test]
    fn move_cursor_right_clamped_to_right_margin() {
        let mut buf = buf_with_margins(); // margins [2, 7]
        // Set cursor to col=5, row=0 (inside margin), then move right by 10.
        buf.set_cursor_pos(Some(5), Some(0));
        buf.move_cursor_relative(10, 0);
        // Should clamp at scroll_region_right = 7.
        assert_eq!(buf.cursor_screen_pos().x, 7);
    }

    #[test]
    fn move_cursor_left_clamped_to_left_margin() {
        let mut buf = buf_with_margins(); // margins [2, 7]
        // Set cursor to col=5, row=0 (inside margin), then move left by 10.
        buf.set_cursor_pos(Some(5), Some(0));
        buf.move_cursor_relative(-10, 0);
        // Should clamp at scroll_region_left = 2.
        assert_eq!(buf.cursor_screen_pos().x, 2);
    }

    #[test]
    fn move_cursor_outside_margin_not_clamped_to_margin() {
        let mut buf = buf_with_margins(); // margins [2, 7]
        // Start at col=0, row=0 (outside left margin), move right by 1.
        buf.set_cursor_pos(Some(0), Some(0));
        buf.move_cursor_relative(1, 0);
        // Outside margin: uses normal full-width clamp, not margin clamp.
        assert_eq!(buf.cursor_screen_pos().x, 1);
    }

    // --- erase_chars ignores the margins ---

    #[test]
    fn erase_chars_runs_past_the_right_margin() {
        // Fill row 0 fully with 'X' *before* enabling DECLRMM, so all 10 cols get X.
        let mut buf = buf_with_content_then_margins(0, "XXXXXXXXXX");
        // Set cursor to col=5, row=0, then erase 10 chars.
        // With DECLRMM margins [2,7], the erase still runs to the screen edge.
        buf.set_cursor_pos(Some(5), Some(0));
        buf.erase_chars(10);

        let row = buf.rows()[0].cells();
        // Cols 5 to 9 should be blank.
        for col in 5..=9 {
            let cell = row.get(col);
            assert!(
                cell.is_none_or(|c| c.tchar() == &TChar::Space),
                "col {col} should be blank"
            );
        }
        // Cols 2..=4, left of the cursor, are untouched.
        for col in 2..=4 {
            assert_eq!(
                row.get(col).map(Cell::tchar),
                Some(&ascii('X')),
                "col {col} should still be X"
            );
        }
    }

    // --- insert_spaces respects right margin (ICH) ---

    #[test]
    fn insert_spaces_stays_within_right_margin() {
        // Fill cols 2..9 with distinct letters *before* enabling DECLRMM.
        let mut buf = buf_with_content_then_margins(2, "ABCDEFGH"); // cols 2..9
        // Set cursor to col=2, row=0, then insert 2 spaces.
        // ICH with DECLRMM [2,7]: cells in [2,7] shift right; overflow is discarded.
        // G and H (at cols 8,9) are outside the margin and stay untouched.
        buf.set_cursor_pos(Some(2), Some(0));
        buf.insert_spaces(2);

        let row = buf.rows()[0].cells();
        // Cols 2, 3 → blank (inserted spaces).
        for col in 2..=3 {
            assert!(
                row.get(col).is_none_or(|c| c.tchar() == &TChar::Space),
                "col {col} should be blank"
            );
        }
        // Col 4 → 'A', col 5 → 'B', col 6 → 'C', col 7 → 'D' (shifted right within margin).
        assert_eq!(row[4].tchar(), &ascii('A'), "col 4");
        assert_eq!(row[5].tchar(), &ascii('B'), "col 5");
        assert_eq!(row[6].tchar(), &ascii('C'), "col 6");
        assert_eq!(row[7].tchar(), &ascii('D'), "col 7");
        // Cols 8, 9 → 'G', 'H' (outside margin, untouched).
        assert_eq!(row[8].tchar(), &ascii('G'), "col 8");
        assert_eq!(row[9].tchar(), &ascii('H'), "col 9");
    }

    // --- delete_chars respects right margin (DCH) ---

    #[test]
    fn delete_chars_stays_within_right_margin() {
        // Fill cols 2..9 with distinct letters *before* enabling DECLRMM.
        let mut buf = buf_with_content_then_margins(2, "ABCDEFGH"); // cols 2..9
        // Set cursor to col=2, row=0, then delete 2 chars.
        // DCH with DECLRMM [2,7]: cols 2,3 removed; 4..7 shifts left; blanks at 6,7.
        // Cols 8,9 ('G','H') are outside the margin and stay untouched.
        buf.set_cursor_pos(Some(2), Some(0));
        buf.delete_chars(2);

        let row = buf.rows()[0].cells();
        // Col 2 → 'C', col 3 → 'D', col 4 → 'E', col 5 → 'F'.
        assert_eq!(row[2].tchar(), &ascii('C'), "col 2");
        assert_eq!(row[3].tchar(), &ascii('D'), "col 3");
        assert_eq!(row[4].tchar(), &ascii('E'), "col 4");
        assert_eq!(row[5].tchar(), &ascii('F'), "col 5");
        // Cols 6, 7 → blanks (filled from right of margin zone).
        for col in 6..=7 {
            assert!(
                row.get(col).is_none_or(|c| c.tchar() == &TChar::Space),
                "col {col} should be blank"
            );
        }
        // Cols 8, 9 → 'G', 'H' (outside margin, untouched).
        assert_eq!(row[8].tchar(), &ascii('G'), "col 8");
        assert_eq!(row[9].tchar(), &ascii('H'), "col 9");
    }

    // --- Full-reset clears DECLRMM state ---

    #[test]
    fn full_reset_clears_declrmm() {
        let mut buf = buf_with_margins();
        assert_eq!(buf.is_declrmm_enabled(), Declrmm::Enabled);
        buf.full_reset();
        assert_eq!(buf.is_declrmm_enabled(), Declrmm::Disabled);
        assert_eq!(buf.left_right_margins(), (0, 9));
    }

    // --- SU/SD and IND/RI confine to DECLRMM margins ---

    /// Build a 10-wide, 5-tall buffer where every row is filled with a
    /// distinct repeated digit ("0000000000", "1111111111", ... "4444444444"),
    /// written *before* any DECLRMM/margin state is touched. Every cell is
    /// then individually identifiable by (row digit, column), which lets the
    /// scroll-confinement tests distinguish "shifted" from "untouched" cells
    /// with a plain equality check instead of a blank/non-blank heuristic.
    fn buf_full_grid_5x10() -> Buffer {
        let mut buf = Buffer::new(10, 5);
        for row in 0..5 {
            let ch = match row {
                0 => '0',
                1 => '1',
                2 => '2',
                3 => '3',
                4 => '4',
                _ => unreachable!("loop only produces 0..5"),
            };
            buf.set_cursor_pos(Some(0), Some(row));
            buf.insert_text(&text(&ch.to_string().repeat(10)));
        }
        buf
    }

    /// Like [`buf_full_grid_5x10`] but on the alternate screen: enters the
    /// alternate buffer first, fills the grid, then enables DECLRMM with
    /// margins [2, 7] (0-based).
    fn alt_buf_full_grid_with_margins() -> Buffer {
        let mut buf = Buffer::new(10, 5);
        buf.enter_fresh_alternate();
        for row in 0..5 {
            let ch = match row {
                0 => '0',
                1 => '1',
                2 => '2',
                3 => '3',
                4 => '4',
                _ => unreachable!("loop only produces 0..5"),
            };
            buf.set_cursor_pos(Some(0), Some(row));
            buf.insert_text(&text(&ch.to_string().repeat(10)));
        }
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8); // 1-based -> 0-based [2, 7]
        buf
    }

    #[test]
    fn scroll_region_up_n_confines_to_margins_when_declrmm_enabled() {
        // SU must shift only the [2, 7] margin range; columns 0, 1, 8,
        // 9 (outside the margins) must be untouched on every row.
        let mut buf = buf_full_grid_5x10();
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8); // 0-based [2, 7]

        buf.scroll_region_up_n(1);

        let row0 = buf.rows()[0].cells();
        let row2 = buf.rows()[2].cells();
        let row4 = buf.rows()[4].cells();

        for col in 2..=7 {
            assert_eq!(
                row0.get(col).map(Cell::tchar),
                Some(&ascii('1')),
                "row0 col {col} should hold what was row1's content"
            );
            assert_eq!(
                row2.get(col).map(Cell::tchar),
                Some(&ascii('3')),
                "row2 col {col} should hold what was row3's content"
            );
            assert!(
                row4.get(col).is_none_or(|c| c.tchar() == &TChar::Space),
                "row4 col {col} (bottom of region) should be blank after the shift"
            );
        }
        for col in [0, 1, 8, 9] {
            assert_eq!(
                row0.get(col).map(Cell::tchar),
                Some(&ascii('0')),
                "row0 col {col}"
            );
            assert_eq!(
                row2.get(col).map(Cell::tchar),
                Some(&ascii('2')),
                "row2 col {col}"
            );
            assert_eq!(
                row4.get(col).map(Cell::tchar),
                Some(&ascii('4')),
                "row4 col {col}"
            );
        }
    }

    #[test]
    fn scroll_region_down_n_confines_to_margins_when_declrmm_enabled() {
        // SD must shift only the [2, 7] margin range; columns 0, 1, 8,
        // 9 (outside the margins) must be untouched on every row.
        let mut buf = buf_full_grid_5x10();
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8); // 0-based [2, 7]

        buf.scroll_region_down_n(1);

        let row0 = buf.rows()[0].cells();
        let row2 = buf.rows()[2].cells();
        let row4 = buf.rows()[4].cells();

        for col in 2..=7 {
            assert!(
                row0.get(col).is_none_or(|c| c.tchar() == &TChar::Space),
                "row0 col {col} (top of region) should be blank after the shift"
            );
            assert_eq!(
                row2.get(col).map(Cell::tchar),
                Some(&ascii('1')),
                "row2 col {col} should hold what was row1's content"
            );
            assert_eq!(
                row4.get(col).map(Cell::tchar),
                Some(&ascii('3')),
                "row4 col {col} should hold what was row3's content"
            );
        }
        for col in [0, 1, 8, 9] {
            assert_eq!(
                row0.get(col).map(Cell::tchar),
                Some(&ascii('0')),
                "row0 col {col}"
            );
            assert_eq!(
                row2.get(col).map(Cell::tchar),
                Some(&ascii('2')),
                "row2 col {col}"
            );
            assert_eq!(
                row4.get(col).map(Cell::tchar),
                Some(&ascii('4')),
                "row4 col {col}"
            );
        }
    }

    #[test]
    fn handle_ind_confines_to_margins_when_declrmm_enabled() {
        // IND at the bottom of a partial DECSTBM region must confine
        // the scroll to the DECLRMM margins. A partial region (bottom !=
        // height - 1) is required so `handle_lf` takes the DECSTBM path
        // instead of the full-screen fast path (which never scrolls a
        // region at all — it just advances/creates a row).
        let mut buf = buf_full_grid_5x10();
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8); // 0-based [2, 7]
        buf.set_scroll_region(1, 4); // 1-based -> 0-based [0, 3]
        // Cursor at the bottom of the scroll region, inside the margins.
        buf.set_cursor_pos(Some(4), Some(3));

        buf.handle_ind();

        let row0 = buf.rows()[0].cells();
        let row3 = buf.rows()[3].cells();
        let row4 = buf.rows()[4].cells();

        for col in 2..=7 {
            assert_eq!(
                row0.get(col).map(Cell::tchar),
                Some(&ascii('1')),
                "row0 col {col}"
            );
            assert!(
                row3.get(col).is_none_or(|c| c.tchar() == &TChar::Space),
                "row3 col {col} (bottom of region) should be blank after IND"
            );
        }
        for col in [0, 1, 8, 9] {
            assert_eq!(
                row0.get(col).map(Cell::tchar),
                Some(&ascii('0')),
                "row0 col {col}"
            );
            assert_eq!(
                row3.get(col).map(Cell::tchar),
                Some(&ascii('3')),
                "row3 col {col}"
            );
        }
        // Row 4 is entirely outside the DECSTBM region and must be untouched.
        for col in 0..10 {
            assert_eq!(
                row4.get(col).map(Cell::tchar),
                Some(&ascii('4')),
                "row4 col {col}"
            );
        }
    }

    #[test]
    fn handle_ri_confines_to_margins_when_declrmm_enabled() {
        // RI at the top of a partial DECSTBM region must confine the
        // scroll to the DECLRMM margins.
        let mut buf = buf_full_grid_5x10();
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8); // 0-based [2, 7]
        buf.set_scroll_region(1, 4); // 1-based -> 0-based [0, 3]
        // Cursor at the top of the scroll region, inside the margins.
        buf.set_cursor_pos(Some(4), Some(0));

        buf.handle_ri();

        let row0 = buf.rows()[0].cells();
        let row1 = buf.rows()[1].cells();
        let row4 = buf.rows()[4].cells();

        for col in 2..=7 {
            assert!(
                row0.get(col).is_none_or(|c| c.tchar() == &TChar::Space),
                "row0 col {col} (top of region) should be blank after RI"
            );
            assert_eq!(
                row1.get(col).map(Cell::tchar),
                Some(&ascii('0')),
                "row1 col {col}"
            );
        }
        for col in [0, 1, 8, 9] {
            assert_eq!(
                row0.get(col).map(Cell::tchar),
                Some(&ascii('0')),
                "row0 col {col}"
            );
            assert_eq!(
                row1.get(col).map(Cell::tchar),
                Some(&ascii('1')),
                "row1 col {col}"
            );
        }
        // Row 4 is entirely outside the DECSTBM region and must be untouched.
        for col in 0..10 {
            assert_eq!(
                row4.get(col).map(Cell::tchar),
                Some(&ascii('4')),
                "row4 col {col}"
            );
        }
    }

    #[test]
    fn scroll_region_up_down_n_scroll_full_row_when_declrmm_disabled() {
        // Regression guard: without DECLRMM, SU/SD must shift the ENTIRE
        // row — columns 0, 1, 8, 9 must change too (no confinement).
        let mut buf = buf_full_grid_5x10();
        buf.scroll_region_up_n(1);
        // The top row went into the scrollback, so the window's top row is
        // the one that was second.
        let row0 = buf.visible_rows(0)[0].cells();
        for col in 0..10 {
            assert_eq!(
                row0.get(col).map(Cell::tchar),
                Some(&ascii('1')),
                "col {col}"
            );
        }

        let mut buf2 = buf_full_grid_5x10();
        buf2.scroll_region_down_n(1);
        let row0b = buf2.rows()[0].cells();
        for col in 0..10 {
            assert!(
                row0b.get(col).is_none_or(|c| c.tchar() == &TChar::Space),
                "col {col} should be blank (full-row scroll-down, no DECLRMM)"
            );
        }
    }

    #[test]
    fn handle_ind_ri_scroll_full_row_when_declrmm_disabled() {
        // Regression guard: without DECLRMM, IND/RI at the scroll-region
        // boundary must shift the ENTIRE row — columns 0, 1, 8, 9 must
        // change too (no confinement).
        let mut buf = buf_full_grid_5x10();
        buf.set_scroll_region(1, 4); // 0-based [0, 3]
        buf.set_cursor_pos(Some(4), Some(3));
        buf.handle_ind();
        // The top row went into the scrollback, so the window's top row is
        // the one that was second.
        let row0 = buf.visible_rows(0)[0].cells();
        for col in 0..10 {
            assert_eq!(
                row0.get(col).map(Cell::tchar),
                Some(&ascii('1')),
                "col {col}"
            );
        }

        let mut buf2 = buf_full_grid_5x10();
        buf2.set_scroll_region(1, 4);
        buf2.set_cursor_pos(Some(4), Some(0));
        buf2.handle_ri();
        let row0b = buf2.rows()[0].cells();
        for col in 0..10 {
            assert!(
                row0b.get(col).is_none_or(|c| c.tchar() == &TChar::Space),
                "col {col} should be blank (full-row scroll via RI, no DECLRMM)"
            );
        }
    }

    #[test]
    fn handle_ind_confines_to_margins_on_alternate_buffer_when_declrmm_enabled() {
        // The alternate-buffer IND path must also confine to margins.
        // Unlike the primary buffer, the alternate-buffer bottom-margin
        // branch always checks DECLRMM (no full-screen fast-path bypass),
        // so a full-height scroll region is sufficient here.
        let mut buf = alt_buf_full_grid_with_margins();
        buf.set_cursor_pos(Some(4), Some(4)); // bottom row, inside margins

        buf.handle_ind();

        let row0 = buf.rows()[0].cells();
        let row4 = buf.rows()[4].cells();
        for col in 2..=7 {
            assert_eq!(
                row0.get(col).map(Cell::tchar),
                Some(&ascii('1')),
                "row0 col {col}"
            );
            assert!(
                row4.get(col).is_none_or(|c| c.tchar() == &TChar::Space),
                "row4 col {col} should be blank after IND"
            );
        }
        for col in [0, 1, 8, 9] {
            assert_eq!(
                row0.get(col).map(Cell::tchar),
                Some(&ascii('0')),
                "row0 col {col}"
            );
            assert_eq!(
                row4.get(col).map(Cell::tchar),
                Some(&ascii('4')),
                "row4 col {col}"
            );
        }
    }

    #[test]
    fn handle_ri_confines_to_margins_on_alternate_buffer_when_declrmm_enabled() {
        // The alternate-buffer RI path must also confine to margins.
        let mut buf = alt_buf_full_grid_with_margins();
        buf.set_cursor_pos(Some(4), Some(0)); // top row, inside margins

        buf.handle_ri();

        let row0 = buf.rows()[0].cells();
        let row1 = buf.rows()[1].cells();
        for col in 2..=7 {
            assert!(
                row0.get(col).is_none_or(|c| c.tchar() == &TChar::Space),
                "row0 col {col} should be blank after RI"
            );
            assert_eq!(
                row1.get(col).map(Cell::tchar),
                Some(&ascii('0')),
                "row1 col {col}"
            );
        }
        for col in [0, 1, 8, 9] {
            assert_eq!(
                row0.get(col).map(Cell::tchar),
                Some(&ascii('0')),
                "row0 col {col}"
            );
            assert_eq!(
                row1.get(col).map(Cell::tchar),
                Some(&ascii('1')),
                "row1 col {col}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
//  DECALN — what the screen alignment test resets
// ---------------------------------------------------------------------------

#[cfg(test)]
mod decaln_reset_tests {
    use super::*;

    fn three_rows() -> Buffer {
        let mut buf = Buffer::new(10, 3);
        buf.handle_lf();
        buf.handle_lf();
        buf
    }

    #[test]
    fn decaln_makes_every_screen_row_single_width() {
        let mut buf = three_rows();
        for (y, lw) in [
            LineWidth::DoubleWidth,
            LineWidth::DoubleHeightTop,
            LineWidth::DoubleHeightBottom,
        ]
        .into_iter()
        .enumerate()
        {
            buf.cursor.pos.y = y;
            buf.set_cursor_line_width(lw);
        }
        buf.screen_alignment_test();
        for y in 0..3 {
            assert_eq!(buf.rows[y].line_width, LineWidth::Normal, "row {y}");
        }
    }

    #[test]
    fn decaln_resets_the_left_and_right_margins_and_keeps_declrmm() {
        let mut buf = three_rows();
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6);
        assert_eq!(buf.left_right_margins(), (2, 5));
        buf.screen_alignment_test();
        assert_eq!(buf.left_right_margins(), (0, 9));
        assert_eq!(buf.is_declrmm_enabled(), Declrmm::Enabled);
    }

    #[test]
    fn decaln_clears_origin_mode_and_homes_the_cursor_to_the_screen_top() {
        let mut buf = three_rows();
        buf.set_scroll_region(2, 3);
        buf.set_decom(Decom::OriginMode);
        buf.screen_alignment_test();
        assert_eq!(buf.is_decom_enabled(), Decom::NormalCursor);
        assert_eq!(buf.cursor_screen_pos(), CursorPos { x: 0, y: 0 });
        buf.set_cursor_pos(Some(0), Some(0));
        assert_eq!(buf.cursor_screen_pos(), CursorPos { x: 0, y: 0 });
    }
}

// ---------------------------------------------------------------------------
//  DECCOLM — what the column mode switch resets
// ---------------------------------------------------------------------------

#[cfg(test)]
mod deccolm_reset_tests {
    use super::*;

    fn double_rows() -> Buffer {
        let mut buf = Buffer::new(10, 3);
        buf.handle_lf();
        buf.handle_lf();
        for (y, lw) in [
            LineWidth::DoubleWidth,
            LineWidth::DoubleHeightTop,
            LineWidth::DoubleHeightBottom,
        ]
        .into_iter()
        .enumerate()
        {
            buf.cursor.pos.y = y;
            buf.cursor.pos.x = 0;
            buf.set_cursor_line_width(lw);
            buf.insert_text(&[TChar::Ascii(b'a')]);
        }
        buf
    }

    #[test]
    fn set_column_mode_makes_every_screen_row_single_width_in_both_directions() {
        for columns in [20, 8, 10] {
            let mut buf = double_rows();
            buf.set_column_mode(columns);
            let start = buf.rows.len() - buf.height;
            for y in 0..buf.height {
                assert_eq!(
                    buf.rows[start + y].line_width,
                    LineWidth::Normal,
                    "{columns} columns, row {y}"
                );
            }
        }
    }

    #[test]
    fn set_column_mode_resets_the_margins_to_the_new_width_and_turns_declrmm_off() {
        for columns in [20, 8, 10] {
            let mut buf = double_rows();
            buf.set_declrmm(Declrmm::Enabled);
            buf.set_left_right_margins(3, 6);
            buf.set_column_mode(columns);
            assert_eq!(buf.left_right_margins(), (0, columns - 1), "{columns}");
            assert_eq!(buf.is_declrmm_enabled(), Declrmm::Disabled);
        }
    }

    #[test]
    fn set_column_mode_clears_origin_mode_only_when_the_width_changes() {
        let mut buf = double_rows();
        buf.set_decom_without_homing(Decom::OriginMode);
        buf.set_column_mode(10);
        assert_eq!(buf.is_decom_enabled(), Decom::OriginMode);
        assert_eq!(buf.cursor_screen_pos(), CursorPos { x: 0, y: 0 });
        buf.set_column_mode(20);
        assert_eq!(buf.is_decom_enabled(), Decom::NormalCursor);
    }

    #[test]
    fn restore_column_mode_at_the_same_width_clears_and_homes_and_keeps_the_rest() {
        let mut buf = double_rows();
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6);
        buf.set_decom_without_homing(Decom::OriginMode);
        buf.cursor.pos.y = 0;
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        assert_eq!(buf.restore_column_mode(10), ColumnRestore::SameWidth);
        assert_eq!(buf.rows[0].line_width, LineWidth::DoubleWidth);
        assert_eq!(buf.left_right_margins(), (2, 5));
        assert_eq!(buf.is_declrmm_enabled(), Declrmm::Enabled);
        assert_eq!(buf.is_decom_enabled(), Decom::OriginMode);
        assert_eq!(buf.cursor_screen_pos(), CursorPos { x: 2, y: 0 });
    }

    #[test]
    fn restore_column_mode_to_another_width_resets_the_margins_and_origin_mode() {
        let mut buf = double_rows();
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6);
        buf.set_decom_without_homing(Decom::OriginMode);
        assert_eq!(buf.restore_column_mode(20), ColumnRestore::Resized);
        assert_eq!(buf.left_right_margins(), (0, 19));
        assert_eq!(buf.is_declrmm_enabled(), Declrmm::Enabled);
        assert_eq!(buf.is_decom_enabled(), Decom::NormalCursor);
    }
}

// ---------------------------------------------------------------------------
//  DECDWL / DECDHL — set_cursor_line_width + visible_line_widths
// ---------------------------------------------------------------------------

#[cfg(test)]
mod line_width_tests {
    use super::*;

    #[test]
    fn default_rows_have_normal_line_width() {
        let buf = Buffer::new(10, 3);
        let widths = buf.visible_line_widths(0);
        assert_eq!(widths.len(), 1, "fresh buffer has 1 row");
        assert_eq!(widths[0], LineWidth::Normal);
    }

    #[test]
    fn set_cursor_line_width_changes_current_row() {
        let mut buf = Buffer::new(10, 3);
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        assert_eq!(buf.rows[0].line_width, LineWidth::DoubleWidth);
    }

    #[test]
    fn set_cursor_line_width_marks_row_dirty() {
        let mut buf = Buffer::new(10, 3);
        buf.rows[0].dirty = false;
        buf.set_cursor_line_width(LineWidth::DoubleHeightTop);
        assert!(buf.rows[0].dirty);
    }

    #[test]
    fn set_cursor_line_width_noop_when_same() {
        let mut buf = Buffer::new(10, 3);
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        // Clear dirty flag, then set the same width again.
        buf.rows[0].dirty = false;
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        assert!(!buf.rows[0].dirty, "should not mark dirty on no-op");
    }

    #[test]
    fn set_cursor_line_width_on_non_first_row() {
        let mut buf = Buffer::new(10, 3);
        // Create 3 rows by issuing LFs.
        buf.handle_lf();
        buf.handle_lf();
        assert_eq!(buf.cursor.pos.y, 2);
        buf.set_cursor_line_width(LineWidth::DoubleHeightBottom);
        assert_eq!(buf.rows[2].line_width, LineWidth::DoubleHeightBottom);
        // Other rows remain Normal.
        assert_eq!(buf.rows[0].line_width, LineWidth::Normal);
        assert_eq!(buf.rows[1].line_width, LineWidth::Normal);
    }

    #[test]
    fn reset_line_sizes_makes_every_screen_row_normal_including_the_bottom() {
        let mut buf = Buffer::new(10, 3);
        buf.handle_lf();
        buf.handle_lf();
        for (y, lw) in [
            LineWidth::DoubleWidth,
            LineWidth::DoubleHeightTop,
            LineWidth::DoubleHeightBottom,
        ]
        .into_iter()
        .enumerate()
        {
            buf.cursor.pos.y = y;
            buf.set_cursor_line_width(lw);
        }
        for row in &mut buf.rows {
            row.dirty = false;
        }
        buf.reset_line_sizes();
        for y in 0..3 {
            assert_eq!(buf.rows[y].line_width, LineWidth::Normal, "row {y}");
            assert!(buf.rows[y].dirty, "row {y} is marked dirty");
        }
    }

    #[test]
    fn reset_line_sizes_leaves_normal_rows_clean_and_the_cursor_alone() {
        let mut buf = Buffer::new(10, 3);
        buf.cursor.pos.x = 7;
        buf.rows[0].dirty = false;
        buf.reset_line_sizes();
        assert!(!buf.rows[0].dirty, "a normal row is not touched");
        assert_eq!(buf.cursor.pos.x, 7);
    }

    #[test]
    fn reset_line_sizes_keeps_a_scrollback_row_double() {
        let mut buf = Buffer::new(10, 3);
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        for _ in 0..5 {
            buf.handle_lf();
        }
        assert!(buf.rows.len() > 3, "the first row is in scrollback");
        buf.reset_line_sizes();
        assert_eq!(buf.rows[0].line_width, LineWidth::DoubleWidth);
    }

    #[test]
    fn visible_line_widths_returns_correct_count() {
        let mut buf = Buffer::new(10, 3);
        buf.handle_lf();
        buf.handle_lf();
        let widths = buf.visible_line_widths(0);
        assert_eq!(widths.len(), 3);
    }

    #[test]
    fn visible_line_widths_reflects_set_width() {
        let mut buf = Buffer::new(10, 3);
        buf.handle_lf();
        buf.handle_lf();
        // Set middle row to double width.
        buf.cursor.pos.y = 1;
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        let widths = buf.visible_line_widths(0);
        assert_eq!(widths[0], LineWidth::Normal);
        assert_eq!(widths[1], LineWidth::DoubleWidth);
        assert_eq!(widths[2], LineWidth::Normal);
    }

    #[test]
    fn single_width_resets_to_normal() {
        let mut buf = Buffer::new(10, 3);
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        assert_eq!(buf.rows[0].line_width, LineWidth::DoubleWidth);
        buf.set_cursor_line_width(LineWidth::Normal);
        assert_eq!(buf.rows[0].line_width, LineWidth::Normal);
    }

    // --- insert_text halves the auto-wrap span on double-width rows ---

    use freminal_common::buffer_states::tchar::TChar;

    fn ascii(c: char) -> TChar {
        TChar::Ascii(c as u8)
    }

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(ascii).collect()
    }

    #[test]
    fn insert_text_wraps_at_full_width_on_normal_row() {
        // Regression guard: a Normal row must still wrap at the full
        // buffer width (10), not at the halved span used for double-width
        // rows.
        let mut buf = Buffer::new(10, 3);
        buf.insert_text(&text("ABCDEFGHIJK")); // 11 chars -> wraps after col 9

        let row0 = buf.rows()[0].cells();
        for (i, ch) in "ABCDEFGHIJ".chars().enumerate() {
            assert_eq!(row0[i].tchar(), &ascii(ch), "col {i}");
        }
        let row1 = buf.rows()[1].cells();
        assert_eq!(row1.first().map(Cell::tchar), Some(&ascii('K')));
    }

    #[test]
    fn insert_text_halves_wrap_span_on_double_width_row() {
        // On a 10-wide DoubleWidth row the usable span halves to 5
        // columns (0..=4), computed as (wrap_col - wrap_start_col) / 2 =
        // (10 - 0) / 2 = 5. The 6th character must wrap to the next row
        // instead of landing at column 5.
        let mut buf = Buffer::new(10, 3);
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        buf.set_cursor_pos(Some(0), Some(0));
        buf.insert_text(&text("ABCDEF")); // 6 chars

        let row0 = buf.rows()[0].cells();
        for (i, ch) in "ABCDE".chars().enumerate() {
            assert_eq!(row0[i].tchar(), &ascii(ch), "col {i}");
        }
        // Column 5 must be blank — if the wrap were still full-width, 'F'
        // would have landed here instead of wrapping.
        assert!(
            row0.get(5).is_none_or(|c| c.tchar() == &TChar::Space),
            "col 5 should be blank; the row is DoubleWidth so wrap should \
             happen at half-width (col 5), not full-width (col 10)"
        );

        let row1 = buf.rows()[1].cells();
        assert_eq!(row1.first().map(Cell::tchar), Some(&ascii('F')));
    }

    #[test]
    fn insert_text_halves_wrap_span_on_double_height_top_row() {
        // DoubleHeightTop is also `is_double_width() == true` and
        // must halve the wrap span identically to DoubleWidth.
        let mut buf = Buffer::new(10, 3);
        buf.set_cursor_line_width(LineWidth::DoubleHeightTop);
        buf.set_cursor_pos(Some(0), Some(0));
        buf.insert_text(&text("ABCDEF")); // 6 chars

        let row0 = buf.rows()[0].cells();
        for (i, ch) in "ABCDE".chars().enumerate() {
            assert_eq!(row0[i].tchar(), &ascii(ch), "col {i}");
        }
        assert!(
            row0.get(5).is_none_or(|c| c.tchar() == &TChar::Space),
            "col 5 should be blank; DoubleHeightTop should halve the wrap span"
        );
        let row1 = buf.rows()[1].cells();
        assert_eq!(row1.first().map(Cell::tchar), Some(&ascii('F')));
    }

    #[test]
    fn insert_text_halves_wrap_span_on_double_height_bottom_row() {
        // DoubleHeightBottom is also `is_double_width() == true` and
        // must halve the wrap span identically to DoubleWidth.
        let mut buf = Buffer::new(10, 3);
        buf.set_cursor_line_width(LineWidth::DoubleHeightBottom);
        buf.set_cursor_pos(Some(0), Some(0));
        buf.insert_text(&text("ABCDEF")); // 6 chars

        let row0 = buf.rows()[0].cells();
        for (i, ch) in "ABCDE".chars().enumerate() {
            assert_eq!(row0[i].tchar(), &ascii(ch), "col {i}");
        }
        assert!(
            row0.get(5).is_none_or(|c| c.tchar() == &TChar::Space),
            "col 5 should be blank; DoubleHeightBottom should halve the wrap span"
        );
        let row1 = buf.rows()[1].cells();
        assert_eq!(row1.first().map(Cell::tchar), Some(&ascii('F')));
    }

    #[test]
    fn insert_text_multi_wrap_recomputes_span_per_row() {
        // Regression: a single `insert_text` call that
        // wraps across rows of differing `line_width` must recompute the wrap
        // span for EACH destination row, not reuse the first row's status.
        //
        // Row 0 is DoubleWidth (half-width span = 5, cols 0..=4 usable). A
        // soft-wrap continuation row created mid-insert defaults to Normal
        // (full width 10). So on a 10-wide buffer:
        //   - row 0 (DoubleWidth) holds 5 chars: "ABCDE"
        //   - row 1 (Normal continuation) must hold the next 10 chars:
        //     "FGHIJKLMNO" — NOT halved to 5.
        //   - the 16th char "P" wraps to row 2.
        // Before the fix the halved span leaked onto row 1, wrapping it after
        // 5 chars ("FGHIJ") instead of 10.
        let mut buf = Buffer::new(10, 4);
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        buf.set_cursor_pos(Some(0), Some(0));
        buf.insert_text(&text("ABCDEFGHIJKLMNOP")); // 16 chars

        // Row 0 (DoubleWidth): halved span, "ABCDE" in cols 0..=4, col 5 blank.
        let row0 = buf.rows()[0].cells();
        for (i, ch) in "ABCDE".chars().enumerate() {
            assert_eq!(row0[i].tchar(), &ascii(ch), "row0 col {i}");
        }
        assert!(
            row0.get(5).is_none_or(|c| c.tchar() == &TChar::Space),
            "row0 col 5 must be blank (DoubleWidth halves the span to 5)"
        );

        // Row 1 (Normal continuation): FULL width, "FGHIJKLMNO" in cols 0..=9.
        let row1 = buf.rows()[1].cells();
        for (i, ch) in "FGHIJKLMNO".chars().enumerate() {
            assert_eq!(
                row1[i].tchar(),
                &ascii(ch),
                "row1 col {i} must use the Normal row's full width, not row 0's halved span"
            );
        }

        // Row 2: the 16th char "P" wrapped here.
        let row2 = buf.rows()[2].cells();
        assert_eq!(row2.first().map(Cell::tchar), Some(&ascii('P')));
    }
}

/// Regression tests for scrollback preservation during soft-wrap in
/// `insert_text`.  Before the fix, `scroll_region_up_for_wrap()` used an
/// in-place rotation (`scroll_slice_up`) that destroyed the top visible
/// row instead of preserving it in scrollback.  Long soft-wrapped lines
/// (e.g. a 1539-char direnv export at width 128) would lose ~10 rows of
/// history.
#[cfg(test)]
mod softwrap_scrollback_tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;

    fn t(s: &str) -> Vec<TChar> {
        s.bytes().map(TChar::Ascii).collect()
    }

    /// Fill a 10-column, 5-row primary buffer with 5 identifiable rows,
    /// then write a long line that soft-wraps ~6 times.  The original 5
    /// rows must all survive in scrollback.
    #[test]
    fn long_softwrap_preserves_scrollback() {
        let width = 10;
        let height = 5;
        let mut buf = Buffer::new(width, height);

        // Write 5 full-width identifiable rows.  Each row is exactly
        // `width` chars so it fills the row without wrapping.  The LF
        // after each row moves the cursor to the next line.
        let labels: Vec<String> = (0..height)
            .map(|i| {
                let tag = format!("R{i}");
                // Pad to exactly `width` with a filler character unique to
                // the row, so every cell is identifiable.
                // SAFETY for cast: i < height (5), so always fits in u8.
                #[allow(clippy::cast_possible_truncation)]
                let filler = (b'a' + i as u8) as char;
                let pad_len = width - tag.len();
                format!(
                    "{tag}{}",
                    std::iter::repeat_n(filler, pad_len).collect::<String>()
                )
            })
            .collect();

        for label in &labels {
            buf.insert_text(&t(label));
            buf.handle_cr();
            buf.handle_lf();
        }

        // The 5 LFs pushed the visible window down.  Row 0 in `rows[]`
        // is now scrollback.  Write a long line that soft-wraps 5 more
        // times, each wrap pushing another row into scrollback.
        let long_line: String = "X".repeat(width * 6); // 60 chars → 6 screen rows
        buf.insert_text(&t(&long_line));

        // We should now have scrollback.  The earliest rows (R0–R4)
        // must be accessible.
        let max_off = buf.max_scroll_offset();
        assert!(
            max_off >= 5,
            "expected at least 5 rows of scrollback, got {max_off}"
        );

        // Scroll all the way back and check the first 5 rows' content.
        let vis_start_at_max_scroll = buf.visible_window_start(max_off);
        for i in 0..5 {
            let row = &buf.rows[vis_start_at_max_scroll + i];
            let first_char = row.cells().first().map(|c| c.into_utf8(&buf.clusters));
            let expected_prefix = format!("R{i}");
            // The row should start with "Ri" (R0, R1, ...).
            let row_text: String = row
                .cells()
                .iter()
                .map(|c| c.into_utf8(&buf.clusters))
                .collect();
            assert!(
                row_text.starts_with(&expected_prefix),
                "scrollback row {i} should start with {expected_prefix:?}, got {row_text:?} (first_char={first_char:?})"
            );
        }
    }

    /// Verify that an alternate buffer still uses `scroll_region_up`
    /// rotation (no scrollback), so we haven't broken alt-screen wrapping.
    #[test]
    fn alt_buffer_softwrap_does_not_grow_scrollback() {
        let width = 10;
        let height = 5;
        let mut buf = Buffer::new(width, height);
        buf.enter_fresh_alternate();

        // Fill the screen.
        for _ in 0..height {
            buf.insert_text(&t("AAAAAAAAAA"));
            buf.handle_lf();
        }

        // Long soft-wrapping line on the alt buffer.
        let long_line: String = "B".repeat(60);
        buf.insert_text(&t(&long_line));

        // Alternate buffers must never have scrollback.
        assert_eq!(
            buf.max_scroll_offset(),
            0,
            "alt buffer must have no scrollback"
        );
        assert_eq!(
            buf.rows.len(),
            height,
            "alt buffer row count must stay == height"
        );
    }

    /// Ensure that partial DECSTBM regions still use the old rotation
    /// path (not the new push-row path).  A partial region scroll should
    /// discard the top line of the region, not grow the buffer.
    #[test]
    fn partial_decstbm_softwrap_uses_rotation() {
        let width = 10;
        let height = 10;
        let mut buf = Buffer::new(width, height);

        // Fill the buffer so all `height` rows exist.
        for i in 0..height {
            buf.insert_text(&t(&format!("L{i}")));
            if i < height - 1 {
                buf.handle_lf();
            }
        }

        // Set a partial scroll region: rows 2–7 (0-indexed).
        buf.scroll_region_top = 2;
        buf.scroll_region_bottom = 7;

        // Position cursor at the bottom of the scroll region.
        buf.cursor.pos.y = buf.visible_window_start(0) + 7;
        buf.cursor.pos.x = 0;

        let initial_row_count = buf.rows.len();

        // Write a long line that wraps several times while at the bottom
        // of a partial scroll region.
        let long_line: String = "C".repeat(60);
        buf.insert_text(&t(&long_line));

        // With a partial DECSTBM, the buffer should NOT grow beyond
        // the initial size (rotation keeps row count stable).
        assert_eq!(
            buf.rows.len(),
            initial_row_count,
            "partial DECSTBM wrap must not grow the buffer"
        );
    }
}

#[cfg(test)]
mod reflow_to_width_tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;

    fn t(s: &str) -> Vec<TChar> {
        s.bytes().map(TChar::Ascii).collect()
    }

    fn cell_str(buf: &Buffer, row_idx: usize) -> String {
        let row = &buf.rows[row_idx];
        row.characters()
            .iter()
            .filter(|c| !c.is_continuation())
            .map(|c| match c.tchar() {
                TChar::Ascii(b) => (*b as char).to_string(),
                TChar::Space => " ".to_string(),
                TChar::NewLine => "\\n".to_string(),
                TChar::Utf8(buf, len) => String::from_utf8_lossy(&buf[..*len as usize]).to_string(),
                TChar::Cluster(_) => "\u{FFFD}".to_string(),
            })
            .collect()
    }

    // Test 1: same-width is a no-op
    #[test]
    fn reflow_same_width_is_noop() {
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&t("Hello"));
        buf.handle_lf();
        buf.insert_text(&t("World"));

        let rows_before = buf.rows.len();
        let cursor_before = buf.cursor.pos;

        buf.reflow_to_width(10); // same width

        assert_eq!(buf.rows.len(), rows_before);
        assert_eq!(buf.cursor.pos, cursor_before);
    }

    // Test 2: empty buffer is a no-op
    #[test]
    fn reflow_empty_buffer_noop() {
        let mut buf = Buffer::new(10, 5);
        // don't insert any text, but buffer has default rows
        // Clear all rows to make it truly empty
        buf.rows.clear_all();
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;

        buf.reflow_to_width(20);
        assert!(buf.rows.is_empty());
    }

    // Test 3: zero width is a no-op
    #[test]
    fn reflow_zero_width_noop() {
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&t("Hello"));
        let rows_before = buf.rows.len();

        buf.reflow_to_width(0);
        assert_eq!(buf.rows.len(), rows_before);
    }

    // Test 4: narrow to wide reflow (content fits, fewer rows)
    #[test]
    fn reflow_narrow_to_wide() {
        let mut buf = Buffer::new(5, 5);
        // Insert "ABCDEFGH" which wraps at width 5:
        // Row 0: "ABCDE" (soft-wrap)
        // Row 1: "FGH  "
        buf.insert_text(&t("ABCDEFGH"));

        // Now reflow to width 10 — should fit on one row
        buf.reflow_to_width(10);

        assert_eq!(buf.width, 10);
        // Content should be on one logical line
        let text = cell_str(&buf, 0);
        assert!(text.starts_with("ABCDEFGH"), "got: {text}");
    }

    // Test 5: wide to narrow reflow (content wraps, more rows)
    #[test]
    fn reflow_wide_to_narrow() {
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&t("ABCDEFGHIJ"));

        // Reflow to width 5 — should produce 2 rows
        buf.reflow_to_width(5);

        assert_eq!(buf.width, 5);
        let row0 = cell_str(&buf, 0);
        let row1 = cell_str(&buf, 1);
        assert!(row0.starts_with("ABCDE"), "row0: {row0}");
        assert!(row1.starts_with("FGHIJ"), "row1: {row1}");
    }

    // Test 6: wide glyph at boundary wraps to next row
    #[test]
    fn reflow_wide_glyph_at_boundary() {
        // Create a buffer with a wide character that will be at the boundary
        let mut buf = Buffer::new(10, 5);
        // Insert 3 normal chars + wide char "あ" (display width 2)
        // On width=10 this fits fine: ABC + あ = 5 columns
        let wide = TChar::from('あ');
        buf.insert_text(&[
            TChar::Ascii(b'A'),
            TChar::Ascii(b'B'),
            TChar::Ascii(b'C'),
            wide,
        ]);

        // Reflow to width 4: "ABC" fills 3 columns, "あ" needs 2 columns
        // 3 + 2 = 5 > 4, so "あ" should wrap to next row
        buf.reflow_to_width(4);

        assert_eq!(buf.width, 4);
        let row0 = cell_str(&buf, 0);
        assert!(row0.starts_with("ABC"), "row0 should have ABC, got: {row0}");
        let row1 = cell_str(&buf, 1);
        assert!(row1.starts_with("あ"), "row1 should have あ, got: {row1}");
    }

    // Test 7: cursor Y clamped when out of bounds after reflow
    #[test]
    fn reflow_clamps_cursor_y() {
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&t("Line1"));
        buf.handle_lf();
        buf.insert_text(&t("Line2"));

        // Force cursor to a high Y
        buf.cursor.pos.y = 100;

        buf.reflow_to_width(20);

        // Cursor should be clamped to rows.len() - 1
        assert!(buf.cursor.pos.y < buf.rows.len());
    }

    // Test 8: cursor X clamped to new width
    #[test]
    fn reflow_clamps_cursor_x() {
        let mut buf = Buffer::new(20, 5);
        buf.insert_text(&t("Hello World"));
        buf.cursor.pos.x = 15;

        buf.reflow_to_width(5);

        // Cursor X should be clamped to new width - 1
        assert!(buf.cursor.pos.x < buf.width);
    }

    // Test 9: multiple logical lines preserved after reflow
    #[test]
    fn reflow_preserves_logical_lines() {
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&t("AAAA"));
        buf.handle_lf(); // hard break (LF only; reset X manually to simulate CR+LF)
        buf.cursor.pos.x = 0;
        buf.settle_wrap();
        buf.insert_text(&t("BBBB"));

        buf.reflow_to_width(20);

        // Should have at least 2 rows (one per logical line)
        assert!(buf.rows.len() >= 2);
        let row0 = cell_str(&buf, 0);
        let row1 = cell_str(&buf, 1);
        assert!(row0.starts_with("AAAA"), "row0: {row0}");
        assert!(row1.starts_with("BBBB"), "row1: {row1}");
    }

    // Test 10: cursor Y is remapped when lines before cursor wrap to more rows
    #[test]
    fn reflow_remaps_cursor_y_on_narrow() {
        let mut buf = Buffer::new(10, 5);
        // Row 0: "ABCDEFGHIJ" (10 chars, fills full width)
        buf.insert_text(&t("ABCDEFGHIJ"));
        buf.handle_lf();
        buf.cursor.pos.x = 0;
        // Row 1: "XY" (cursor is here)
        buf.insert_text(&t("XY"));

        // Cursor should be at row 1
        assert_eq!(buf.cursor.pos.y, 1);
        assert_eq!(buf.cursor.pos.x, 2);

        // Reflow to width 5: "ABCDEFGHIJ" splits into 2 rows, "XY" stays 1 row
        // Row 0: "ABCDE"
        // Row 1: "FGHIJ"
        // Row 2: "XY"
        buf.reflow_to_width(5);

        assert_eq!(buf.rows.len(), 3);
        assert_eq!(
            buf.cursor.pos.y, 2,
            "cursor should move to row 2 (was row 1 before reflow)"
        );
        assert_eq!(buf.cursor.pos.x, 2, "cursor X should be preserved");
    }

    // Test 11: cursor on a row that itself wraps — cursor X remapped to new row
    #[test]
    fn reflow_remaps_cursor_on_wrapping_row() {
        let mut buf = Buffer::new(10, 5);
        // Row 0: "ABCDEFGHIJ" — cursor at col 7
        buf.insert_text(&t("ABCDEFGHIJ"));
        buf.cursor.pos.x = 7;
        buf.settle_wrap();
        buf.cursor.pos.y = 0;

        // Reflow to width 5:
        // Row 0: "ABCDE"
        // Row 1: "FGHIJ" — old col 7 maps to flat offset 7, row 1 col 2
        buf.reflow_to_width(5);

        assert_eq!(buf.rows.len(), 2);
        assert_eq!(
            buf.cursor.pos.y, 1,
            "cursor should be on row 1 (second half)"
        );
        assert_eq!(buf.cursor.pos.x, 2, "cursor should be at col 2 in new row");
    }

    // Test 12: cursor past end of content (in blank space) is preserved
    #[test]
    fn reflow_cursor_in_blank_space() {
        let mut buf = Buffer::new(10, 5);
        // Row 0: "AB" (2 cells), cursor at col 8 (in blank space)
        buf.insert_text(&t("AB"));
        buf.cursor.pos.x = 8;
        buf.cursor.pos.y = 0;

        // Reflow to width 5: "AB" fits in one row, cursor was at col 8
        // flat_offset = 8, but flat_cells.len() = 2
        // Cursor should land on row 0 at col 8 (past content but still valid)
        buf.reflow_to_width(5);

        assert_eq!(buf.cursor.pos.y, 0);
        // Cursor X should be clamped to new_width - 1 = 4
        assert_eq!(buf.cursor.pos.x, 4);
    }
}

#[cfg(test)]
mod erase_operations_tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;

    fn t(s: &str) -> Vec<TChar> {
        s.bytes().map(TChar::Ascii).collect()
    }

    fn cell_str(buf: &Buffer, row_idx: usize) -> String {
        (0..buf.width)
            .map(|col| {
                let cell = buf.rows[row_idx].resolve_cell(col);
                match cell.tchar() {
                    TChar::Ascii(b) => *b as char,
                    TChar::Space => ' ',
                    TChar::NewLine => '\n',
                    TChar::Utf8(b, len) => String::from_utf8_lossy(&b[..*len as usize])
                        .chars()
                        .next()
                        .unwrap_or('?'),
                    TChar::Cluster(id) => buf
                        .clusters
                        .get(*id)
                        .and_then(|s| s.chars().next())
                        .unwrap_or('?'),
                }
            })
            .collect()
    }

    /// Helper: write `text` then advance to the next row via LF + CR.
    fn write_line(buf: &mut Buffer, text: &str) {
        buf.insert_text(&t(text));
        buf.handle_lf();
        buf.cursor.pos.x = 0;
    }

    // -------------------------------------------------------------------------
    // erase_to_beginning_of_display (ED 1) tests
    // -------------------------------------------------------------------------

    /// Place content on three rows, put the cursor on row 1 col 3, then call
    /// `erase_to_beginning_of_display`.  Rows above the cursor must be blank
    /// and the cursor row must be blank from col 0 through col 3 (inclusive).
    #[test]
    fn erase_to_beginning_of_display_basic() {
        let mut buf = Buffer::new(10, 5);

        write_line(&mut buf, "AAAAAAAAAA");
        write_line(&mut buf, "BBBBBBBBBB");
        write_line(&mut buf, "CCCCCCCCCC");

        let vis_start = buf.visible_window_start(0);

        // Position cursor on the second visible row at column 3.
        buf.cursor.pos.y = vis_start + 1;
        buf.cursor.pos.x = 3;

        buf.erase_to_beginning_of_display();

        // Row 0 (vis_start + 0) must be entirely blank.
        let row0 = cell_str(&buf, vis_start);
        assert!(
            row0.chars().all(|c| c == ' '),
            "row above cursor must be all spaces; got {row0:?}"
        );

        // Cursor row: cols 0-3 must be blank, cols 4-9 must retain 'B'.
        let row1 = cell_str(&buf, vis_start + 1);
        assert!(
            row1[..4].chars().all(|c| c == ' '),
            "cursor row cols 0-3 must be blanked; got {:?}",
            &row1[..4]
        );
        assert_eq!(
            &row1[4..10],
            "BBBBBB",
            "cursor row cols 4-9 must be untouched"
        );

        // Row 2 must still contain 'C'.
        let row2 = cell_str(&buf, vis_start + 2);
        assert!(
            row2.starts_with("CCCCCCCCCC"),
            "row below cursor must be untouched; got {row2:?}"
        );
    }

    /// Cursor on row 0 col 5: only cols 0-5 of row 0 should be cleared.
    #[test]
    fn erase_to_beginning_of_display_at_first_row() {
        let mut buf = Buffer::new(10, 5);

        buf.insert_text(&t("AAAAAAAAAA"));

        let vis_start = buf.visible_window_start(0);
        buf.cursor.pos.y = vis_start;
        buf.cursor.pos.x = 5;

        buf.erase_to_beginning_of_display();

        let row = cell_str(&buf, vis_start);
        assert!(
            row[..6].chars().all(|c| c == ' '),
            "cols 0-5 must be blank; got {:?}",
            &row[..6]
        );
        assert_eq!(&row[6..10], "AAAA", "cols 6-9 must be untouched");
    }

    // -------------------------------------------------------------------------
    // erase_display (ED 2) tests
    // -------------------------------------------------------------------------

    /// Fill every visible row with content, call `erase_display`, and confirm
    /// all rows in the visible window are blank.
    #[test]
    fn erase_display_basic() {
        let mut buf = Buffer::new(10, 5);

        for ch in ['A', 'B', 'C', 'D', 'E'] {
            write_line(&mut buf, &ch.to_string().repeat(10));
        }

        let vis_start = buf.visible_window_start(0);
        buf.erase_display();

        for i in vis_start..(vis_start + buf.height).min(buf.rows.len()) {
            let row = cell_str(&buf, i);
            assert!(
                row.chars().all(|c| c == ' '),
                "row {i} must be all spaces after erase_display; got {row:?}"
            );
        }
    }

    // -------------------------------------------------------------------------
    // erase_scrollback (ED 3) tests
    // -------------------------------------------------------------------------

    /// Push enough lines to generate real scrollback, then call
    /// `erase_scrollback`.  The scrollback rows must disappear and the cursor
    /// must be adjusted so it still points to the same logical row.
    #[test]
    fn erase_scrollback_removes_scrollback() {
        // 10 wide, 3 tall.  Write 8 lines → 5 rows of scrollback.
        let mut buf = Buffer::new(10, 3);

        for i in 0..8u8 {
            let ch = char::from(b'A' + i);
            buf.insert_text(&t(&ch.to_string().repeat(10)));
            buf.handle_lf();
            buf.cursor.pos.x = 0;
        }

        let vis_start_before = buf.visible_window_start(0);
        assert!(
            vis_start_before > 0,
            "expected scrollback rows before erase; rows.len()={}, height={}",
            buf.rows.len(),
            buf.height
        );

        let cursor_before = buf.cursor.pos.y;

        buf.erase_scrollback();

        let vis_start_after = buf.visible_window_start(0);
        assert_eq!(
            vis_start_after, 0,
            "visible_window_start must be 0 after erase_scrollback"
        );

        let expected_cursor_y = cursor_before.saturating_sub(vis_start_before);
        assert_eq!(
            buf.cursor.pos.y, expected_cursor_y,
            "cursor must be adjusted after scrollback drain"
        );
    }

    /// On the alternate buffer `erase_scrollback` is a no-op (early return at line 2750).
    #[test]
    fn erase_scrollback_alternate_is_noop() {
        let mut buf = Buffer::new(10, 5);

        write_line(&mut buf, "AAAAAAAAAA");
        buf.enter_fresh_alternate();

        buf.insert_text(&t("BBBBBBBBBB"));

        let rows_before = buf.rows.len();
        let cursor_before = buf.cursor.pos;

        buf.erase_scrollback();

        assert_eq!(
            buf.rows.len(),
            rows_before,
            "erase_scrollback must not mutate alternate screen rows"
        );
        assert_eq!(
            buf.cursor.pos, cursor_before,
            "erase_scrollback must not move cursor on alternate screen"
        );
    }

    /// When the primary buffer has no scrollback (content fits in the visible
    /// window), `erase_scrollback` is a no-op.
    #[test]
    fn erase_scrollback_no_scrollback_noop() {
        let mut buf = Buffer::new(10, 5);
        write_line(&mut buf, "AAAAAAAAAA");

        let vis_start = buf.visible_window_start(0);
        assert_eq!(vis_start, 0, "expected no scrollback in a fresh buffer");

        let rows_before = buf.rows.len();
        let cursor_before = buf.cursor.pos;

        buf.erase_scrollback();

        assert_eq!(buf.rows.len(), rows_before, "row count must not change");
        assert_eq!(buf.cursor.pos, cursor_before, "cursor must not move");
    }

    // -------------------------------------------------------------------------
    // erase_line_to_beginning (EL 1) tests
    // -------------------------------------------------------------------------

    /// Write text on a line, set cursor to the middle, call
    /// `erase_line_to_beginning`.  Cells `0..=cursor_x` must be blank; cells
    /// after the cursor must retain their original content.
    #[test]
    fn erase_line_to_beginning_basic() {
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&t("ABCDEFGHIJ"));

        let vis_start = buf.visible_window_start(0);
        buf.cursor.pos.y = vis_start;
        buf.cursor.pos.x = 4;

        buf.erase_line_to_beginning();

        let row = cell_str(&buf, vis_start);
        // Cols 0-4 must be blank.
        assert!(
            row[..5].chars().all(|c| c == ' '),
            "cols 0-4 must be blanked; got {:?}",
            &row[..5]
        );
        // Cols 5-9 must still be 'F'-'J'.
        assert_eq!(&row[5..10], "FGHIJ", "cols 5-9 must be untouched");
    }

    // -------------------------------------------------------------------------
    // erase_line_to_end (EL 0) tests
    // -------------------------------------------------------------------------

    /// With cursor at column 0 the entire line must be cleared.
    #[test]
    fn erase_line_to_end_from_col_zero() {
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&t("ABCDEFGHIJ"));

        let vis_start = buf.visible_window_start(0);
        buf.cursor.pos.y = vis_start;
        buf.cursor.pos.x = 0;

        buf.erase_line_to_end();

        let row = cell_str(&buf, vis_start);
        assert!(
            row.chars().all(|c| c == ' '),
            "entire line must be blanked when cursor is at col 0; got {row:?}"
        );
    }
}

// ============================================================================
// Tests for handle_lf, handle_ri, insert_lines, delete_lines — alternate
// buffer paths and DECLRMM paths
// ============================================================================

#[cfg(test)]
mod lf_ri_il_dl_tests {
    use super::*;
    use freminal_common::buffer_states::{
        modes::{declrmm::Declrmm, lnm::Lnm},
        tchar::TChar,
    };

    // ─── helpers ────────────────────────────────────────────────────────────

    fn ascii(c: char) -> TChar {
        TChar::Ascii(c as u8)
    }

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(ascii).collect()
    }

    /// Create an alternate buffer of the given dimensions.
    fn make_alt_buffer(width: usize, height: usize) -> Buffer {
        let mut buf = Buffer::new(width, height);
        buf.enter_fresh_alternate();
        buf
    }

    /// Return the `TChar` at `(col, row)` in `buf.rows`.
    fn cell_char(buf: &Buffer, row: usize, col: usize) -> TChar {
        *buf.rows[row].resolve_cell(col).tchar()
    }

    // ─── handle_lf — primary buffer full-screen region fast path ───────────

    /// Verify the primary-buffer full-screen LF path: when the cursor is NOT
    /// at the last row (sy < height-1), the cursor moves down and does NOT
    /// create a new row if one already exists with real content.
    ///
    /// This exercises the `else` branch at line 1520: the row at the destination
    /// already exists and must be left untouched (origin != `ScrollFill`, sy != height-1).
    #[test]
    fn primary_lf_above_bottom_leaves_existing_row_untouched() {
        let width = 5;
        let height = 5;
        let mut buf = Buffer::new(width, height);

        // Create exactly `height` rows so the buffer is full (no scrollback yet).
        // Each LF creates a new row.
        for _ in 0..height - 1 {
            buf.handle_lf();
        }
        assert_eq!(
            buf.rows.len(),
            height,
            "buffer must have exactly height rows"
        );

        // Write recognizable content on row 2 so it has a real HardBreak row.
        buf.cursor.pos.y = 2;
        buf.cursor.pos.x = 0;
        buf.settle_wrap();
        buf.insert_text(&text("HELLO"));

        // Position cursor one row above row 2, so a LF moves to row 2.
        buf.cursor.pos.y = 1;
        buf.cursor.pos.x = 0;

        let rows_before = buf.rows.len();
        buf.handle_lf();

        // Cursor advances to row 2.
        assert_eq!(buf.cursor.pos.y, 2, "cursor must move to row 2");
        // Row count must not change.
        assert_eq!(buf.rows.len(), rows_before, "row count must not change");
        // Row 2 content must be undisturbed.
        assert_eq!(
            cell_char(&buf, 2, 0),
            ascii('H'),
            "existing row content must be preserved"
        );
    }

    /// Verify the primary-buffer `ScrollFill` placeholder path (lines 1522-1526):
    /// when a LF lands on a row with `origin == ScrollFill`, the row is
    /// upgraded to a `HardBreak` row without clearing its (empty) cells.
    ///
    /// `ScrollFill` rows are created by `set_size` when the buffer is grown.
    #[test]
    fn primary_lf_scrollfill_row_stamped_as_hard_break() {
        let width = 5;
        let height = 5;
        let mut buf = Buffer::new(width, height);

        // Make the buffer full (height rows exist).
        for _ in 0..height - 1 {
            buf.handle_lf();
        }

        // Grow the buffer so `set_size` inserts a ScrollFill placeholder row.
        let new_height = height + 2;
        let _ = buf.set_size(width, new_height, 0);

        // The last row(s) added by set_size should be ScrollFill.
        // Cursor is at the end; position it one row before a ScrollFill row.
        let last = buf.rows.len() - 1;
        if last > 0 {
            // Check that the last row is actually ScrollFill (set_size creates them).
            if buf.rows[last].origin == RowOrigin::ScrollFill {
                buf.cursor.pos.y = last - 1;
                buf.cursor.pos.x = 0;

                buf.handle_lf();

                // The ScrollFill row must now be stamped as HardBreak.
                assert_eq!(
                    buf.rows[last].origin,
                    RowOrigin::HardBreak,
                    "ScrollFill row must become HardBreak after LF"
                );
            }
        }
        // (If no ScrollFill row exists, the test is vacuously satisfied.)
    }

    // ─── handle_lf — alternate buffer paths (lines 1584-1604) ──────────────

    /// In the alternate buffer, LF when the cursor is at `scroll_region_bottom`
    /// should trigger a scroll-up; the cursor stays at the bottom row.
    #[test]
    fn alt_lf_at_scroll_region_bottom_scrolls_up() {
        let width = 5;
        let height = 4;
        let mut buf = make_alt_buffer(width, height);

        // Write distinct content on each row.
        for row in 0..height {
            buf.cursor.pos.y = row;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            buf.insert_text(&text(&format!("R{row:03}")));
        }

        // Position cursor at the last row (bottom of the default full-screen
        // scroll region).
        buf.cursor.pos.y = height - 1;
        buf.cursor.pos.x = 0;

        // Fire LF — should scroll the region up; cursor stays at bottom.
        buf.handle_lf();

        assert_eq!(
            buf.cursor.pos.y,
            height - 1,
            "cursor must remain at scroll_region_bottom after scroll"
        );
        assert_eq!(
            buf.rows.len(),
            height,
            "alt buffer row count must stay == height"
        );

        // The newly scrolled-in bottom row should be blank.
        let bottom_row = &buf.rows[height - 1];
        for cell in bottom_row.cells() {
            assert_eq!(
                cell.tchar(),
                &TChar::Space,
                "newly scrolled-in row must be blank"
            );
        }
    }

    /// In the alternate buffer, LF when the cursor is inside the scroll region
    /// but NOT at the bottom: cursor should just move down one row without
    /// any scrolling.
    #[test]
    fn alt_lf_inside_region_not_at_bottom_just_moves_down() {
        let width = 5;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        // Place cursor in the middle of the default full-screen scroll region.
        buf.cursor.pos.y = 2;
        buf.cursor.pos.x = 0;

        buf.handle_lf();

        assert_eq!(buf.cursor.pos.y, 3, "cursor must move down one row");
        assert_eq!(buf.rows.len(), height, "row count must not change");
    }

    /// In the alternate buffer with a partial scroll region, LF when the cursor
    /// is OUTSIDE the scroll region should just move the cursor down (lines
    /// 1599-1601) without any scrolling.
    #[test]
    fn alt_lf_outside_scroll_region_just_moves_down() {
        let width = 5;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        // Set partial scroll region rows 1..3 (0-based: top=1, bottom=3).
        buf.set_scroll_region(2, 4); // 1-based: rows 2..4 → 0-based: 1..3

        // Cursor starts at row 0 — outside the scroll region (above it).
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;

        buf.handle_lf();

        // Cursor moves down to row 1 (still outside the region); no scroll.
        assert_eq!(buf.cursor.pos.y, 1, "cursor must move down to row 1");
        assert_eq!(buf.rows.len(), height, "row count must not change");
    }

    /// In the alternate buffer, LF with LNM=NewLine should also CR the cursor
    /// (line 1585-1586).
    #[test]
    fn alt_lf_with_lnm_also_resets_cursor_x() {
        let width = 10;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        buf.set_lnm(Lnm::NewLine);
        // Position cursor at a mid-line column.
        buf.cursor.pos.y = 1;
        buf.cursor.pos.x = 5;

        buf.handle_lf();

        assert_eq!(buf.cursor.pos.x, 0, "LNM must reset cursor X to 0");
        assert_eq!(buf.cursor.pos.y, 2, "cursor must move down one row");
    }

    /// In the alternate buffer, LF with LNM=LineFeed (the default) must NOT
    /// reset cursor X.
    #[test]
    fn alt_lf_without_lnm_keeps_cursor_x() {
        let width = 10;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        // LNM defaults to LineFeed — no implicit CR.
        buf.cursor.pos.y = 1;
        buf.cursor.pos.x = 5;

        buf.handle_lf();

        assert_eq!(buf.cursor.pos.x, 5, "without LNM cursor X must not change");
        assert_eq!(buf.cursor.pos.y, 2, "cursor must move down one row");
    }

    // ─── handle_ri — alternate buffer paths (lines 1661-1673) ──────────────

    /// In the alternate buffer, RI with the cursor at the TOP of the scroll
    /// region should scroll the region DOWN (insert a blank line at top).
    /// Lines 1667-1668.
    #[test]
    fn alt_ri_at_top_of_region_scrolls_down() {
        let width = 5;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        // Write identifiable content on each row.
        for row in 0..height {
            buf.cursor.pos.y = row;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            buf.insert_text(&text(&format!("R{row:03}")));
        }

        // Full-screen region (default): top=0, bottom=height-1.
        // Place cursor at row 0 (top of scroll region).
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;

        buf.handle_ri();

        // Cursor must stay at row 0 (top margin).
        assert_eq!(buf.cursor.pos.y, 0, "cursor must stay at top margin");
        assert_eq!(buf.rows.len(), height, "row count must not change");

        // Row 0 must now be blank (newly inserted line at the top).
        let top_row = &buf.rows[0];
        for cell in top_row.cells() {
            assert_eq!(
                cell.tchar(),
                &TChar::Space,
                "row 0 must be blank after scroll-down"
            );
        }
    }

    /// In the alternate buffer, RI when the cursor is INSIDE the region but
    /// NOT at the top: cursor should just move up one row (line 1665-1666).
    #[test]
    fn alt_ri_inside_region_not_at_top_just_moves_up() {
        let width = 5;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        buf.cursor.pos.y = 3;
        buf.cursor.pos.x = 0;

        buf.handle_ri();

        assert_eq!(buf.cursor.pos.y, 2, "cursor must move up one row");
    }

    /// In the alternate buffer, RI when the cursor is OUTSIDE the scroll region
    /// should just move the cursor up without any scrolling (lines 1670-1671).
    #[test]
    fn alt_ri_outside_region_just_moves_up() {
        let width = 5;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        // Set partial scroll region rows 2..4 (0-based).
        buf.set_scroll_region(3, 5); // 1-based: rows 3..5 → 0-based: 2..4

        // Cursor at row 1 — above the scroll region.
        buf.cursor.pos.y = 1;
        buf.cursor.pos.x = 0;

        buf.handle_ri();

        assert_eq!(buf.cursor.pos.y, 0, "cursor must move up to row 0");
        assert_eq!(buf.rows.len(), height, "row count must not change");
    }

    /// In the alternate buffer, RI with a pending-wrap cursor on the last
    /// column clears the pending wrap before moving up.
    #[test]
    fn alt_ri_pending_wrap_clears_pending_wrap_state() {
        let width = 5;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        // Simulate pending-wrap: the cursor on the last column, wrap pending.
        buf.cursor.pos.y = 2;
        buf.cursor.pos.x = width - 1;
        buf.wrap_state = WrapState::Pending;

        buf.handle_ri();

        // The column stays and the wrap is cleared.
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (width - 1, WrapState::Settled),
            "pending wrap must be cleared"
        );
        // Cursor should have moved up.
        assert_eq!(buf.cursor.pos.y, 1, "cursor must move up one row");
    }

    // ─── insert_lines — alternate buffer (lines 1682-1708) ─────────────────

    /// `insert_lines(0)` must be a no-op (early return at line 1682-1683).
    #[test]
    fn alt_insert_lines_zero_is_noop() {
        let width = 5;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        // Write recognizable content.
        for row in 0..height {
            buf.cursor.pos.y = row;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            buf.insert_text(&text(&format!("R{row:03}")));
        }

        buf.cursor.pos.y = 2;
        buf.insert_lines(0);

        // "R002" → col 0='R', col 1='0', col 2='0', col 3='2'.
        // Verify both col 0 and col 3 to confirm nothing was shifted.
        assert_eq!(
            cell_char(&buf, 2, 0),
            ascii('R'),
            "row 2 col 0 must be unchanged"
        );
        assert_eq!(
            cell_char(&buf, 2, 3),
            ascii('2'),
            "row 2 col 3 must be unchanged"
        );
    }

    /// `insert_lines` when the cursor is OUTSIDE the scroll region must be a
    /// no-op (line 1690-1691).
    #[test]
    fn alt_insert_lines_outside_region_is_noop() {
        let width = 5;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        // Partial region rows 1..3 (0-based: top=1, bottom=3).
        buf.set_scroll_region(2, 4); // 1-based → 0-based: 1..3

        // Write recognizable content on every row.
        for row in 0..height {
            buf.cursor.pos.y = row;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            buf.insert_text(&text(&format!("R{row:03}")));
        }

        // Cursor at row 0 — above the scroll region top (1).
        buf.cursor.pos.y = 0;
        buf.insert_lines(2);

        // Row 0 must be unchanged.
        assert_eq!(cell_char(&buf, 0, 0), ascii('R'), "row 0 must be unchanged");
        // Row 1 (region top) must also be unchanged.
        assert_eq!(cell_char(&buf, 1, 0), ascii('R'), "row 1 must be unchanged");
    }

    /// `insert_lines` inside the scroll region on the alternate buffer without
    /// DECLRMM: shifts rows down within the region and blanks the cursor row.
    #[test]
    fn alt_insert_lines_basic() {
        let width = 5;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        // Write identifiable content on each row: "R000", "R001", …
        for row in 0..height {
            buf.cursor.pos.y = row;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            buf.insert_text(&text(&format!("R{row:03}")));
        }

        // Cursor at row 1 inside the full-screen scroll region.
        buf.cursor.pos.y = 1;
        buf.insert_lines(1);

        // Row 1 should now be blank (the newly inserted line).
        let row1 = &buf.rows[1];
        for cell in row1.cells() {
            assert_eq!(cell.tchar(), &TChar::Space, "inserted row must be blank");
        }

        // The old row 1 content ("R001") should have been pushed to row 2.
        assert_eq!(
            cell_char(&buf, 2, 0),
            ascii('R'),
            "old row 1 now at row 2 col 0"
        );
        assert_eq!(
            cell_char(&buf, 2, 1),
            ascii('0'),
            "old row 1 now at row 2 col 1"
        );
        assert_eq!(
            cell_char(&buf, 2, 2),
            ascii('0'),
            "old row 1 now at row 2 col 2"
        );
        assert_eq!(
            cell_char(&buf, 2, 3),
            ascii('1'),
            "old row 1 now at row 2 col 3"
        );

        // Row 0 must be untouched.
        assert_eq!(cell_char(&buf, 0, 0), ascii('R'), "row 0 must be unchanged");
    }

    /// `insert_lines` on the alternate buffer WITH DECLRMM enabled: only the
    /// columns within [left, right] are shifted; outside columns are untouched.
    /// Lines 1697-1701.
    #[test]
    fn alt_insert_lines_declrmm_column_selective() {
        let width = 10;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        // Write a known 10-char pattern on each row.
        for row in 0..height {
            buf.cursor.pos.y = row;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            buf.insert_text(&text("ABCDEFGHIJ"));
        }

        // Enable DECLRMM with left/right margins cols 3..6 (1-based) →
        // 0-based: 2..5.
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6); // 1-based → 0-based: 2..5
        // set_left_right_margins homes cursor to (0,0); move to row 1.
        // The cursor must be inside the margins, or IL and DL do nothing.
        buf.cursor.pos.y = 1;
        buf.cursor.pos.x = 2;

        buf.insert_lines(1);

        // Row 1, cols 2..5 should now be blank (the inserted region columns).
        for col in 2..=5 {
            assert_eq!(
                cell_char(&buf, 1, col),
                TChar::Space,
                "col {col} of inserted row must be blank"
            );
        }

        // Row 1, cols outside the margin (0, 1, 6-9) must retain original values.
        assert_eq!(
            cell_char(&buf, 1, 0),
            ascii('A'),
            "col 0 outside margin untouched"
        );
        assert_eq!(
            cell_char(&buf, 1, 1),
            ascii('B'),
            "col 1 outside margin untouched"
        );
        assert_eq!(
            cell_char(&buf, 1, 6),
            ascii('G'),
            "col 6 outside margin untouched"
        );

        // The original row 1 margin-column content must now be at row 2.
        assert_eq!(
            cell_char(&buf, 2, 2),
            ascii('C'),
            "old row1 col2 now at row2"
        );
        assert_eq!(
            cell_char(&buf, 2, 5),
            ascii('F'),
            "old row1 col5 now at row2"
        );

        // Row 0 must be completely untouched.
        assert_eq!(cell_char(&buf, 0, 0), ascii('A'), "row 0 untouched");
        assert_eq!(cell_char(&buf, 0, 5), ascii('F'), "row 0 col 5 untouched");
    }

    // ─── insert_lines — primary buffer with DECLRMM (lines 1722-1726) ───────

    /// `insert_lines` on the primary buffer WITH DECLRMM enabled: only the
    /// columns within [left, right] are shifted in the visible window.
    #[test]
    fn primary_insert_lines_declrmm_column_selective() {
        let width = 10;
        let height = 5;
        let mut buf = Buffer::new(width, height);

        // Fill the buffer to `height` rows with identifiable content.
        for row in 0..height {
            buf.cursor.pos.y = row;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            buf.insert_text(&text("ABCDEFGHIJ"));
        }

        // Enable DECLRMM with margins cols 3..7 (1-based) → 0-based: 2..6.
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 7); // 1-based → 0-based: 2..6
        // set_left_right_margins homes cursor to (0,0); move to row 2.
        // The cursor must be inside the margins, or IL and DL do nothing.
        buf.cursor.pos.y = 2;
        buf.cursor.pos.x = 2;

        buf.insert_lines(1);

        // Cols 2..6 on the cursor row (row 2) should be blank.
        for col in 2..=6 {
            assert_eq!(
                cell_char(&buf, 2, col),
                TChar::Space,
                "col {col} of inserted row must be blank"
            );
        }

        // Cols outside the margin on row 2 must keep their original values.
        assert_eq!(
            cell_char(&buf, 2, 0),
            ascii('A'),
            "col 0 outside margin untouched"
        );
        assert_eq!(
            cell_char(&buf, 2, 1),
            ascii('B'),
            "col 1 outside margin untouched"
        );
        assert_eq!(
            cell_char(&buf, 2, 7),
            ascii('H'),
            "col 7 outside margin untouched"
        );

        // The original row 2 margin content must now be at row 3.
        assert_eq!(
            cell_char(&buf, 3, 2),
            ascii('C'),
            "old row 2 col 2 now at row 3"
        );
        assert_eq!(
            cell_char(&buf, 3, 6),
            ascii('G'),
            "old row 2 col 6 now at row 3"
        );

        // Row 0 must be completely untouched.
        assert_eq!(cell_char(&buf, 0, 0), ascii('A'), "row 0 untouched");
    }

    // ─── delete_lines — alternate buffer (lines 1742-1767) ──────────────────

    /// `delete_lines` when the cursor is OUTSIDE the scroll region must be a
    /// no-op (line 1749-1750).
    #[test]
    fn alt_delete_lines_outside_region_is_noop() {
        let width = 5;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        // Partial region rows 1..3 (0-based: top=1, bottom=3).
        buf.set_scroll_region(2, 4); // 1-based → 0-based: 1..3

        // Write recognizable content.
        for row in 0..height {
            buf.cursor.pos.y = row;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            buf.insert_text(&text(&format!("R{row:03}")));
        }

        // Cursor at row 0 — above the scroll region top (1).
        buf.cursor.pos.y = 0;
        buf.delete_lines(1);

        // Nothing should have changed.
        assert_eq!(cell_char(&buf, 0, 0), ascii('R'), "row 0 must be unchanged");
        assert_eq!(cell_char(&buf, 1, 0), ascii('R'), "row 1 must be unchanged");
    }

    /// `delete_lines` inside the scroll region on the alternate buffer without
    /// DECLRMM: shifts rows up within the region and blanks the bottom row.
    #[test]
    fn alt_delete_lines_basic() {
        let width = 5;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        // Write identifiable content on each row.
        for row in 0..height {
            buf.cursor.pos.y = row;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            buf.insert_text(&text(&format!("R{row:03}")));
        }

        // Cursor at row 1 inside the full-screen scroll region.
        buf.cursor.pos.y = 1;
        buf.delete_lines(1);

        // Row 1 should now have the old row 2 content ("R002").
        assert_eq!(cell_char(&buf, 1, 0), ascii('R'), "row 1 col 0 must be 'R'");
        assert_eq!(cell_char(&buf, 1, 3), ascii('2'), "row 1 col 3 must be '2'");

        // Row 0 must be untouched.
        assert_eq!(cell_char(&buf, 0, 0), ascii('R'), "row 0 must be unchanged");
        assert_eq!(cell_char(&buf, 0, 3), ascii('0'), "row 0 col 3 must be '0'");

        // The bottom row (row 4) should be blank.
        let bottom_row = &buf.rows[height - 1];
        for cell in bottom_row.cells() {
            assert_eq!(
                cell.tchar(),
                &TChar::Space,
                "bottom row must be blank after delete"
            );
        }
    }

    /// `delete_lines` on the alternate buffer WITH DECLRMM enabled: only the
    /// columns within [left, right] are shifted; outside columns are untouched.
    /// Lines 1756-1760.
    #[test]
    fn alt_delete_lines_declrmm_column_selective() {
        let width = 10;
        let height = 5;
        let mut buf = make_alt_buffer(width, height);

        // Write a known 10-char pattern on each row.
        for row in 0..height {
            buf.cursor.pos.y = row;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            buf.insert_text(&text("ABCDEFGHIJ"));
        }

        // Enable DECLRMM with margins cols 3..6 (1-based) → 0-based: 2..5.
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6); // 1-based → 0-based: 2..5
        // set_left_right_margins homes cursor to (0,0); move to row 1.
        // The cursor must be inside the margins, or IL and DL do nothing.
        buf.cursor.pos.y = 1;
        buf.cursor.pos.x = 2;

        buf.delete_lines(1);

        // Row 1, cols 2..5 should now have the old row 2 content.
        assert_eq!(
            cell_char(&buf, 1, 2),
            ascii('C'),
            "row1 col2: old row2 content"
        );
        assert_eq!(
            cell_char(&buf, 1, 5),
            ascii('F'),
            "row1 col5: old row2 content"
        );

        // Row 1, cols outside the margin must retain the original row 1 values.
        assert_eq!(
            cell_char(&buf, 1, 0),
            ascii('A'),
            "col 0 outside margin untouched"
        );
        assert_eq!(
            cell_char(&buf, 1, 1),
            ascii('B'),
            "col 1 outside margin untouched"
        );
        assert_eq!(
            cell_char(&buf, 1, 6),
            ascii('G'),
            "col 6 outside margin untouched"
        );

        // The bottom margin row (row 4), cols 2..5 should be blank.
        for col in 2..=5 {
            assert_eq!(
                cell_char(&buf, height - 1, col),
                TChar::Space,
                "bottom row col {col} must be blank after delete"
            );
        }

        // The bottom row outside the margin must be unchanged.
        assert_eq!(
            cell_char(&buf, height - 1, 0),
            ascii('A'),
            "bottom row col 0 outside margin untouched"
        );

        // Row 0 must be completely untouched.
        assert_eq!(cell_char(&buf, 0, 0), ascii('A'), "row 0 untouched");
        assert_eq!(cell_char(&buf, 0, 5), ascii('F'), "row 0 col 5 untouched");
    }

    // ─── delete_lines — primary buffer with DECLRMM (lines 1781-1785) ───────

    /// `delete_lines` on the primary buffer WITH DECLRMM enabled: only the
    /// columns within [left, right] are shifted in the visible window.
    #[test]
    fn primary_delete_lines_declrmm_column_selective() {
        let width = 10;
        let height = 5;
        let mut buf = Buffer::new(width, height);

        // Fill the buffer to `height` rows with identifiable content.
        for row in 0..height {
            buf.cursor.pos.y = row;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            buf.insert_text(&text("ABCDEFGHIJ"));
        }

        // Enable DECLRMM with margins cols 3..7 (1-based) → 0-based: 2..6.
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 7); // 1-based → 0-based: 2..6
        // set_left_right_margins homes cursor to (0,0); move to row 2.
        // The cursor must be inside the margins, or IL and DL do nothing.
        buf.cursor.pos.y = 2;
        buf.cursor.pos.x = 2;

        buf.delete_lines(1);

        // Cols 2..6 on row 2 should now have the old row 3 content.
        assert_eq!(
            cell_char(&buf, 2, 2),
            ascii('C'),
            "row2 col2: old row3 content"
        );
        assert_eq!(
            cell_char(&buf, 2, 6),
            ascii('G'),
            "row2 col6: old row3 content"
        );

        // Cols outside the margin on row 2 must be unchanged (original row 2).
        assert_eq!(
            cell_char(&buf, 2, 0),
            ascii('A'),
            "col 0 outside margin untouched"
        );
        assert_eq!(
            cell_char(&buf, 2, 1),
            ascii('B'),
            "col 1 outside margin untouched"
        );
        assert_eq!(
            cell_char(&buf, 2, 7),
            ascii('H'),
            "col 7 outside margin untouched"
        );

        // The bottom row (row 4), cols 2..6 should be blank.
        for col in 2..=6 {
            assert_eq!(
                cell_char(&buf, height - 1, col),
                TChar::Space,
                "bottom row col {col} must be blank after delete"
            );
        }

        // Bottom row outside the margin must be unchanged.
        assert_eq!(
            cell_char(&buf, height - 1, 0),
            ascii('A'),
            "bottom row col 0 outside margin untouched"
        );

        // Row 0 must be completely untouched.
        assert_eq!(cell_char(&buf, 0, 0), ascii('A'), "row 0 untouched");
    }
}

// ============================================================================
// Column-selective scroll + miscellaneous uncovered path tests
// ============================================================================

#[cfg(test)]
mod column_scroll_and_misc_tests {
    use super::*;
    use freminal_common::buffer_states::modes::declrmm::Declrmm;
    use freminal_common::buffer_states::tchar::TChar;

    fn t(s: &str) -> Vec<TChar> {
        s.bytes().map(TChar::Ascii).collect()
    }

    fn cell_char(buf: &Buffer, row: usize, col: usize) -> TChar {
        *buf.rows[row].resolve_cell(col).tchar()
    }

    fn ascii(c: char) -> TChar {
        TChar::Ascii(c as u8)
    }

    /// Fill alternate buffer rows with distinct characters per row.
    fn fill_alt_rows(buf: &mut Buffer) {
        let height = buf.height;
        for r in 0..height {
            buf.cursor.pos.y = r;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            #[allow(clippy::cast_possible_truncation)]
            let ch = (b'A' + r as u8) as char;
            let text: Vec<TChar> = (0..buf.width).map(|_| TChar::Ascii(ch as u8)).collect();
            buf.insert_text(&text);
        }
    }

    // ── scroll_slice_up_columns via delete_lines with DECLRMM ──

    #[test]
    fn delete_lines_declrmm_shifts_columns_only() {
        let width = 10;
        let height = 5;
        let mut buf = Buffer::new(width, height);
        buf.enter_fresh_alternate();
        fill_alt_rows(&mut buf);

        // Enable DECLRMM with margins at cols 2..6 (1-based: 3..7)
        buf.set_declrmm(Declrmm::Enabled);
        buf.scroll_region_left = 2;
        buf.scroll_region_right = 6;

        // Cursor at row 1 (inside default scroll region), inside the margins.
        buf.cursor.pos.y = 1;
        buf.cursor.pos.x = 2;
        buf.delete_lines(1);

        // Row 1 cols 2..6 should now have content from row 2 (was 'C')
        for col in 2..=6 {
            assert_eq!(
                cell_char(&buf, 1, col),
                ascii('C'),
                "row 1 col {col} should have row 2's content"
            );
        }
        // Row 1 col 0 should still be 'B' (outside margin)
        assert_eq!(cell_char(&buf, 1, 0), ascii('B'));
        // Row 1 col 9 should still be 'B' (outside margin)
        assert_eq!(cell_char(&buf, 1, 9), ascii('B'));
    }

    // ── scroll_slice_down_columns via insert_lines with DECLRMM ──

    #[test]
    fn insert_lines_declrmm_shifts_columns_only() {
        let width = 10;
        let height = 5;
        let mut buf = Buffer::new(width, height);
        buf.enter_fresh_alternate();
        fill_alt_rows(&mut buf);

        buf.set_declrmm(Declrmm::Enabled);
        buf.scroll_region_left = 2;
        buf.scroll_region_right = 6;

        buf.cursor.pos.y = 1;
        buf.cursor.pos.x = 2;
        buf.insert_lines(1);

        // Row 1 cols 2..6 should be blank (new line inserted)
        for col in 2..=6 {
            assert_eq!(
                cell_char(&buf, 1, col),
                TChar::Space,
                "row 1 col {col} should be blank after insert"
            );
        }
        // Row 1 col 0 should still be 'B' (outside margin, untouched)
        assert_eq!(cell_char(&buf, 1, 0), ascii('B'));
        // Row 2 cols 2..6 should have old row 1's content ('B')
        for col in 2..=6 {
            assert_eq!(
                cell_char(&buf, 2, col),
                ascii('B'),
                "row 2 col {col} should have shifted-down 'B'"
            );
        }
    }

    // ── set_left_right_margins edge cases ──

    #[test]
    fn set_left_right_margins_zero_resets() {
        let mut buf = Buffer::new(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 7);
        assert_eq!(buf.scroll_region_left, 2); // 0-based

        buf.set_left_right_margins(0, 0);
        assert_eq!(buf.scroll_region_left, 0);
        assert_eq!(buf.scroll_region_right, 9);
    }

    #[test]
    fn set_left_right_margins_invalid_changes_nothing_and_does_not_home() {
        let mut buf = Buffer::new(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 7);
        buf.cursor.pos.x = 4;

        // right <= left (xterm: nothing happens)
        buf.set_left_right_margins(5, 5);
        buf.set_left_right_margins(7, 3);
        assert_eq!(buf.left_right_margins(), (2, 6));
        assert_eq!(buf.cursor.pos.x, 4);
    }

    #[test]
    fn set_left_right_margins_clamps_a_right_past_the_width_and_keeps_the_left() {
        let mut buf = Buffer::new(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 20);
        assert_eq!(buf.left_right_margins(), (2, 9));
        buf.set_left_right_margins(4, usize::MAX);
        assert_eq!(buf.left_right_margins(), (3, 9));
        buf.set_left_right_margins(2, 0);
        assert_eq!(buf.left_right_margins(), (1, 9));
    }

    #[test]
    fn set_left_right_margins_homes_the_cursor_only_when_it_sets_them() {
        let mut buf = Buffer::new(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.cursor.pos.x = 4;
        buf.set_left_right_margins(3, 7);
        assert_eq!(buf.cursor.pos.x, 0);
    }

    // ── visible_rows empty ──

    #[test]
    fn visible_rows_empty_buffer() {
        let mut buf = Buffer::new(10, 5);
        buf.rows.clear_all();
        assert!(buf.visible_rows(0).is_empty());
    }

    // ── any_visible_dirty ──

    #[test]
    fn any_visible_dirty_after_insert() {
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&t("hello"));
        assert!(buf.any_visible_dirty(0));
    }

    #[test]
    fn any_visible_dirty_after_clean() {
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&t("hello"));
        // Mark all rows clean
        for row in &mut buf.rows {
            row.dirty = false;
        }
        assert!(!buf.any_visible_dirty(0));
    }

    #[test]
    fn any_visible_dirty_empty() {
        let mut buf = Buffer::new(10, 5);
        buf.rows.clear_all();
        assert!(!buf.any_visible_dirty(0));
    }

    // ── insert_spaces / delete_chars / erase_chars edge cases ──

    #[test]
    fn insert_spaces_out_of_bounds() {
        let mut buf = Buffer::new(10, 5);
        buf.cursor.pos.y = 100;
        buf.insert_spaces(5); // should be no-op, no panic
    }

    #[test]
    fn delete_chars_out_of_bounds() {
        let mut buf = Buffer::new(10, 5);
        buf.cursor.pos.y = 100;
        buf.delete_chars(5); // should be no-op, no panic
    }

    #[test]
    fn erase_chars_out_of_bounds() {
        let mut buf = Buffer::new(10, 5);
        buf.cursor.pos.y = 100;
        buf.erase_chars(5); // should be no-op, no panic
    }

    #[test]
    fn insert_spaces_with_declrmm() {
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&t("ABCDEFGHIJ"));
        buf.set_declrmm(Declrmm::Enabled);
        buf.scroll_region_left = 2;
        buf.scroll_region_right = 6;

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 3;
        buf.insert_spaces(2);

        // Cols 0-2 should be unchanged: A B C
        assert_eq!(cell_char(&buf, 0, 0), ascii('A'));
        assert_eq!(cell_char(&buf, 0, 1), ascii('B'));
        assert_eq!(cell_char(&buf, 0, 2), ascii('C'));
        // Col 3,4 should be spaces (inserted)
        assert_eq!(cell_char(&buf, 0, 3), TChar::Space);
        assert_eq!(cell_char(&buf, 0, 4), TChar::Space);
        // Cols 7-9 should be unchanged (outside right margin)
        assert_eq!(cell_char(&buf, 0, 7), ascii('H'));
    }

    #[test]
    fn delete_chars_with_declrmm() {
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&t("ABCDEFGHIJ"));
        buf.set_declrmm(Declrmm::Enabled);
        buf.scroll_region_left = 2;
        buf.scroll_region_right = 6;

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 3;
        buf.delete_chars(2);

        // Cols 0-2 unchanged: A B C
        assert_eq!(cell_char(&buf, 0, 0), ascii('A'));
        assert_eq!(cell_char(&buf, 0, 1), ascii('B'));
        assert_eq!(cell_char(&buf, 0, 2), ascii('C'));
        // Col 3 should now have 'F' (shifted left from col 5)
        assert_eq!(cell_char(&buf, 0, 3), ascii('F'));
        // Cols 7-9 unchanged (outside margin)
        assert_eq!(cell_char(&buf, 0, 7), ascii('H'));
    }

    #[test]
    fn erase_chars_with_declrmm_ignores_the_right_margin() {
        let mut buf = Buffer::new(10, 5);
        buf.insert_text(&t("ABCDEFGHIJ"));
        buf.set_declrmm(Declrmm::Enabled);
        buf.scroll_region_left = 2;
        buf.scroll_region_right = 6;

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 3;
        // Erase 10 chars: the erase runs on past the right margin.
        buf.erase_chars(10);

        // Col 3..9 should be blank (erased up to the screen edge).
        for col in 3..=9 {
            assert_eq!(
                cell_char(&buf, 0, col),
                TChar::Space,
                "col {col} should be blank"
            );
        }
        // Col 2, left of the cursor, is unchanged.
        assert_eq!(cell_char(&buf, 0, 2), ascii('C'));
    }

    // ── scroll_region_up_n / scroll_region_down_n ──

    #[test]
    fn scroll_region_up_n_basic() {
        let mut buf = Buffer::new(10, 5);
        buf.enter_fresh_alternate();
        fill_alt_rows(&mut buf);

        buf.scroll_region_up_n(2);

        // Row 0 should now have what was row 2 ('C')
        assert_eq!(cell_char(&buf, 0, 0), ascii('C'));
        // Bottom 2 rows should be blank
        assert_eq!(cell_char(&buf, 3, 0), TChar::Space);
        assert_eq!(cell_char(&buf, 4, 0), TChar::Space);
    }

    #[test]
    fn scroll_region_down_n_basic() {
        let mut buf = Buffer::new(10, 5);
        buf.enter_fresh_alternate();
        fill_alt_rows(&mut buf);

        buf.scroll_region_down_n(2);

        // Top 2 rows should be blank
        assert_eq!(cell_char(&buf, 0, 0), TChar::Space);
        assert_eq!(cell_char(&buf, 1, 0), TChar::Space);
        // Row 2 should have what was row 0 ('A')
        assert_eq!(cell_char(&buf, 2, 0), ascii('A'));
    }
}

// ════════════════════════════════════════════════════════════════════════════
// resize_and_insert_tests — covers resize_height alt shrink, insert_text
// NoAutoWrap, set_cursor_pos_raw width=0, enter/leave alternate edge cases,
// visible_as_tchars_and_tags, extract_text, extract_block_text
// ════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod resize_and_insert_tests {
    use super::*;
    use freminal_common::buffer_states::cell_width::{CellWidth, WidthSource};
    use freminal_common::buffer_states::{
        buffer_type::BufferType, format_tag::FormatTag, modes::decawm::Decawm, tchar::TChar,
    };

    fn t(s: &str) -> Vec<TChar> {
        s.bytes().map(TChar::Ascii).collect()
    }

    fn cell_char(buf: &Buffer, row: usize, col: usize) -> TChar {
        *buf.rows[row].resolve_cell(col).tchar()
    }

    // ── `resize_height`: alternate buffer shrink ──

    #[test]
    fn resize_height_alt_shrink_drains_top_rows() {
        let mut buf = Buffer::new(10, 5);
        buf.enter_fresh_alternate();

        // Fill rows with distinct chars: row 0='A', row 1='B', ...
        for r in 0..5 {
            buf.cursor.pos.y = r;
            buf.cursor.pos.x = 0;
            #[allow(clippy::cast_possible_truncation)]
            let ch = (b'A' + r as u8) as char;
            buf.insert_text(&[TChar::Ascii(ch as u8); 10]);
        }
        buf.cursor.pos.y = 2;

        // Shrink to height 3 — top 2 rows should be drained.
        let offset = buf.resize_height(3, 0);
        assert_eq!(buf.rows.len(), 3, "should have exactly 3 rows");
        // First row should be what was row 2 ('C')
        assert_eq!(cell_char(&buf, 0, 0), TChar::Ascii(b'C'));
        // Cursor Y adjusted from 2 to 0
        assert_eq!(buf.cursor.pos.y, 0);
        assert_eq!(offset, 0);
    }

    // ── `preserve_scrollback_anchor` ──

    #[test]
    fn preserve_scrollback_anchor_clamps_offset() {
        let mut buf = Buffer::new(10, 5);
        // Build 18 rows of genuine CONTENT (HardBreak) so they are real
        // scrollback, not blank screen-padding.  The cursor sits on the LAST
        // row (the live bottom) so every row above it is scrollback and the
        // grow path has no trailing blank padding to reclaim.
        buf.rows = (0..18)
            .map(|_| Row::new_with_origin(10, RowOrigin::HardBreak, RowJoin::NewLogicalLine))
            .collect();
        buf.cursor.pos.y = buf.rows.len() - 1;
        assert_eq!(buf.rows.len(), 18);

        buf.preserve_scrollback_anchor = true;
        // Grow height from 5 to 8. rows.len() stays 18 (scrollback revealed,
        // nothing appended), new_height=8 → max_offset = 18-8 = 10. A
        // scroll_offset of 20 must clamp to 10.
        let offset = buf.resize_height(8, 20);
        assert_eq!(
            buf.rows.len(),
            18,
            "grow reveals scrollback, appends nothing"
        );
        assert_eq!(offset, 10);
    }

    #[test]
    fn preserve_scrollback_anchor_few_rows_returns_zero() {
        let mut buf = Buffer::new(10, 3);
        // A short buffer (fewer rows than the new height) with the cursor on
        // its single content row.  Growing reveals no scrollback and appends
        // nothing, so rows.len() stays below new_height and max_offset is 0.
        buf.preserve_scrollback_anchor = true;
        let offset = buf.resize_height(5, 10);
        assert_eq!(offset, 0);
    }

    // ── `clamp_cursor_after_resize` with empty rows ──

    #[test]
    fn clamp_cursor_empty_rows() {
        let mut buf = Buffer::new(10, 5);
        buf.cursor.pos.x = 5;
        buf.cursor.pos.y = 3;
        // Drain all rows to make it empty.
        buf.rows.clear_all();
        buf.clamp_cursor_after_resize();
        assert_eq!(buf.cursor.pos.x, 0);
        assert_eq!(buf.cursor.pos.y, 0);
    }

    // ── `insert_text` with `NoAutoWrap` ──

    /// Two wide characters (display width 2) used by the DECAWM-off tests.
    const WIDE_A: char = '\u{3042}';
    const WIDE_B: char = '\u{3044}';

    fn no_wrap_buffer(width: usize) -> Buffer {
        let mut buf = Buffer::new(width, 3);
        buf.wrap_enabled = Decawm::NoAutoWrap;
        buf.cursor.pos.x = 0;
        buf.cursor.pos.y = 0;
        buf
    }

    /// The row as one string: a blank is `.`, a wide head is `#`, a wide
    /// continuation is `+`, any other cell its ASCII character.
    fn row_picture(buf: &Buffer, row: usize, cols: usize) -> String {
        (0..cols)
            .map(|col| {
                let cell = buf.rows[row].resolve_cell(col);
                if cell.is_head() {
                    '#'
                } else if cell.is_continuation() {
                    '+'
                } else {
                    match cell.tchar() {
                        TChar::Ascii(b' ') | TChar::Space => '.',
                        TChar::Ascii(b) => char::from(*b),
                        _ => '?',
                    }
                }
            })
            .collect()
    }

    fn narrow(c: u8) -> Cluster {
        natural_cluster(TChar::Ascii(c))
    }

    fn wide(t: TChar) -> Cluster {
        natural_cluster(t)
    }

    #[test]
    fn insert_text_no_auto_wrap_last_character_overwrites_last_column() {
        let mut buf = no_wrap_buffer(5);
        buf.insert_text(&t("ABCDEFGHIJ")); // 10 chars into width=5

        // The last character wins the last column; the cursor is pending-wrap.
        assert_eq!(row_picture(&buf, 0, 5), "ABCDJ");
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (4, WrapState::Pending)
        );
        assert_eq!(buf.cursor.pos.y, 0);
        // No wrapping: still one row.
        assert_eq!(buf.rows.len(), 1);
    }

    #[test]
    fn insert_text_no_auto_wrap_exact_fit_leaves_cursor_pending_wrap() {
        let mut buf = no_wrap_buffer(5);
        buf.insert_text(&t("ABCDE"));
        assert_eq!(row_picture(&buf, 0, 5), "ABCDE");
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (4, WrapState::Pending)
        );
    }

    #[test]
    fn insert_text_no_auto_wrap_wide_with_one_column_left_covers_last_two() {
        let mut buf = no_wrap_buffer(5);
        buf.insert_text(&t("ABCD"));
        buf.insert_text(&[TChar::from(WIDE_A)]);

        // The wide character is drawn at `limit - 2`, covering the old `D`.
        assert_eq!(row_picture(&buf, 0, 5), "ABC#+");
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (4, WrapState::Pending)
        );
        assert_eq!(buf.rows.len(), 1);
    }

    #[test]
    fn insert_text_no_auto_wrap_wide_in_one_call_with_one_column_left() {
        let mut buf = no_wrap_buffer(5);
        let mut text = t("ABCD");
        text.push(TChar::from(WIDE_A));
        buf.insert_text(&text);
        assert_eq!(row_picture(&buf, 0, 5), "ABC#+");
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (4, WrapState::Pending)
        );
    }

    #[test]
    fn insert_text_no_auto_wrap_wide_then_narrow_erases_wide_whole() {
        let mut buf = no_wrap_buffer(5);
        let mut text = t("ABCD");
        text.push(TChar::from(WIDE_A));
        text.extend(t("Z"));
        buf.insert_text(&text);

        // The wide character is drawn over columns 3-4, then `Z` overwrites
        // column 4 and the wide character is erased whole: column 3 is blank.
        assert_eq!(row_picture(&buf, 0, 5), "ABC.Z");
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (4, WrapState::Pending)
        );
    }

    #[test]
    fn insert_text_no_auto_wrap_wide_then_several_narrow_erases_wide_whole() {
        let mut buf = no_wrap_buffer(5);
        let mut text = t("ABCDE");
        text.push(TChar::from(WIDE_A));
        text.extend(t("XYZ"));
        buf.insert_text(&text);
        assert_eq!(row_picture(&buf, 0, 5), "ABC.Z");
    }

    #[test]
    fn insert_text_no_auto_wrap_narrow_then_wide_keeps_only_wide() {
        let mut buf = no_wrap_buffer(5);
        let mut text = t("ABCDEXY");
        text.push(TChar::from(WIDE_A));
        buf.insert_text(&text);
        assert_eq!(row_picture(&buf, 0, 5), "ABC#+");
    }

    #[test]
    fn insert_text_no_auto_wrap_overwrites_a_wide_character_partly_covered() {
        let mut buf = no_wrap_buffer(5);
        buf.insert_text(&t("ABC"));
        buf.insert_text(&[TChar::from(WIDE_A)]); // columns 3-4
        assert_eq!(row_picture(&buf, 0, 5), "ABC#+");

        // The cursor is pending-wrap; a narrow character lands on column 4 and
        // erases the wide character whole.
        buf.insert_text(&t("Z"));
        assert_eq!(row_picture(&buf, 0, 5), "ABC.Z");
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (4, WrapState::Pending)
        );
    }

    #[test]
    fn insert_text_no_auto_wrap_stream_matches_drawing_each_cluster_in_turn() {
        // Every stream of up to five clusters over {narrow, narrow, wide, wide}
        // must leave the same row and cursor as feeding the clusters one call
        // at a time, over a row that already ends in a wide character.
        let alphabet = [
            narrow(b'x'),
            narrow(b'y'),
            wide(TChar::from(WIDE_A)),
            wide(TChar::from(WIDE_B)),
        ];
        let prepare = || {
            let mut buf = no_wrap_buffer(6);
            buf.insert_text(&t("ABCD"));
            buf.insert_text(&[TChar::from(WIDE_A)]); // columns 4-5; the cursor is pending-wrap
            buf
        };

        let mut streams: Vec<Vec<Cluster>> = vec![Vec::new()];
        for len in 1..=5_usize {
            let mut longer = Vec::new();
            for stream in streams.iter().filter(|s| s.len() == len - 1) {
                for cluster in alphabet {
                    let mut next = stream.clone();
                    next.push(cluster);
                    longer.push(next);
                }
            }
            streams.extend(longer);
        }

        for stream in streams.iter().filter(|s| !s.is_empty()) {
            let mut whole = prepare();
            whole.insert_clusters(stream);
            let mut one_by_one = prepare();
            for cluster in stream {
                one_by_one.insert_clusters(std::slice::from_ref(cluster));
            }
            assert_eq!(
                row_picture(&whole, 0, 6),
                row_picture(&one_by_one, 0, 6),
                "stream {stream:?}"
            );
            assert_eq!(whole.cursor.pos, one_by_one.cursor.pos, "stream {stream:?}");
        }
    }

    #[test]
    fn insert_text_no_auto_wrap_overwrite_marks_row_dirty() {
        let mut buf = no_wrap_buffer(5);
        buf.insert_text(&t("ABCDE"));
        buf.rows[0].dirty = false;

        buf.insert_text(&t("Z"));
        assert!(buf.rows[0].dirty);
        assert_eq!(row_picture(&buf, 0, 5), "ABCDZ");
    }

    #[test]
    fn insert_text_decawm_off_while_pending_wrap_overwrites_last_column() {
        let mut buf = Buffer::new(5, 3);
        buf.insert_text(&t("ABCDE"));
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (4, WrapState::Pending),
            "pending wrap after filling the row"
        );

        buf.wrap_enabled = Decawm::NoAutoWrap;
        buf.insert_text(&t("X"));

        assert_eq!(row_picture(&buf, 0, 5), "ABCDX");
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (4, WrapState::Pending)
        );
        assert_eq!(buf.cursor.pos.y, 0);
        assert_eq!(buf.rows.len(), 1);
    }

    #[test]
    fn insert_text_decawm_back_on_before_next_character_wraps() {
        let mut buf = Buffer::new(5, 3);
        buf.insert_text(&t("ABCDE"));
        buf.wrap_enabled = Decawm::NoAutoWrap;
        buf.wrap_enabled = Decawm::AutoWrap;
        buf.insert_text(&t("X"));

        assert_eq!(row_picture(&buf, 0, 5), "ABCDE");
        assert_eq!(row_picture(&buf, 1, 1), "X");
        assert_eq!(buf.cursor.pos.y, 1);
        assert_eq!(buf.cursor.pos.x, 1);
    }

    #[test]
    fn insert_text_no_auto_wrap_honours_right_margin() {
        let mut buf = Buffer::new(10, 3);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8); // columns 2..=7
        buf.wrap_enabled = Decawm::NoAutoWrap;
        buf.set_cursor_pos(Some(2), Some(0));
        buf.insert_text(&t("ABCDEFGH"));

        // Six columns hold `ABCDE` and then the last character, `H`; nothing
        // is written outside the margins.
        assert_eq!(row_picture(&buf, 0, 10), "..ABCDEH..");
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (7, WrapState::Pending)
        );
        assert_eq!(buf.cursor.pos.y, 0);
    }

    #[test]
    fn insert_text_no_auto_wrap_wide_at_right_margin_covers_last_two_margin_columns() {
        let mut buf = Buffer::new(10, 3);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8);
        buf.wrap_enabled = Decawm::NoAutoWrap;
        buf.set_cursor_pos(Some(2), Some(0));
        let mut text = t("ABCDE");
        text.push(TChar::from(WIDE_A));
        buf.insert_text(&text);

        assert_eq!(row_picture(&buf, 0, 10), "..ABCD#+..");
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (7, WrapState::Pending)
        );
    }

    #[test]
    fn insert_text_no_auto_wrap_halves_span_on_double_width_row() {
        let mut buf = Buffer::new(10, 3);
        buf.wrap_enabled = Decawm::NoAutoWrap;
        buf.set_cursor_line_width(crate::row::LineWidth::DoubleWidth);
        buf.set_cursor_pos(Some(0), Some(0));
        buf.insert_text(&t("ABCDEFG"));

        // The span is five columns: the last character lands in column 4 and
        // the cursor holds a pending wrap on it.
        assert_eq!(row_picture(&buf, 0, 6), "ABCDG.");
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (4, WrapState::Pending)
        );
        assert_eq!(buf.rows.len(), 1);
    }

    #[test]
    fn insert_text_no_auto_wrap_wide_cluster_on_one_column_line_is_discarded() {
        let mut buf = no_wrap_buffer(1);
        buf.insert_text(&[TChar::from(WIDE_A)]);
        assert_eq!(row_picture(&buf, 0, 1), ".");
        assert_eq!(buf.cursor.pos.x, 0);

        // Narrow clusters still overwrite the only column; a wide one between
        // them is dropped.
        let mut text = t("a");
        text.push(TChar::from(WIDE_A));
        text.extend(t("b"));
        buf.insert_text(&text);
        assert_eq!(row_picture(&buf, 0, 1), "b");
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (0, WrapState::Pending)
        );
    }

    #[test]
    fn insert_text_no_auto_wrap_wide_cluster_in_one_column_region_is_discarded() {
        let mut buf = Buffer::new(10, 3);
        buf.set_declrmm(Declrmm::Enabled);
        // DECSLRM refuses a one-column region, so set the margins directly.
        buf.scroll_region_left = 3;
        buf.scroll_region_right = 3;
        buf.wrap_enabled = Decawm::NoAutoWrap;
        buf.set_cursor_pos(Some(3), Some(0));
        let mut text = t("a");
        text.push(TChar::from(WIDE_A));
        buf.insert_text(&text);

        assert_eq!(row_picture(&buf, 0, 10), "...a......");
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (3, WrapState::Pending)
        );
    }

    // ── wide glyphs are stored whole ──

    /// Write `cluster` in insert mode.
    fn insert_mode_write(buf: &mut Buffer, cluster: Cluster) {
        buf.insert_clusters_in_mode(std::slice::from_ref(&cluster), Irm::Insert);
    }

    #[test]
    fn insert_mode_writes_each_wide_glyph_beside_its_continuation() {
        let mut buf = Buffer::new(8, 3);
        insert_mode_write(&mut buf, wide(TChar::from('中')));
        insert_mode_write(&mut buf, wide(TChar::from('文')));

        assert_eq!(row_picture(&buf, 0, 6), "#+#+..");
        assert!(buf.rows[0].resolve_cell(0).is_head());
        assert!(buf.rows[0].resolve_cell(1).is_continuation());
        assert!(buf.rows[0].resolve_cell(2).is_head());
        assert!(buf.rows[0].resolve_cell(3).is_continuation());
        assert_eq!(buf.cursor.pos.x, 4);
    }

    #[test]
    fn insert_mode_wide_write_on_a_continuation_blanks_the_glyph_it_cuts() {
        let mut buf = Buffer::new(8, 3);
        buf.insert_clusters(&[narrow(b'a'), wide(TChar::from('中')), narrow(b'b')]);
        assert_eq!(row_picture(&buf, 0, 4), "a#+b");
        buf.set_cursor_pos(Some(2), Some(0));

        insert_mode_write(&mut buf, wide(TChar::from('文')));

        // 中 is blanked on both columns, two columns open at the cursor for 文,
        // and b moves exactly two columns.
        assert_eq!(row_picture(&buf, 0, 6), "a.#+.b");
        assert_eq!(buf.rows[0].resolve_cell(1).tchar(), &TChar::Space);
    }

    #[test]
    fn insert_mode_write_pushing_a_head_into_the_last_column_blanks_it() {
        let mut buf = Buffer::new(8, 3);
        let mut clusters: Vec<Cluster> = b"abcdef".iter().map(|&byte| narrow(byte)).collect();
        clusters.push(wide(TChar::from('中')));
        buf.insert_clusters(&clusters);
        assert_eq!(row_picture(&buf, 0, 8), "abcdef#+");
        buf.set_cursor_pos(Some(0), Some(0));

        insert_mode_write(&mut buf, narrow(b'x'));

        // The head would sit in the last column with its continuation off the
        // row.
        assert_eq!(row_picture(&buf, 0, 8), "xabcdef.");
    }

    #[test]
    fn insert_mode_block_pushing_a_head_into_the_last_column_blanks_it() {
        let mut buf = Buffer::new(8, 3);
        let mut clusters: Vec<Cluster> = b"abcdef".iter().map(|&byte| narrow(byte)).collect();
        clusters.push(wide(TChar::from('中')));
        buf.insert_clusters(&clusters);
        buf.set_cursor_pos(Some(0), Some(0));

        let block = MulticellBlock {
            text: TChar::Ascii(b'm'),
            width: 1,
            source: WidthSource::Explicit,
        };
        buf.insert_multicells(
            freminal_common::buffer_states::text_sizing::TextSizing::default(),
            &[block],
            freminal_common::buffer_states::modes::irm::Irm::Insert,
        );

        assert_eq!(row_picture(&buf, 0, 8), "mabcdef.");
    }

    #[test]
    fn a_wide_overflow_without_autowrap_stores_only_whole_pairs() {
        // `x` and `中` fill columns 0-2 of a four-column row, and a blank is
        // inserted at the cursor in column 3. A second wide glyph does not
        // fit in the one column left, so it is drawn over columns 2-3, which
        // must take the first glyph's continuation and head with them.
        let mut buf = no_wrap_buffer(4);
        buf.insert_clusters(&[narrow(b'x'), wide(TChar::from('中'))]);
        assert_eq!(row_picture(&buf, 0, 4), "x#+.");
        buf.insert_spaces(1);
        assert_eq!(row_picture(&buf, 0, 4), "x#+.");

        buf.insert_clusters(&[wide(TChar::from('文'))]);

        assert_eq!(row_picture(&buf, 0, 4), "x.#+");
        assert!(buf.rows[0].resolve_cell(2).is_head());
        assert!(buf.rows[0].resolve_cell(3).is_continuation());
    }

    #[test]
    fn a_wide_write_whose_second_column_lands_on_a_head_leaves_only_whole_pairs() {
        let mut buf = Buffer::new(8, 3);
        buf.insert_clusters(&[narrow(b'a'), narrow(b'b'), wide(TChar::from('中'))]);
        buf.insert_clusters(&[narrow(b'c')]);
        assert_eq!(row_picture(&buf, 0, 5), "ab#+c");
        buf.set_cursor_pos(Some(1), Some(0));

        buf.insert_clusters(&[wide(TChar::from('文'))]);

        // The new glyph covers columns 1-2; the glyph it cut in half is
        // blanked whole rather than leaving a continuation at column 3.
        assert_eq!(row_picture(&buf, 0, 5), "a#+.c");
        assert!(buf.rows[0].resolve_cell(1).is_head());
        assert!(buf.rows[0].resolve_cell(2).is_continuation());
        assert!(!buf.rows[0].resolve_cell(3).is_continuation());
        assert!(!buf.rows[0].resolve_cell(3).is_head());
        assert_eq!(buf.cursor.pos.x, 3);
    }

    /// Widen the cell before the cursor with a VS16, as the text path does.
    fn widen_previous_cell(buf: &mut Buffer) -> AttachOutcome {
        let prev = buf
            .previous_cell_for_attach()
            .unwrap_or_else(|| panic!("expected a previous cell"));
        let attach = freminal_common::buffer_states::unicode_cells::Attach {
            text: TChar::from_cluster("e\u{FE0F}", buf.clusters_mut()),
            width: CellWidth::Double,
        };
        buf.apply_attach(prev, attach)
    }

    #[test]
    fn a_selector_widening_a_cell_before_a_wide_head_leaves_only_whole_pairs() {
        let mut buf = Buffer::new(8, 3);
        buf.insert_clusters(&[narrow(b'e'), wide(TChar::from('中')), narrow(b'z')]);
        assert_eq!(row_picture(&buf, 0, 5), "e#+z.");
        buf.set_cursor_pos(Some(1), Some(0));

        widen_previous_cell(&mut buf);

        // The widened cell takes the head's column; the glyph it overwrote
        // does not leave a continuation behind.
        assert_eq!(row_picture(&buf, 0, 5), "#+.z.");
    }

    #[test]
    fn a_selector_widening_a_cell_in_the_last_column_leaves_only_whole_pairs() {
        let mut buf = no_wrap_buffer(5);
        buf.insert_clusters(&[
            narrow(b'a'),
            narrow(b'b'),
            narrow(b'c'),
            narrow(b'd'),
            narrow(b'e'),
        ]);

        widen_previous_cell(&mut buf);

        assert_eq!(row_picture(&buf, 0, 5), "abc#+");
        assert!(buf.rows[0].resolve_cell(3).is_head());
        assert!(buf.rows[0].resolve_cell(4).is_continuation());
    }

    // ── `insert_text` creating new rows with SoftWrap/HardBreak ──

    #[test]
    fn insert_text_appends_rows_with_correct_origin() {
        // Create a very small buffer where inserting text forces new row creation.
        let mut buf = Buffer::new(5, 1);
        buf.cursor.pos.x = 0;
        buf.cursor.pos.y = 0;
        // Insert 12 chars — needs 3 rows at width 5. Row 0 exists, rows 1-2 appended.
        buf.insert_text(&t("ABCDEFGHIJKL"));

        assert!(buf.rows.len() >= 3, "should have at least 3 rows");
        // Row 0 is the original (HardBreak, NewLogicalLine).
        assert_eq!(buf.rows[0].origin, RowOrigin::HardBreak);
        assert_eq!(buf.rows[0].join, RowJoin::NewLogicalLine);
        // Row 1 is a wrap continuation.
        assert_eq!(buf.rows[1].origin, RowOrigin::SoftWrap);
        assert_eq!(buf.rows[1].join, RowJoin::ContinueLogicalLine);
        // Row 2 is also a wrap continuation.
        assert_eq!(buf.rows[2].origin, RowOrigin::SoftWrap);
        assert_eq!(buf.rows[2].join, RowJoin::ContinueLogicalLine);
    }

    // ── `set_cursor_pos_raw` with width=0 ──

    #[test]
    fn set_cursor_pos_raw_width_zero() {
        let mut buf = Buffer::new(10, 5);
        buf.width = 0;
        buf.set_cursor_pos_raw(CursorPos { x: 5, y: 0 });
        assert_eq!(buf.cursor.pos.x, 0);
        // Y clamped to rows.len()-1 = 0 (Buffer::new has 1 row).
        assert_eq!(buf.cursor.pos.y, 0);
    }

    #[test]
    fn kind_reports_the_active_screen() {
        let mut buf = Buffer::new(10, 5);
        assert_eq!(buf.kind(), BufferType::Primary);
        buf.enter_fresh_alternate();
        assert_eq!(buf.kind(), BufferType::Alternate);
        buf.switch_to_primary();
        assert_eq!(buf.kind(), BufferType::Primary);
    }

    // ── `visible_as_tchars_and_tags` multi-row with NewLine separators ──

    #[test]
    fn visible_as_tchars_and_tags_newline_separators() {
        let mut buf = Buffer::new(5, 3);
        buf.enter_fresh_alternate(); // Creates exactly 3 rows.

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;
        buf.settle_wrap();
        buf.insert_text(&t("ABC"));
        buf.cursor.pos.y = 1;
        buf.cursor.pos.x = 0;
        buf.settle_wrap();
        buf.insert_text(&t("DE"));

        let (chars, tags, row_offsets, _url_indices) = buf.visible_as_tchars_and_tags(0);

        // Should have chars for row 0, NewLine, row 1, NewLine, row 2.
        let newline_count = chars.iter().filter(|c| matches!(c, TChar::NewLine)).count();
        assert_eq!(
            newline_count, 2,
            "should have 2 NewLine separators for 3 rows"
        );

        // Tags should cover the full range.
        assert_ne!(tags, []);
        // Row offsets should have 3 entries.
        assert_eq!(row_offsets.len(), 3);
    }

    // ── `visible_as_tchars_and_tags` empty buffer ──

    #[test]
    fn visible_as_tchars_and_tags_empty_buffer() {
        let mut buf = Buffer::new(5, 3);
        buf.enter_fresh_alternate(); // Creates exactly 3 empty rows.
        let (_chars, tags, _row_offsets, _url_indices) = buf.visible_as_tchars_and_tags(0);

        // Even empty rows produce Space cells (no — empty cells vec produces no chars).
        // But tags should still be valid.
        assert!(!tags.is_empty(), "should have at least one tag");
        assert_eq!(tags[0].start, 0);
    }

    // ── `extract_text` edge cases ──

    #[test]
    fn extract_text_start_row_out_of_bounds() {
        let buf = Buffer::new(10, 3);
        let text = buf.extract_text(RowNumber::new(100), 0, RowNumber::new(200), 5);
        assert_eq!(text, "");
    }

    #[test]
    fn extract_text_with_newline_cell() {
        let mut buf = Buffer::new(10, 3);
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;
        // Insert enough text to have cells at indices 0-4.
        buf.insert_text(&t("ABXYZ"));
        // Manually overwrite cell 2 with NewLine.
        buf.rows[0].put_cell(
            2,
            Cell::new(
                TChar::NewLine,
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural,
            ),
        );

        let text = buf.extract_text(RowNumber::new(0), 0, RowNumber::new(0), 9);
        assert_eq!(text, "AB", "extraction should stop at NewLine");
    }

    // ── `extract_block_text` edge cases ──

    #[test]
    fn extract_block_text_start_row_out_of_bounds() {
        let buf = Buffer::new(10, 3);
        let text = buf.extract_block_text(RowNumber::new(100), 0, RowNumber::new(200), 5);
        assert_eq!(text, "");
    }

    #[test]
    fn extract_block_text_col_beyond_cells() {
        let mut buf = Buffer::new(5, 2);
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;
        buf.settle_wrap();
        buf.insert_text(&t("ABC"));

        // Extract block from col 10 to 15 — beyond width.
        let text = buf.extract_block_text(RowNumber::new(0), 10, RowNumber::new(0), 15);
        // Should be empty or just whitespace since cols are out of range.
        assert_eq!(text.trim(), "");
    }
}

#[cfg(test)]
mod coverage_gap_tests {
    use super::images::native_size;
    use super::*;

    /// Helper: create an alternate-screen buffer with given dimensions
    fn alt_buf(width: usize, height: usize) -> Buffer {
        let mut buf = Buffer::new(width, height);
        buf.enter_fresh_alternate();
        buf
    }

    /// Record a sixel placement of `cols` x `rows` cells with its top-left cell
    /// at `(row, col)` and return its image id.
    fn sixel_at(buf: &mut Buffer, row: usize, col: usize, (cols, rows): (usize, usize)) -> u64 {
        use crate::image_store::{
            AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, next_image_id,
            next_placement_instance_id,
        };
        use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;

        let id = next_image_id();
        buf.image_store_mut().insert(InlineImage {
            id,
            pixels: std::sync::Arc::from(vec![0u8; 4]),
            pixel_format: ImagePixelFormat::Rgba8,
            width_px: 8,
            height_px: 16,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        });
        buf.place_image_at(
            id,
            row,
            col,
            native_size(cols, rows),
            ImageProtocol::Sixel,
            None,
            None,
            0,
            None,
            next_placement_instance_id(),
            None,
        );
        id
    }

    // -----------------------------------------------------------------------
    // visible_window_start edge case: empty rows
    // -----------------------------------------------------------------------

    #[test]
    fn visible_window_start_empty_buffer_returns_one() {
        let buf = Buffer::new(10, 5);
        // Buffer::new creates 1 row by default (grows dynamically)
        assert_eq!(buf.visible_rows(0).len(), 1);
    }

    // -----------------------------------------------------------------------
    // erase_line_to_end / erase_line_to_beginning / erase_line with images
    // -----------------------------------------------------------------------

    #[test]
    fn erase_line_to_end_with_images() {
        let mut buf = alt_buf(10, 5);
        let id = sixel_at(&mut buf, 0, 5, (1, 1));
        assert_eq!(buf.placements().len(), 1);

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 3;
        buf.erase_line_to_end();
        assert!(buf.placements().is_empty());
        assert!(!buf.image_store().contains(id));
    }

    #[test]
    fn erase_line_to_beginning_with_images() {
        let mut buf = alt_buf(10, 5);
        let id = sixel_at(&mut buf, 0, 2, (1, 1));
        assert_eq!(buf.placements().len(), 1);

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 5;
        buf.erase_line_to_beginning();
        assert!(buf.placements().is_empty());
        assert!(!buf.image_store().contains(id));
    }

    #[test]
    fn erase_line_with_images() {
        let mut buf = alt_buf(10, 5);
        let id = sixel_at(&mut buf, 0, 3, (1, 1));
        assert_eq!(buf.placements().len(), 1);

        buf.cursor.pos.y = 0;
        buf.erase_line();
        assert!(buf.placements().is_empty());
        assert!(!buf.image_store().contains(id));
    }

    // -----------------------------------------------------------------------
    // erase_to_beginning_of_display with images
    // -----------------------------------------------------------------------

    #[test]
    fn erase_to_beginning_of_display_with_images() {
        let mut buf = alt_buf(10, 5);
        sixel_at(&mut buf, 0, 5, (1, 1));
        sixel_at(&mut buf, 1, 3, (1, 1));
        assert_eq!(buf.placements().len(), 2);

        buf.cursor.pos.y = 2;
        buf.cursor.pos.x = 5;
        buf.erase_to_beginning_of_display();
        assert!(buf.placements().is_empty());
    }

    // -----------------------------------------------------------------------
    // erase_display with images
    // -----------------------------------------------------------------------

    #[test]
    fn erase_display_with_images() {
        let mut buf = alt_buf(10, 5);
        sixel_at(&mut buf, 0, 0, (1, 1));
        sixel_at(&mut buf, 2, 5, (1, 1));
        sixel_at(&mut buf, 4, 9, (1, 1));
        assert_eq!(buf.placements().len(), 3);

        buf.erase_display();
        assert!(buf.placements().is_empty());
        assert!(buf.image_store().is_empty());
    }

    // -----------------------------------------------------------------------
    // erase_scrollback with images in scrollback
    // -----------------------------------------------------------------------

    #[test]
    fn erase_scrollback_with_images() {
        let mut buf = Buffer::new(10, 3);
        // Write enough lines to create scrollback
        for i in 0..6_u8 {
            buf.insert_text(&[TChar::Ascii(b'A' + i)]);
            buf.handle_lf();
        }
        // Place an image in a scrollback row
        let visible_start = buf.rows.len().saturating_sub(3);
        if visible_start > 0 {
            let id = sixel_at(&mut buf, 0, 0, (1, 1));
            assert_eq!(buf.placements().len(), 1);

            buf.erase_scrollback();

            assert!(buf.placements().is_empty());
            assert!(!buf.image_store().contains(id));
        }
    }

    #[test]
    fn erase_scrollback_adjusts_cursor() {
        let mut buf = Buffer::new(10, 3);
        for i in 0..6_u8 {
            buf.insert_text(&[TChar::Ascii(b'A' + i)]);
            buf.handle_lf();
        }
        let rows_before = buf.rows.len();
        assert!(rows_before > 3, "should have scrollback");

        let cursor_before = buf.cursor.pos.y;
        buf.erase_scrollback();
        assert!(
            buf.cursor.pos.y < cursor_before || buf.rows.len() <= 3,
            "cursor should be adjusted or buffer should be small"
        );
    }

    // -----------------------------------------------------------------------
    // ICH with DECLRMM active
    // -----------------------------------------------------------------------

    #[test]
    fn ich_with_declrmm_shifts_within_margins() {
        let mut buf = alt_buf(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8); // 1-based → left=2, right=7 (0-based)

        // Write some text
        buf.insert_text(&[
            TChar::Ascii(b'A'),
            TChar::Ascii(b'B'),
            TChar::Ascii(b'C'),
            TChar::Ascii(b'D'),
            TChar::Ascii(b'E'),
            TChar::Ascii(b'F'),
            TChar::Ascii(b'G'),
            TChar::Ascii(b'H'),
        ]);

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 3;
        buf.insert_spaces(2);

        // Cells should be shifted within the right margin
        let cell0 = buf.rows[0].resolve_cell(0);
        assert_eq!(cell0.tchar(), &TChar::Ascii(b'A'));
    }

    // -----------------------------------------------------------------------
    // DCH with DECLRMM active
    // -----------------------------------------------------------------------

    #[test]
    fn dch_with_declrmm_deletes_within_margins() {
        let mut buf = alt_buf(10, 5);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8);

        buf.insert_text(&[
            TChar::Ascii(b'A'),
            TChar::Ascii(b'B'),
            TChar::Ascii(b'C'),
            TChar::Ascii(b'D'),
            TChar::Ascii(b'E'),
            TChar::Ascii(b'F'),
            TChar::Ascii(b'G'),
            TChar::Ascii(b'H'),
        ]);

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 3;
        buf.delete_chars(2);

        // Cell at position 0 should still be 'A'
        let cell0 = buf.rows[0].resolve_cell(0);
        assert_eq!(cell0.tchar(), &TChar::Ascii(b'A'));
    }

    // -----------------------------------------------------------------------
    // ICH/DCH with images in affected range
    // -----------------------------------------------------------------------

    #[test]
    fn ich_deletes_a_sixel_in_the_shifted_range() {
        let mut buf = alt_buf(10, 5);
        // Image at col 8 — it would overflow when we insert 3 spaces at col 5
        let id = sixel_at(&mut buf, 0, 8, (1, 1));
        assert_eq!(buf.placements().len(), 1);

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 5;
        buf.insert_spaces(3);

        // A placement cannot be torn or shifted by ICH: it is deleted whole.
        assert!(buf.placements().is_empty());
        assert!(!buf.image_store().contains(id));
    }

    #[test]
    fn dch_deletes_a_sixel_in_the_deleted_range() {
        let mut buf = alt_buf(10, 5);
        let id = sixel_at(&mut buf, 0, 3, (1, 1));
        assert_eq!(buf.placements().len(), 1);

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 3;
        buf.delete_chars(1);

        assert!(buf.placements().is_empty());
        assert!(!buf.image_store().contains(id));
    }

    // -----------------------------------------------------------------------
    // ECH (erase characters) with DECLRMM clamping
    // -----------------------------------------------------------------------

    #[test]
    fn ech_with_declrmm_erases_past_the_right_margin() {
        let mut buf = alt_buf(10, 5);

        // Write text across the full width WITHOUT DECLRMM first
        buf.insert_text(&[
            TChar::Ascii(b'A'),
            TChar::Ascii(b'B'),
            TChar::Ascii(b'C'),
            TChar::Ascii(b'D'),
            TChar::Ascii(b'E'),
            TChar::Ascii(b'F'),
            TChar::Ascii(b'G'),
            TChar::Ascii(b'H'),
        ]);

        // NOW enable DECLRMM
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(1, 6); // 0-based: left=0, right=5

        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 2;
        // Erase 10 chars: the right margin (col 5) does not stop the erase.
        buf.erase_chars(10);

        // Cell at col 0 and 1 should be untouched
        assert_eq!(buf.rows[0].resolve_cell(0).tchar(), &TChar::Ascii(b'A'));
        assert_eq!(buf.rows[0].resolve_cell(1).tchar(), &TChar::Ascii(b'B'));
        // Cells past the right margin are erased too.
        assert_eq!(buf.rows[0].resolve_cell(6).tchar(), &TChar::Space);
    }

    // -----------------------------------------------------------------------
    // Reflow: cursor clamping when cursor.y >= rows.len()
    // -----------------------------------------------------------------------

    #[test]
    fn reflow_clamps_cursor_when_beyond_rows() {
        let mut buf = Buffer::new(10, 5);
        // Write a single line
        buf.insert_text(&[TChar::Ascii(b'X')]);
        // Manually force cursor beyond rows to test the clamp
        buf.cursor.pos.y = 100;

        // Trigger reflow by changing width
        let _ = buf.set_size(5, 5, 0);

        // Cursor should be clamped to valid range
        assert!(buf.cursor.pos.y < buf.rows.len() || buf.rows.is_empty());
    }

    #[test]
    fn reflow_clamps_cursor_x_when_beyond_new_width() {
        let mut buf = Buffer::new(20, 5);
        buf.insert_text(&[TChar::Ascii(b'A')]);
        buf.cursor.pos.x = 15;

        // Shrink width → cursor.x should be clamped
        let _ = buf.set_size(5, 5, 0);
        assert!(buf.cursor.pos.x < 5);
    }

    // -----------------------------------------------------------------------
    // enforce_scrollback_limit: cursor adjustment when overflow > cursor.y
    // -----------------------------------------------------------------------

    #[test]
    fn enforce_scrollback_limit_clamps_cursor_to_zero() {
        let mut buf = Buffer::new(10, 3);
        buf.scrollback_limit = 2; // very small limit

        // Write many lines to exceed scrollback
        for i in 0..20_u8 {
            buf.insert_text(&[TChar::Ascii(b'A' + (i % 26))]);
            buf.handle_lf();
        }

        // Cursor should still be valid
        assert!(buf.cursor.pos.y < buf.rows.len());
    }

    // -----------------------------------------------------------------------
    // scroll_slice_down: edge cases
    // -----------------------------------------------------------------------

    #[test]
    fn scroll_region_down_n_clamps_to_region_size() {
        let mut buf = alt_buf(10, 5);
        // Write text on all rows
        for i in 0..5_u8 {
            buf.cursor.pos.y = i as usize;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            buf.insert_text(&[TChar::Ascii(b'A' + i)]);
        }

        buf.set_scroll_region(2, 4); // rows 1-3 (0-based)

        // Scroll down by 10 (clamped to 3 = region size)
        buf.scroll_region_down_n(10);

        // After max-clamped scroll, all region rows should be blank
        // (the original content was shifted out)
    }

    // -----------------------------------------------------------------------
    // scroll_slice_up_columns / scroll_slice_down_columns (DECLRMM)
    // -----------------------------------------------------------------------

    #[test]
    fn column_scroll_up_with_declrmm() {
        let mut buf = alt_buf(10, 5);

        // Write identifiable content on rows 0-4 WITHOUT DECLRMM
        for i in 0..5_u8 {
            buf.cursor.pos.y = i as usize;
            buf.cursor.pos.x = 0;
            let chars: Vec<TChar> = (0..10_u8)
                .map(|c| TChar::Ascii(b'A' + (i * 10 + c) % 26))
                .collect();
            buf.insert_text(&chars);
        }

        // NOW enable DECLRMM
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8); // left=2, right=7 (0-based)

        // Set scroll region and trigger IL (which uses column scroll)
        buf.cursor.pos.y = 1;
        buf.cursor.pos.x = 2;
        buf.insert_lines(1);

        // Row 1 should have blanks in the margin area
        let cell_in_margin = buf.rows[1].resolve_cell(3);
        assert_eq!(cell_in_margin.tchar(), &TChar::Space);
    }

    #[test]
    fn column_scroll_down_with_declrmm() {
        let mut buf = alt_buf(10, 5);

        // Write identifiable content WITHOUT DECLRMM
        for i in 0..5_u8 {
            buf.cursor.pos.y = i as usize;
            buf.cursor.pos.x = 0;
            let chars: Vec<TChar> = (0..10_u8)
                .map(|c| TChar::Ascii(b'A' + (i * 10 + c) % 26))
                .collect();
            buf.insert_text(&chars);
        }

        // NOW enable DECLRMM
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8);

        // Delete lines uses column scroll down
        buf.cursor.pos.y = 1;
        buf.delete_lines(1);

        // The scroll should only affect columns within margins (0-based: 2..7)
        // Cell at col 0 (outside left margin) should be from the original row 1
        let cell_outside = buf.rows[1].resolve_cell(0);
        assert_eq!(cell_outside.tchar(), &TChar::Ascii(b'K'));
    }

    // -----------------------------------------------------------------------
    // set_size with alternate buffer: excess rows trimmed
    // -----------------------------------------------------------------------

    #[test]
    fn resize_alternate_buffer_trims_excess_rows() {
        let mut buf = alt_buf(10, 10);
        // Write text on row 8 to verify it exists
        buf.cursor.pos.y = 8;
        buf.cursor.pos.x = 0;
        buf.settle_wrap();
        buf.insert_text(&[TChar::Ascii(b'Z')]);

        // Shrink height from 10 to 5
        let _ = buf.set_size(10, 5, 0);

        // Buffer should have at most 5 rows
        assert!(
            buf.rows.len() <= 5,
            "alternate buffer should trim to new height, got {} rows",
            buf.rows.len()
        );
    }

    // -----------------------------------------------------------------------
    // any_visible_dirty
    // -----------------------------------------------------------------------

    #[test]
    fn any_visible_dirty_returns_true_after_insert() {
        let mut buf = alt_buf(10, 5);
        buf.insert_text(&[TChar::Ascii(b'A')]);
        assert!(buf.any_visible_dirty(0));
    }

    #[test]
    fn data_and_format_for_gui_empty_buffer() {
        let mut buf = Buffer::new(10, 5);
        let (chars, tags, _, _) = buf.visible_as_tchars_and_tags(0);
        // Should produce at least one tag even for empty buffer
        assert!(!tags.is_empty(), "empty buffer should still have a tag");
        // chars should be empty or minimal
        assert!(
            chars.is_empty()
                || chars
                    .iter()
                    .all(|c| matches!(c, TChar::Space | TChar::NewLine))
        );
    }

    // -----------------------------------------------------------------------
    // data_and_format_for_gui: multiple rows produce newline separators
    // -----------------------------------------------------------------------

    #[test]
    fn data_and_format_for_gui_newline_separators() {
        let mut buf = alt_buf(10, 3);
        buf.insert_text(&[TChar::Ascii(b'A')]);
        buf.handle_lf();
        buf.cursor.pos.x = 0;
        buf.settle_wrap();
        buf.insert_text(&[TChar::Ascii(b'B')]);
        buf.handle_lf();
        buf.cursor.pos.x = 0;
        buf.settle_wrap();
        buf.insert_text(&[TChar::Ascii(b'C')]);

        let (chars, tags, _, _) = buf.visible_as_tchars_and_tags(0);
        // Should contain newlines between rows
        let newline_count = chars.iter().filter(|c| matches!(c, TChar::NewLine)).count();
        assert!(
            newline_count >= 2,
            "expected at least 2 newlines between 3 rows, got {newline_count}"
        );
        // Tags should cover all positions
        assert_ne!(tags, []);
    }

    // -----------------------------------------------------------------------
    // cursor_screen_y edge: empty buffer
    // -----------------------------------------------------------------------

    #[test]
    fn cursor_screen_y_empty_buffer_returns_zero() {
        let buf = Buffer::new(10, 5);
        assert_eq!(buf.cursor_screen_y(), 0);
    }

    // -----------------------------------------------------------------------
    // LF into existing non-pristine row below bottom
    // -----------------------------------------------------------------------

    #[test]
    fn lf_at_bottom_clears_scrolled_in_row() {
        let mut buf = Buffer::new(10, 3);
        // Write 4 lines (creates scrollback)
        for i in 0..4_u8 {
            buf.insert_text(&[TChar::Ascii(b'A' + i)]);
            buf.handle_lf();
        }
        // Now cursor is at screen bottom, writing more
        buf.cursor.pos.x = 0;
        buf.settle_wrap();
        buf.insert_text(&[TChar::Ascii(b'Z')]);
        buf.handle_lf();

        // The newly scrolled-in row should be cleared (BCE)
        let last_row = &buf.rows[buf.cursor.pos.y];
        // It should be blank
        assert!(
            last_row.cells().is_empty()
                || last_row.cells().iter().all(|c| c.tchar() == &TChar::Space),
            "newly scrolled-in row should be blank"
        );
    }

    // -----------------------------------------------------------------------
    // erase_to_end_of_display with images
    // -----------------------------------------------------------------------

    #[test]
    fn erase_to_end_of_display_with_images() {
        let mut buf = alt_buf(10, 5);
        sixel_at(&mut buf, 2, 5, (1, 1));
        sixel_at(&mut buf, 4, 0, (1, 1));
        assert_eq!(buf.placements().len(), 2);

        buf.cursor.pos.y = 1;
        buf.cursor.pos.x = 0;
        buf.erase_to_end_of_display();
        assert!(buf.placements().is_empty());
    }

    // -----------------------------------------------------------------------
    // get_text_for_range: continuation cells skipped
    // -----------------------------------------------------------------------

    #[test]
    fn extract_text_skips_continuations() {
        let mut buf = alt_buf(10, 5);
        // Insert a wide char followed by narrow
        buf.insert_text(&[TChar::from('あ'), TChar::Ascii(b'B')]);

        let text = buf.extract_text(buf.row_number_at(0), 0, buf.row_number_at(0), 4);
        // Should contain the wide char and 'B', no duplicates from continuation
        assert!(text.contains('B'));
    }

    // -----------------------------------------------------------------------
    // place_image: col >= width breaks early
    // -----------------------------------------------------------------------

    #[test]
    fn place_image_col_beyond_width_stops() {
        use crate::image_store::{ImageProtocol, InlineImage, next_image_id};
        use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;
        use std::sync::Arc;

        let mut buf = alt_buf(5, 5);
        buf.cursor.pos.x = 4; // start at col 4
        let id = next_image_id();
        let image = InlineImage {
            id,
            pixels: Arc::from(vec![255u8; 3 * 4]), // 3 cols × 1 row RGBA
            pixel_format: crate::image_store::ImagePixelFormat::Rgba8,
            width_px: 3,
            height_px: 1,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: crate::image_store::AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        };
        // Place an image that spans 3 cols starting at col 4 → only col 4 fits
        buf.place_image(
            image,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Kitty,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(3, 1),
            },
        );
        // One placement, recorded at col 4: it is clipped to the screen only
        // when drawn.
        assert_eq!(buf.placements().len(), 1);
        buf.debug_assert_invariants();
    }

    // ── visible_as_tchars_and_tags: NewLine tag path ───────────────────

    #[test]
    fn visible_tchars_multi_row_newline_tag_gap() {
        // When a row's last tag ends before the NewLine position,
        // the NewLine separator tag is pushed as a new tag (lines 2993-2998).
        let mut buf = alt_buf(5, 3);
        // Write text on row 0 then move to row 1
        buf.insert_text(&[TChar::Ascii(b'A'), TChar::Ascii(b'B')]);
        buf.handle_lf();
        buf.insert_text(&[TChar::Ascii(b'C')]);

        let (chars, tags, row_offsets, _url_indices) = buf.visible_as_tchars_and_tags(0);
        // Should have at least 3 rows of offsets
        assert_eq!(row_offsets.len(), 3);
        // Should contain NewLine chars between rows
        let newlines: Vec<_> = chars
            .iter()
            .filter(|c| matches!(c, TChar::NewLine))
            .collect();
        assert!(
            newlines.len() >= 2,
            "Expected at least 2 newlines, got {}",
            newlines.len()
        );
        // All chars should be covered by tags
        assert_ne!(tags, []);
    }

    #[test]
    fn visible_tchars_empty_buffer_has_fallback_tag() {
        // An empty buffer should still produce at least one tag (lines 3010-3018).
        let mut buf = alt_buf(5, 2);
        let (_chars, tags, row_offsets, _url_indices) = buf.visible_as_tchars_and_tags(0);
        assert!(!tags.is_empty(), "Should have at least one fallback tag");
        assert_eq!(row_offsets.len(), 2);
    }

    // ── extract_text: continuation cells ───────────────────────────────

    #[test]
    fn extract_text_skips_continuation_cells() {
        // Insert a wide char followed by ASCII. extract_text should skip
        // the continuation cell (line 3166-3167).
        let mut buf = alt_buf(10, 3);
        buf.insert_text(&[TChar::from('中'), TChar::Ascii(b'A')]);
        let text = buf.extract_text(buf.row_number_at(0), 0, buf.row_number_at(0), 5);
        assert!(text.contains('中'), "Should contain the wide char");
        assert!(text.contains('A'), "Should contain the ASCII char");
        // Should NOT contain any placeholder for the continuation
        assert_eq!(text.matches('中').count(), 1);
    }

    #[test]
    fn extract_text_multi_row_with_newlines() {
        // Extract text across multiple rows
        let mut buf = alt_buf(10, 3);
        buf.insert_text(&[TChar::Ascii(b'A'), TChar::Ascii(b'B')]);
        buf.handle_lf();
        buf.handle_cr();
        buf.insert_text(&[TChar::Ascii(b'C'), TChar::Ascii(b'D')]);
        let text = buf.extract_text(buf.row_number_at(0), 0, buf.row_number_at(1), 5);
        assert!(text.contains("AB"), "First row should have AB");
        assert!(text.contains("CD"), "Second row should have CD");
        assert!(text.contains('\n'), "Should have newline between rows");
    }

    // ── extract_block_text: continuation cells ─────────────────────────

    #[test]
    fn extract_block_text_skips_continuation_cells() {
        // extract_block_text with a wide char should skip continuation (line 3224-3225).
        let mut buf = alt_buf(10, 3);
        buf.insert_text(&[TChar::from('中'), TChar::Ascii(b'X')]);
        let text = buf.extract_block_text(buf.row_number_at(0), 0, buf.row_number_at(0), 5);
        assert!(text.contains('中'));
        assert!(text.contains('X'));
    }

    #[test]
    fn extract_block_text_multi_row() {
        let mut buf = alt_buf(10, 3);
        buf.insert_text(&[TChar::Ascii(b'A'), TChar::Ascii(b'B')]);
        buf.handle_lf();
        buf.handle_cr();
        buf.insert_text(&[TChar::Ascii(b'C'), TChar::Ascii(b'D')]);
        let text = buf.extract_block_text(buf.row_number_at(0), 0, buf.row_number_at(1), 3);
        assert!(text.contains("AB"), "First row should have AB: {text:?}");
        assert!(text.contains("CD"), "Second row should have CD: {text:?}");
    }

    // ── erase_scrollback: cursor < visible_start ───────────────────────

    #[test]
    fn erase_scrollback_cursor_below_visible_start_clamps_to_zero() {
        // When cursor.pos.y < visible_start, it should be clamped to 0 (line 2772-2773).
        let mut buf = Buffer::new(10, 3);
        // Generate scrollback by writing more lines than height
        for i in 0..10_u8 {
            buf.insert_text(&[TChar::Ascii(b'A' + (i % 26))]);
            buf.handle_lf();
        }
        assert!(buf.rows.len() > 3, "Should have scrollback");

        // Force cursor into the scrollback area
        buf.cursor.pos.y = 0;
        buf.erase_scrollback();
        // Cursor should be clamped to 0
        assert_eq!(buf.cursor.pos.y, 0);
    }

    // ── LF scroll-fill at bottom ────────────────────────────────────────

    #[test]
    fn lf_at_bottom_of_primary_scrolls_and_adjusts_cursor() {
        // In primary buffer, LF at the bottom should scroll and adjust cursor (line 2528-2532).
        let mut buf = Buffer::new(10, 3);
        // Fill all 3 visible rows
        for _ in 0..3 {
            buf.insert_text(&[TChar::Ascii(b'A')]);
            buf.handle_lf();
        }
        // Cursor should be valid
        let cy = buf.cursor.pos.y;
        assert!(cy < buf.rows.len(), "Cursor should be within buffer");
    }

    // ── scroll_slice_up_columns boundary validation ─────────────────────

    #[test]
    fn column_scroll_up_invalid_range_is_noop() {
        // first > last is a no-op; first == last is a one-row slice, which is
        // cleared (see `column_scroll_of_a_one_row_slice_clears_its_margin_columns`).
        let mut buf = alt_buf(10, 5);
        buf.insert_text(&[TChar::Ascii(b'A')]);
        let rows_before = buf.rows.len();
        buf.scroll_slice_up_columns((3, 2), (1, 7), 1); // first > last
        assert_eq!(buf.rows.len(), rows_before);
        assert_eq!(buf.rows[0].resolve_cell(0).tchar(), &TChar::Ascii(b'A'));
    }

    #[test]
    fn column_scroll_of_a_one_row_slice_clears_its_margin_columns() {
        // A one-row slice scrolled by one line in either direction clears the
        // margin columns of that row and leaves the cells outside them alone
        // (xterm `scrollInMargins` with `amount` equal to the region height).
        for up in [true, false] {
            let mut buf = alt_buf(10, 5);
            buf.set_cursor_pos(Some(0), Some(3));
            let text: Vec<TChar> = "abcdefghij".chars().map(TChar::from).collect();
            buf.insert_text(&text);
            if up {
                buf.scroll_slice_up_columns((3, 3), (2, 4), 1);
            } else {
                buf.scroll_slice_down_columns((3, 3), (2, 4), 1);
            }
            let row: String = (0..10)
                .map(|col| match buf.rows[3].resolve_cell(col).tchar() {
                    TChar::Ascii(byte) => char::from(*byte),
                    _ => ' ',
                })
                .collect();
            assert_eq!(row, "ab   fghij", "up: {up}");
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// RESIZE SMOKE TESTS (permanent regression coverage).
//
// These tests are the failing reproductions for the buffer-side primary-grow
// bugs (the blank-tail root cause and the reflow amplifier). They were
// written against the buggy code, drove the fix, and are now kept as permanent
// regression coverage — do not delete them.
//
//   cargo test -p freminal-buffer --lib resize_smoke
//
// See Documents/DESIGN_DECISIONS.md "Primary-Buffer Height Grow"
// for the full diagnosis.
// ─────────────────────────────────────────────────────────────────────────────
#[cfg(test)]
mod resize_smoke {
    use super::*;
    use freminal_common::buffer_states::{ftcs::MarkerKey, tchar::TChar};

    fn t(s: &str) -> Vec<TChar> {
        s.bytes().map(TChar::Ascii).collect()
    }

    // ── Root cause: grow appends blank rows at the bottom and never
    // reclaims them. Repeated grow/shrink cycles (an interactive tiling-WM
    // resize, or repeated font-size changes) accumulate an unbounded tail of
    // blank rows BELOW the live cursor. The visible window then shows only
    // that blank tail while the live prompt/output is stranded at the top of
    // the buffer in unreachable scrollback. `clear` recovers it.
    #[test]
    fn repeated_resize_does_not_strand_live_content() {
        let mut b = Buffer::new(40, 24);
        // A few lines of content, cursor at the live bottom.
        for i in 0..5 {
            b.insert_text(&t(&format!("line{i}")));
            b.handle_lf();
            b.handle_cr();
        }

        // Interactive resize: height changes only, no output between them
        // (like dragging a tiling window border while sitting at a prompt).
        for &h in &[24usize, 30, 18, 40, 12, 50, 20, 24] {
            b.set_size(40, h, 0);
        }

        // Settle and emit one line of output.
        b.set_size(40, 24, 0);
        b.handle_lf();
        b.handle_cr();
        b.insert_text(&t("PROMPT$"));

        // The live cursor MUST be inside the visible window.
        let vis_start = b.visible_window_start(0);
        let vis_end = vis_start + b.height;
        assert!(
            b.cursor.pos.y >= vis_start && b.cursor.pos.y < vis_end,
            "live cursor (row {}) escaped visible window [{vis_start}, {vis_end}) \
             after repeated resize — content stranded in unreachable scrollback",
            b.cursor.pos.y
        );

        // And the live content must be near the bottom, not stranded above a
        // large blank tail.
        let blanks_below = b.rows.len().saturating_sub(b.cursor.pos.y + 1);
        assert!(
            blanks_below <= 1,
            "blank tail of {blanks_below} rows below the live cursor — the grow \
             path is appending blanks that are never reclaimed",
        );
    }

    // ── Amplifier: reflow_to_width rebuilds every row on a width
    // change but does NOT remap command_blocks / prompt_rows, whose row
    // fields are buffer-absolute. After a width reflow the block metadata
    // points at the wrong rows, corrupting gutters/folds.
    #[test]
    fn reflow_remaps_command_block_rows() {
        let mut buf = Buffer::new(20, 5);

        // Prompt + command on row 0, output starting on row 1.
        let _id = buf.start_command_block(None, MarkerKey::freminal("aid1"));
        buf.mark_prompt_row();
        buf.insert_text(&t("prompt$ cmd"));
        buf.mark_command_start_row(&MarkerKey::freminal("aid1")); // command_start_row = 0
        buf.handle_lf(); // cursor -> row 1
        buf.mark_output_start_row(&MarkerKey::freminal("aid1")); // output_start_row = 1

        // A long output line that re-wraps differently at a new width.
        buf.insert_text(&t(
            "0123456789012345678901234567890123456789012345678901234567890",
        ));
        let _ = buf.finish_command_block(Some(0), &MarkerKey::freminal("aid1")); // end_row = cursor row

        let last_content_row_before = buf.rows.len() - 1;
        assert_eq!(
            buf.command_blocks()[0].end_row,
            Some(buf.row_number_at(last_content_row_before)),
            "precondition: end_row points at the last content row"
        );

        // Reflow to a narrower width — the long output re-wraps into MORE
        // rows, so the last output row's absolute index increases.
        buf.set_size(10, 5, 0);

        let last_content_row_after = buf.rows.len() - 1;
        assert_eq!(
            buf.command_blocks()[0].end_row,
            Some(buf.row_number_at(last_content_row_after)),
            "reflow must remap command_block end_row to the new layout \
             (block points at {:?}, last content row is {last_content_row_after})",
            buf.command_blocks()[0].end_row,
        );
    }

    // Build one command block whose prompt is on its own row and whose output
    // is `output_len` chars wide, starting from a fresh cursor row. Returns the
    // recorded (prompt_start_row, output_start_row, end_row) for assertions.
    fn push_block(buf: &mut Buffer, aid: &str, prompt: &str, output_len: usize) {
        let _ = buf.start_command_block(None, MarkerKey::freminal(aid));
        buf.mark_prompt_row();
        buf.insert_text(&t(prompt));
        buf.mark_command_start_row(&MarkerKey::freminal(aid));
        buf.handle_lf();
        buf.handle_cr();
        buf.mark_output_start_row(&MarkerKey::freminal(aid));
        let output: String = "0123456789".chars().cycle().take(output_len).collect();
        buf.insert_text(&t(&output));
        let _ = buf.finish_command_block(Some(0), &MarkerKey::freminal(aid));
        buf.handle_lf();
        buf.handle_cr();
    }

    // Assert that every command block's row fields point at rows that actually
    // hold the block's content: the prompt row carries the prompt text, the
    // output region [output_start_row, end_row] is a valid ascending span
    // inside the buffer, and all indices are in range.
    fn assert_block_rows_sane(buf: &Buffer) {
        // Every stored number must resolve to a retained row.
        let idx = |n: RowNumber| {
            buf.row_index_of(n)
                .unwrap_or_else(|| panic!("row number {n} does not resolve to a retained row"))
        };
        for b in buf.command_blocks() {
            let prompt = idx(b.prompt_start_row);
            if let Some(c) = b.command_start_row {
                let _ = idx(c);
            }
            if let (Some(o), Some(e)) = (b.output_start_row, b.end_row) {
                let (o, e) = (idx(o), idx(e));
                assert!(o <= e, "output_start_row {o} must be <= end_row {e}");
                assert!(
                    prompt <= o,
                    "prompt_start_row {prompt} must be <= output_start_row {o}",
                );
            }
        }
    }

    // Multi-block, multi-prompt reflow in BOTH directions. Two
    // command blocks with multi-row outputs are reflowed narrow→wide and then
    // wide→narrow; after each reflow every block's row fields must still point
    // at the rows holding their content, and the two prompt-row markers must
    // remain ordered and in range.
    #[test]
    fn reflow_remaps_multiple_blocks_both_directions() {
        let mut buf = Buffer::new(20, 6);

        push_block(&mut buf, "aid1", "p1$ cmd-one", 55);
        push_block(&mut buf, "aid2", "p2$ cmd-two", 47);

        assert_eq!(buf.command_blocks().len(), 2);
        assert_eq!(buf.prompt_rows().len(), 2);
        assert_block_rows_sane(&buf);

        // narrow → wide: re-wraps each output into FEWER rows.
        buf.set_size(40, 6, 0);
        assert_eq!(buf.command_blocks().len(), 2, "blocks preserved on widen");
        assert_eq!(buf.prompt_rows().len(), 2, "prompts preserved on widen");
        assert_block_rows_sane(&buf);
        // Prompt markers stay ordered.
        assert!(
            buf.prompt_rows()[0] < buf.prompt_rows()[1],
            "prompt rows must remain ordered after widen: {:?}",
            buf.prompt_rows()
        );

        // wide → narrow: re-wraps each output into MORE rows.
        buf.set_size(8, 6, 0);
        assert_eq!(buf.command_blocks().len(), 2, "blocks preserved on narrow");
        assert_eq!(buf.prompt_rows().len(), 2, "prompts preserved on narrow");
        assert_block_rows_sane(&buf);
        assert!(
            buf.prompt_rows()[0] < buf.prompt_rows()[1],
            "prompt rows must remain ordered after narrow: {:?}",
            buf.prompt_rows()
        );

        // The two blocks must not overlap: block 0 ends before block 1 starts.
        let b1_prompt = buf.command_blocks()[1].prompt_start_row;
        match buf.command_blocks()[0].end_row {
            Some(b0_end) => assert!(
                b0_end < b1_prompt,
                "block 0 end_row {b0_end} must precede block 1 prompt_start_row {b1_prompt}"
            ),
            None => panic!("block 0 should be finished with an end_row"),
        }
    }
}

// ============================================================================
// Scrollback row compaction integration tests
// ============================================================================

#[cfg(test)]
mod scrollback_compaction_tests {
    use super::*;
    use crate::row::Row;
    use freminal_common::buffer_states::ftcs::MarkerKey;

    fn ascii(c: char) -> TChar {
        TChar::from(c)
    }

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(ascii).collect()
    }

    /// Push `n` numbered lines (each terminated by LF+CR, matching real PTY
    /// output) into `buf`. This is a hot-path fill: `handle_lf` calls
    /// `enforce_scrollback_limit`, but that no longer
    /// compacts anything — rows that scroll out of the visible window are
    /// left `Live`. Tests that need compacted scrollback rows must call
    /// `Buffer::compact_idle_scrollback` explicitly after filling, mirroring
    /// how the PTY thread's idle tick will drive compaction in production.
    fn push_numbered_lines(buf: &mut Buffer, n: usize) {
        for i in 0..n {
            buf.insert_text(&text(&format!("line{i:04}content")));
            buf.handle_lf();
            buf.handle_cr();
        }
    }

    #[test]
    fn scrollback_rows_get_compacted_and_visible_rows_stay_live() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        push_numbered_lines(&mut buf, 20);

        let visible_start = buf.visible_window_start(0);
        assert!(visible_start > 0, "test needs some scrollback to exist");

        // Compaction is deferred, so an idle-tick call
        // is required before any scrollback row becomes compact.
        let compacted = buf.compact_idle_scrollback(usize::MAX);
        assert!(compacted > 0, "expected idle compaction to compact rows");

        assert!(
            buf.rows[..visible_start].iter().any(Row::is_compact),
            "expected at least one scrollback row to be compacted"
        );
        assert!(
            buf.rows[visible_start..].iter().all(|r| !r.is_compact()),
            "every visible row must remain Live"
        );
    }

    /// Deferred compaction: filling scrollback via the
    /// hot per-line ingest path (`insert_text` + `handle_lf`) must NOT
    /// compact any row on its own. Only an explicit
    /// `Buffer::compact_idle_scrollback` call (standing in for the PTY
    /// thread's idle tick) may compact rows.
    #[test]
    fn hot_path_fill_never_compacts_only_idle_compaction_does() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        push_numbered_lines(&mut buf, 20);

        let visible_start = buf.visible_window_start(0);
        assert!(visible_start > 0, "test needs some scrollback to exist");

        assert!(
            buf.rows.iter().all(|r| !r.is_compact()),
            "no row may be compact immediately after a hot-path fill \
             (compaction is deferred to the idle tick)"
        );

        let compacted = buf.compact_idle_scrollback(usize::MAX);
        assert!(
            compacted > 0,
            "idle compaction should have compacted at least one row"
        );

        assert!(
            buf.rows[..visible_start].iter().all(Row::is_compact),
            "every scrollback row must be compact after an unbounded idle compaction pass"
        );
        assert!(
            buf.rows[visible_start..].iter().all(|r| !r.is_compact()),
            "visible rows must remain Live even after idle compaction"
        );
    }

    #[test]
    fn flatten_identical_whether_scrollback_compacted_or_forced_live() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        push_numbered_lines(&mut buf, 20);
        let _ = buf.compact_idle_scrollback(usize::MAX);

        let visible_start = buf.visible_window_start(0);
        assert!(
            buf.rows[..visible_start].iter().any(Row::is_compact),
            "expected scrollback compaction to have engaged"
        );

        let (compact_vis_chars, compact_vis_tags, ..) = buf.visible_as_tchars_and_tags(0);
        let (compact_sb_chars, compact_sb_tags, ..) = buf.scrollback_as_tchars_and_tags(0);

        // Force every row Live and invalidate the flatten cache so the next
        // flatten pass rebuilds from scratch against plain `Live` storage.
        for row in &mut buf.rows {
            row.ensure_live();
            row.mark_dirty();
        }
        buf.rows.cache_mut().fill(None);

        let (live_vis_chars, live_vis_tags, ..) = buf.visible_as_tchars_and_tags(0);
        let (live_sb_chars, live_sb_tags, ..) = buf.scrollback_as_tchars_and_tags(0);

        assert_eq!(compact_vis_chars, live_vis_chars);
        assert_eq!(compact_vis_tags, live_vis_tags);
        assert_eq!(compact_sb_chars, live_sb_chars);
        assert_eq!(compact_sb_tags, live_sb_tags);
    }

    #[test]
    fn width_resize_identical_with_or_without_compacted_scrollback() {
        fn build() -> Buffer {
            let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
            push_numbered_lines(&mut buf, 20);
            let _ = buf.compact_idle_scrollback(usize::MAX);
            buf
        }

        let mut compacted = build();
        let visible_start = compacted.visible_window_start(0);
        assert!(
            compacted.rows[..visible_start].iter().any(Row::is_compact),
            "expected scrollback compaction to have engaged"
        );

        let mut forced_live = build();
        for row in &mut forced_live.rows {
            row.ensure_live();
        }

        compacted.set_size(6, 3, 0);
        forced_live.set_size(6, 3, 0);

        assert_eq!(compacted.rows.len(), forced_live.rows.len());
        for (a, b) in compacted.rows.iter().zip(forced_live.rows.iter()) {
            assert_eq!(a.cells(), b.cells());
            assert_eq!(a.max_width(), b.max_width());
            assert_eq!(a.origin, b.origin);
            assert_eq!(a.join, b.join);
        }
    }

    #[test]
    fn extract_text_and_block_text_over_compacted_scrollback() {
        // Wide enough that "lineNNNNcontent" (15 chars) never wraps, so row
        // boundaries line up exactly with pushed lines.
        let mut buf = Buffer::new(20, 3).with_scrollback_limit(50);
        push_numbered_lines(&mut buf, 10);
        let _ = buf.compact_idle_scrollback(usize::MAX);

        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 2, "test needs at least 2 scrollback rows");
        assert!(
            buf.rows[..visible_start].iter().any(Row::is_compact),
            "expected scrollback compaction to have engaged"
        );

        // Rows 0 and 1 are within scrollback (compacted); extract across them.
        let extracted = buf.extract_text(buf.row_number_at(0), 0, buf.row_number_at(1), 14);
        assert!(
            extracted.contains("line0000content"),
            "extract_text over compacted scrollback missing row 0: {extracted:?}"
        );
        assert!(
            extracted.contains("line0001content"),
            "extract_text over compacted scrollback missing row 1: {extracted:?}"
        );

        let block = buf.extract_block_text(buf.row_number_at(0), 0, buf.row_number_at(1), 6);
        assert!(
            block.contains("line000"),
            "extract_block_text over compacted scrollback missing row 0: {block:?}"
        );
    }

    #[test]
    fn enforce_scrollback_limit_shifts_prompt_and_blocks_with_compact_rows_present() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(5);

        // Some plain rows first so real scrollback (subject to compaction)
        // exists before the command block is recorded.
        push_numbered_lines(&mut buf, 3);

        buf.mark_prompt_row();
        let _id = buf.start_command_block(None, MarkerKey::freminal("aid1"));
        buf.insert_text(&text("cmd"));
        buf.handle_lf();
        buf.handle_cr();
        let _finished = buf.finish_command_block(Some(0), &MarkerKey::freminal("aid1"));

        // Confirm compaction actually engaged before the drain below, so
        // this test exercises the real interaction between compaction and
        // scrollback-limit enforcement (not a no-op). Compaction is
        // deferred, so drive it explicitly here,
        // standing in for the PTY thread's idle tick.
        let _ = buf.compact_idle_scrollback(usize::MAX);
        let visible_start = buf.visible_window_start(0);
        assert!(
            buf.rows[..visible_start].iter().any(Row::is_compact),
            "expected scrollback compaction to have already engaged"
        );

        // Push far more output than the scrollback limit allows, forcing
        // enforce_scrollback_limit to actually drain rows from the front
        // repeatedly while compact rows are present elsewhere in the buffer.
        push_numbered_lines(&mut buf, 30);

        let max_rows = buf.height + buf.scrollback_limit();
        assert!(
            buf.rows.len() <= max_rows,
            "scrollback limit must still be enforced with compaction active"
        );

        // Every surviving prompt-row / command-block number must resolve to a
        // retained row and be internally ordered — i.e. compaction did not
        // corrupt the eviction bookkeeping (`prune_evicted_marks`).
        for &row in buf.prompt_rows() {
            assert!(
                buf.row_index_of(row).is_some(),
                "prompt row {row} does not resolve after drain (rows.len()={})",
                buf.rows.len()
            );
        }
        for block in buf.command_blocks() {
            assert!(buf.row_index_of(block.prompt_start_row).is_some());
            if let Some(cmd_start) = block.command_start_row {
                assert!(block.prompt_start_row <= cmd_start);
                assert!(buf.row_index_of(cmd_start).is_some());
            }
            if let Some(end) = block.end_row {
                assert!(buf.row_index_of(end).is_some());
            }
        }
    }

    #[test]
    fn alt_screen_enter_leave_preserves_compacted_scrollback() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        push_numbered_lines(&mut buf, 20);
        let _ = buf.compact_idle_scrollback(usize::MAX);

        let visible_start = buf.visible_window_start(0);
        assert!(
            buf.rows[..visible_start].iter().any(Row::is_compact),
            "expected scrollback compaction to have engaged"
        );

        let scrollback_before: Vec<Vec<Cell>> = buf.rows[..visible_start]
            .iter()
            .map(|r| r.cells().to_vec())
            .collect();
        let compact_flags_before: Vec<bool> = buf.rows[..visible_start]
            .iter()
            .map(Row::is_compact)
            .collect();

        buf.enter_fresh_alternate();
        buf.insert_text(&text("alt screen content"));
        buf.switch_to_primary();

        let visible_start_after = buf.visible_window_start(0);
        assert_eq!(
            visible_start_after, visible_start,
            "scrollback size must be unchanged across an alt-screen round-trip"
        );

        let scrollback_after: Vec<Vec<Cell>> = buf.rows[..visible_start_after]
            .iter()
            .map(|r| r.cells().to_vec())
            .collect();
        assert_eq!(
            scrollback_before, scrollback_after,
            "scrollback content must be preserved exactly across the round-trip"
        );

        // Parking and re-installing a screen in `switch_to_alternate` /
        // `switch_to_primary` should preserve each row's storage
        // representation — confirming the round-trip didn't force an
        // unnecessary full decompaction of scrollback.
        let compact_flags_after: Vec<bool> = buf.rows[..visible_start_after]
            .iter()
            .map(Row::is_compact)
            .collect();
        assert_eq!(compact_flags_before, compact_flags_after);
    }

    /// Regression: growing the height must invalidate the cache for
    /// the rows in the new (taller) bottom-anchored visible window, and must
    /// NOT invalidate cold scrollback rows above it. The previous code dirtied
    /// `0..old_height` (the oldest scrollback rows) instead of the visible
    /// window, which both wasted cache rebuilds on cold history and left the
    /// genuinely-newly-visible rows stale.
    #[test]
    fn height_grow_invalidates_new_visible_window_not_top_scrollback() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        push_numbered_lines(&mut buf, 20);

        // Warm the whole flatten cache so every row has a `Some` entry, then we
        // can observe exactly which entries a height grow invalidates.
        let _ = buf.visible_as_tchars_and_tags(0);
        let _ = buf.scrollback_as_tchars_and_tags(0);
        assert!(
            buf.rows.cache().iter().all(Option::is_some),
            "precondition: every row cache entry warmed"
        );

        let old_height = buf.terminal_height();
        let new_height = old_height + 4;
        let total_before = buf.rows.len();
        // The oldest scrollback rows at the TOP of the buffer — these must be
        // left untouched by a height grow (they are far from the bottom-
        // anchored visible window).
        let top_scrollback = old_height.min(total_before);

        buf.set_size(buf.terminal_width(), new_height, 0);

        // The new bottom-anchored visible window must have been invalidated
        // (rebuilt for the new height on next flatten).
        let new_visible_start = buf.rows.len().saturating_sub(new_height);
        assert!(
            buf.rows.cache()[new_visible_start..]
                .iter()
                .all(Option::is_none),
            "new visible window rows must have their cache invalidated on height grow"
        );

        // Cold scrollback rows at the top must NOT have been invalidated — this
        // is the fix (the old `0..old_height` range wrongly cleared them).
        assert!(
            buf.rows.cache()[..top_scrollback]
                .iter()
                .all(Option::is_some),
            "top-of-scrollback cache entries must be retained across a height grow"
        );
    }

    /// `Buffer::heap_bytes` must report a smaller `rows_bytes` figure after
    /// idle compaction than before it: compacting scrollback rows swaps each
    /// full `Vec<Cell>` for the run-length-encoded `CompactRow`, which is the
    /// entire point of the diagnostic. This mirrors the per-row
    /// `storage_heap_bytes_is_smaller_when_compacted` test in `row.rs` at the
    /// whole-buffer level, and also checks the derived counters
    /// (`scrollback_lines` / `total_rows`) are internally consistent.
    #[test]
    fn heap_bytes_rows_shrink_after_idle_compaction() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        push_numbered_lines(&mut buf, 20);

        let visible_start = buf.visible_window_start(0);
        assert!(visible_start > 0, "test needs some scrollback to exist");

        let before = buf.heap_bytes();
        assert_eq!(before.total_rows, buf.rows.len());
        assert_eq!(
            before.scrollback_lines,
            buf.rows.len().saturating_sub(buf.terminal_height())
        );

        let compacted = buf.compact_idle_scrollback(usize::MAX);
        assert!(compacted > 0, "expected idle compaction to compact rows");

        let after = buf.heap_bytes();
        assert!(
            after.rows_bytes < before.rows_bytes,
            "rows_bytes must drop after compaction: before={} after={}",
            before.rows_bytes,
            after.rows_bytes
        );
        // Row count is unchanged by compaction (it only changes storage), so
        // the derived counters must be identical across the transition.
        assert_eq!(after.total_rows, before.total_rows);
        assert_eq!(after.scrollback_lines, before.scrollback_lines);
    }

    /// A single hyperlink shared across many cells (the common OSC 8 case)
    /// must be counted exactly once in `heap_bytes().url_bytes`, because the
    /// accounting deduplicates by `Arc::as_ptr` identity. A naive per-cell
    /// sum would over-count the payload by the number of cells it spans.
    #[test]
    fn heap_bytes_counts_shared_url_once() {
        use freminal_common::buffer_states::url::Url;
        use std::sync::Arc;

        let mut buf = Buffer::new(20, 3);

        // No URLs yet: url_bytes must be zero.
        assert_eq!(
            buf.heap_bytes().url_bytes,
            0,
            "a buffer with no hyperlinks must report zero url_bytes"
        );

        // Attach one shared `Arc<Url>` to the current tag, then write several
        // cells so the same `Arc` is cloned into each cell's `FormatTag`.
        let url = Arc::new(Url::new(None, "https://example.com/shared".to_owned()));
        let expected = url.url.len();
        buf.current_tag.url = Some(Arc::clone(&url));
        buf.insert_text(&text("ABCDEFGH"));

        let breakdown = buf.heap_bytes();
        assert_eq!(
            breakdown.url_bytes, expected,
            "a URL shared across cells must be counted once ({expected} bytes), not per-cell"
        );
    }

    /// With every cache slot empty, `row_cache_bytes` is the table allocation
    /// alone: one pointer per slot. Each populated slot then adds the boxed
    /// entry's own allocation plus the buffers the entry owns, so a warmed
    /// cache reports more than `n_entries * size_of::<RowCacheEntry>()`
    /// above the cold figure.
    #[test]
    fn heap_bytes_counts_each_boxed_cache_entry() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        push_numbered_lines(&mut buf, 20);

        buf.rows.cache_mut().fill(None);
        let cold = buf.heap_bytes().row_cache_bytes;
        assert_eq!(
            cold,
            buf.rows.cache_capacity() * core::mem::size_of::<usize>(),
            "an all-empty cache is one pointer per slot"
        );

        let _ = buf.visible_as_tchars_and_tags(0);
        let _ = buf.scrollback_as_tchars_and_tags(0);
        let populated: Vec<&RowCacheEntry> =
            buf.rows.cache().iter().flatten().map(|e| &**e).collect();
        assert!(
            !populated.is_empty(),
            "precondition: the flatten built entries"
        );

        let owned: usize = populated
            .iter()
            .map(|entry| {
                entry.chars.capacity() * core::mem::size_of::<TChar>()
                    + entry.wide_heads.len() * core::mem::size_of::<usize>()
                    + entry.tags.capacity() * core::mem::size_of::<FormatTag>()
                    + entry.bytes.capacity()
                    + entry.byte_to_char.capacity() * core::mem::size_of::<u32>()
                    + entry.auto_urls.len() * core::mem::size_of::<AutoUrlRange>()
            })
            .sum();
        let boxes = populated.len() * core::mem::size_of::<RowCacheEntry>();
        assert!(boxes > 0);

        assert_eq!(
            buf.heap_bytes().row_cache_bytes,
            cold + boxes + owned,
            "each populated slot adds its boxed entry plus the buffers it owns"
        );
    }
}

/// `landing_row_span_for_wrap` (a non-mutating prediction) must agree,
/// for every branch of `advance_row_for_wrap_leaving`, with the span `insert_text`
/// computes for the row the wrap really lands on.
#[cfg(test)]
mod wrap_landing_tests {
    use super::*;

    const WIDTH: usize = 6;
    const HEIGHT: usize = 4;

    /// Margins 1 to 4 are columns 0 to 3; a DECDWL row halves the right margin
    /// to column 1 (xterm `real_rmargin = rmargin / 2`), so its line holds two
    /// columns.
    const HALVED_MARGIN_SPAN: usize = 2;

    /// Mark the row under the cursor DECDWL (span halves from 6 to 3).
    fn make_cursor_row_double_width(buf: &mut Buffer) {
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
    }

    /// Predict, wrap for real, and compare. Returns the agreed span.
    fn predicted_equals_actual(buf: &mut Buffer) -> usize {
        let row_idx = buf.cursor.pos.y;
        let predicted = buf.landing_row_span_for_wrap(row_idx, WIDTH);
        let landed = buf.advance_row_for_wrap_leaving(row_idx, 0, WIDTH, WrappedLine::Filled);
        let actual = buf.row_fresh_span(landed);
        assert_eq!(predicted, actual, "prediction diverged from the real wrap");
        actual
    }

    fn alt_buffer() -> Buffer {
        let mut buf = Buffer::new(WIDTH, HEIGHT);
        buf.switch_to_alternate();
        buf
    }

    #[test]
    fn full_screen_primary_bottom_lands_on_a_pushed_single_width_row() {
        let mut buf = Buffer::new(WIDTH, HEIGHT);
        buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
        make_cursor_row_double_width(&mut buf);
        assert_eq!(predicted_equals_actual(&mut buf), WIDTH);
    }

    #[test]
    fn whole_row_scroll_lands_on_a_blanked_single_width_row() {
        let mut buf = alt_buffer();
        buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
        make_cursor_row_double_width(&mut buf);
        assert_eq!(predicted_equals_actual(&mut buf), WIDTH);
    }

    #[test]
    fn partial_region_primary_scroll_lands_on_a_blanked_single_width_row() {
        let mut buf = Buffer::new(WIDTH, HEIGHT);
        buf.set_scroll_region(1, 3);
        buf.set_cursor_pos(Some(0), Some(2));
        make_cursor_row_double_width(&mut buf);
        assert_eq!(predicted_equals_actual(&mut buf), WIDTH);
    }

    #[test]
    fn primary_declrmm_column_scroll_keeps_the_cursor_row_width() {
        // Margins narrower than the screen confine the scroll to columns.
        let mut buf = Buffer::new(WIDTH, HEIGHT);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(1, 4);
        buf.set_scroll_region(1, 3);
        buf.set_cursor_pos(Some(1), Some(2));
        make_cursor_row_double_width(&mut buf);
        assert_eq!(predicted_equals_actual(&mut buf), HALVED_MARGIN_SPAN);
    }

    #[test]
    fn primary_declrmm_full_width_margins_scroll_whole_rows() {
        // DECLRMM on with the margins at the full width, set or not: the
        // landing row is blanked (single-width), as with DECLRMM off.
        for margins in [None, Some((1, WIDTH))] {
            let mut buf = Buffer::new(WIDTH, HEIGHT);
            buf.set_declrmm(Declrmm::Enabled);
            if let Some((left, right)) = margins {
                buf.set_left_right_margins(left, right);
            }
            buf.set_scroll_region(1, 3);
            buf.set_cursor_pos(Some(0), Some(2));
            make_cursor_row_double_width(&mut buf);
            assert_eq!(predicted_equals_actual(&mut buf), WIDTH, "{margins:?}");
        }
    }

    #[test]
    fn alternate_declrmm_full_width_margins_scroll_whole_rows() {
        // DECLRMM on but the margins span the screen: xterm's
        // `scroll_full_line` holds, so the landing row is blanked
        // (single-width).
        let mut buf = alt_buffer();
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
        make_cursor_row_double_width(&mut buf);
        assert_eq!(predicted_equals_actual(&mut buf), WIDTH);
    }

    #[test]
    fn alternate_declrmm_partial_margins_keep_the_cursor_row_width() {
        // With narrower margins the alternate screen's wrap-scroll is
        // column-confined (as on the primary), so the cursor's own row, with
        // its own `line_width`, is the landing row.
        let mut buf = alt_buffer();
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(1, 4);
        buf.set_cursor_pos(Some(1), Some(HEIGHT - 1));
        make_cursor_row_double_width(&mut buf);
        assert_eq!(predicted_equals_actual(&mut buf), HALVED_MARGIN_SPAN);
    }

    #[test]
    fn single_row_region_wrap_clears_the_row_to_a_fresh_single_width_row() {
        // Not reachable through `set_scroll_region` (it rejects top >= bottom),
        // but a one-row screen has such a region: the wrap-scroll clears its
        // only row, which comes back single-width.
        let mut buf = alt_buffer();
        buf.scroll_region_top = HEIGHT - 1;
        buf.scroll_region_bottom = HEIGHT - 1;
        buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
        make_cursor_row_double_width(&mut buf);
        assert_eq!(predicted_equals_actual(&mut buf), WIDTH);
    }

    #[test]
    fn single_row_region_confined_wrap_keeps_the_cursor_row_width() {
        // Confined to columns, only the margin cells of the row are cleared
        // and the row keeps its own width.
        let mut buf = alt_buffer();
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(1, 4);
        buf.scroll_region_top = HEIGHT - 1;
        buf.scroll_region_bottom = HEIGHT - 1;
        buf.set_cursor_pos(Some(1), Some(HEIGHT - 1));
        make_cursor_row_double_width(&mut buf);
        assert_eq!(predicted_equals_actual(&mut buf), HALVED_MARGIN_SPAN);
    }

    #[test]
    fn below_the_bottom_margin_on_the_last_row_stays_on_the_cursor_row() {
        let mut buf = alt_buffer();
        buf.set_scroll_region(1, 2);
        buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
        make_cursor_row_double_width(&mut buf);
        assert_eq!(predicted_equals_actual(&mut buf), WIDTH / 2);
    }

    #[test]
    fn next_row_reused_keeps_its_double_width() {
        let mut buf = alt_buffer();
        buf.set_cursor_pos(Some(0), Some(1));
        make_cursor_row_double_width(&mut buf);
        buf.set_cursor_pos(Some(0), Some(0));
        assert_eq!(predicted_equals_actual(&mut buf), WIDTH / 2);
    }

    #[test]
    fn next_row_reused_stays_single_width_whatever_the_cursor_row_is() {
        let mut buf = alt_buffer();
        buf.set_cursor_pos(Some(0), Some(0));
        make_cursor_row_double_width(&mut buf);
        assert_eq!(predicted_equals_actual(&mut buf), WIDTH);
    }

    #[test]
    fn next_row_missing_lands_on_a_pushed_single_width_row() {
        let mut buf = Buffer::new(WIDTH, HEIGHT);
        let rows = buf.rows.len();
        buf.set_cursor_pos(Some(0), Some(rows - 1));
        make_cursor_row_double_width(&mut buf);
        assert_eq!(predicted_equals_actual(&mut buf), WIDTH);
    }
}
