// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

/// The fewest columns a terminal can be resized to (see `Buffer::MIN_COLUMNS`).
pub const MIN_COLUMNS: usize = freminal_buffer::buffer::Buffer::MIN_COLUMNS;

/// The size to start a terminal at when `size` was asked for: a width below
/// [`MIN_COLUMNS`] becomes that many, with cells as wide as they were. A width
/// of 0 is left alone, because it means the width is not known yet.
const fn spawn_size(mut size: FreminalTerminalSize) -> FreminalTerminalSize {
    if let Some(cell_width) = size.pixel_width.checked_div(size.width)
        && size.width < MIN_COLUMNS
    {
        size.width = MIN_COLUMNS;
        size.pixel_width = cell_width.saturating_mul(MIN_COLUMNS);
    }
    size
}

/// Cached flat representation of the visible window stored between snapshots.
///
/// Two separate `Arc<Vec<T>>` fields match the types in `TerminalSnapshot`
/// directly, so the clean path (no dirty rows) is a pair of refcount bumps
/// with no `Vec` allocation.
///
/// Fields: `(chars, tags, row_offsets, url_tag_indices, widths)`, where
/// `widths` is the column span of each entry of `chars`.
type VisibleSnap = Option<(
    Arc<Vec<TChar>>,
    Arc<Vec<FormatTag>>,
    Arc<Vec<usize>>,
    Arc<Vec<usize>>,
    Arc<Vec<u8>>,
)>;

/// Result of flattening visible rows:
/// `(chars, tags, row_offsets, url_tag_indices, widths)`.
type FlattenResult = (
    Arc<Vec<TChar>>,
    Arc<Vec<FormatTag>>,
    Arc<Vec<usize>>,
    Arc<Vec<usize>>,
    Arc<Vec<u8>>,
);

/// The snapshot's resolved-placement list, its Unicode placeholder runs, and
/// the state they were built from.
///
/// Both are a function of the placement store (its generation), of the window
/// they are intersected with (first row number and row count), and of the
/// window's row content: the runs resolve from the rows' placeholder text, and
/// a placement relative to a virtual placement is positioned from those runs.
/// The row content is keyed by the window's row-epoch `Arc` (`row_epochs`),
/// which every merge that touches the window replaces, so a text change
/// invalidates the cache though the store did not move. The cache holds the
/// `Arc` itself, so its allocation cannot be reused for a later merge's epochs
/// while the entry lives. The row content only matters while the screen has a
/// virtual placement (without one there is no run and no virtual parent), so
/// text typed on a screen without any leaves the cache valid: the placement
/// store's generation changes whenever a virtual placement appears or goes.
/// While all of the key is unchanged the same `Arc`s are handed out again; an
/// empty list or run set is stored and handed out as `None`, which clones
/// nothing.
struct ImagePlacementsCache {
    generation: PlacementsGeneration,
    window_start: RowNumber,
    window_rows: usize,
    row_epochs: Arc<[u64]>,
    list: Option<Arc<[ResolvedPlacement]>>,
    runs: Option<Arc<[PlaceholderRun]>>,
}

/// The snapshot's block slices and the row-epoch `Arc` of the merge they came
/// from. See `TerminalEmulator::multicells_cache`.
struct MulticellsCache {
    row_epochs: Arc<[u64]>,
    list: Option<Arc<[MulticellSpan]>>,
}

/// Whether the snapshot's view shows the live screen the extra cursors mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtraCursorVisibility {
    /// At the bottom of the buffer: the extras are carried.
    Live,
    /// Scrolled back into history: the extras are left out.
    ScrolledBack,
}

/// What the snapshot's extra cursors were built from.
///
/// The resolved colours are held as the `Arc` itself, so its allocation cannot
/// be reused for a later palette while the entry lives and `Arc::ptr_eq` is a
/// sound test for "the palette has not changed".
struct ExtraCursorsKey {
    generation: u64,
    colors: Arc<ResolvedColors>,
    visibility: ExtraCursorVisibility,
}

impl ExtraCursorsKey {
    fn matches(
        &self,
        generation: u64,
        colors: &Arc<ResolvedColors>,
        visibility: ExtraCursorVisibility,
    ) -> bool {
        self.generation == generation
            && self.visibility == visibility
            && Arc::ptr_eq(&self.colors, colors)
    }
}

/// Resolve a colour of the extra-cursor pair through `colors`' palette.
fn resolve_extra_cursor_color(
    color: ExtraCursorColor,
    colors: &ResolvedColors,
) -> ResolvedExtraCursorColor {
    match color {
        ExtraCursorColor::Unset => ResolvedExtraCursorColor::Unset,
        ExtraCursorColor::Special => ResolvedExtraCursorColor::Special,
        ExtraCursorColor::Rgb(r, g, b) => ResolvedExtraCursorColor::Rgb(r, g, b),
        ExtraCursorColor::Indexed(index) => colors
            .palette
            .get(usize::from(index))
            .map_or(ResolvedExtraCursorColor::Unset, |&(r, g, b)| {
                ResolvedExtraCursorColor::Rgb(r, g, b)
            }),
    }
}

/// The placement list and the placeholder runs of a snapshot, each `None`
/// when empty.
type SnapshotPlacementLists = (
    Option<Arc<[ResolvedPlacement]>>,
    Option<Arc<[PlaceholderRun]>>,
);

// Re-export input types from `input` so existing `interface::` import paths
// continue to compile without modification.
pub use crate::input::{KeyModifiers, TerminalInputPayload};

use conv2::ValueFrom;

use crate::draw_hold::{DrawHold, FrameHold, SYNC_UPDATES_TIMEOUT_MS, SyncHold};
use crate::error::InterfaceError;
use crate::io::pane_spawn_env::ResolvedProgram;
use crate::io::{
    END_OF_ROW, FreminalPtyInputOutput, GuiReply, PaneSpawnEnv, PtySpawnConfig, ReplyQueue,
};
use crate::io::{
    FreminalTerminalSize, PtyRead, PtyWrite, ScrollTarget, SelectionShape, SelectionUnitKind,
    UnitRequestId, UnitRequestSlot,
};
use crate::reflow_log::{ReflowGeneration, ReflowSince};
use crate::snapshot::{
    ProgramStatusEntry, ResolvedSelectionUnit, ResolvedUnits, TerminalSnapshot, UnitResolution,
    WindowRows,
};
use crate::state::{ResumedOutput, TerminalSections, internal::TerminalState};
use crate::terminal_handler::{
    ConsentReceipt, InputHold, PacedProgress, PromptRestore, PtyResizeSend, PumpTrigger,
};
use crossbeam_channel::{Receiver, unbounded};
use freminal_buffer::buffer::{
    CommandBlocksGeneration, HistoryEpoch, HistoryWidth, HistoryWrap, MappedCell, ReflowRemap,
};
use freminal_buffer::image_store::InlineImage;
use freminal_buffer::placement_store::{PlaceholderRun, PlacementsGeneration, ResolvedPlacement};
use freminal_buffer::row::RowJoin;

use freminal_common::buffer_states::buffer_type::BufferType;
use freminal_common::buffer_states::command_block::CommandBlock;
use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentId};
use freminal_common::buffer_states::format_tag::FormatTag;
use freminal_common::buffer_states::modes::{
    alternate_scroll::AlternateScroll, application_escape_key::ApplicationEscapeKey,
    decanm::Decanm, decarm::Decarm, decbkm::Decbkm, decckm::Decckm, keypad::KeypadMode, lnm::Lnm,
    meta_sends_escape::MetaSendsEscape, mouse::MouseEncoding, mouse::MouseTrack,
    paste_events::PasteEvents, rl_bracket::RlBracket, s8c1t::S8c1t,
};
use freminal_common::buffer_states::multi_cursor::{
    ExtraCursorColor, ExtraCursors, ResolvedExtraCursorColor,
};
use freminal_common::buffer_states::multicell_span::MulticellSpan;
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_common::colors::ResolvedColors;

use freminal_common::{args::Args, buffer_states::tchar::TChar, send_or_log};

/// Mode-related fields extracted from the emulator state for a snapshot.
///
/// Factored out so `build_snapshot` stays within Clippy's 100-line limit.
struct SnapshotModeFields {
    bracketed_paste: RlBracket,
    paste_events: PasteEvents,
    mouse_tracking: MouseTrack,
    mouse_encoding: MouseEncoding,
    repeat_keys: Decarm,
    cursor_key_app_mode: Decckm,
    keypad_app_mode: KeypadMode,
    vt52_mode: Decanm,
    skip_draw: bool,
    modify_other_keys: u8,
    application_escape_key: ApplicationEscapeKey,
    backarrow_sends_bs: Decbkm,
    alternate_scroll: AlternateScroll,
    line_feed_mode: Lnm,
    s8c1t: S8c1t,
    meta_sends_escape: MetaSendsEscape,
    kitty_keyboard_flags: u32,
}

#[must_use]
pub fn split_format_data_for_scrollback(
    tags: Vec<FormatTag>,
    scrollback_split: usize,
    visible_end: usize,
    include_scrollback: bool,
) -> TerminalSections<Vec<FormatTag>> {
    let scrollback_tags = if include_scrollback {
        tags.iter()
            .filter(|tag| tag.start < scrollback_split)
            .cloned()
            .map(|mut tag| {
                tag.end = tag.end.min(scrollback_split);
                tag
            })
            .collect()
    } else {
        Vec::new()
    };

    let canvas_tags: Vec<FormatTag> = tags
        .into_iter()
        .filter(|tag| tag.end > scrollback_split && tag.end <= visible_end)
        .map(|mut tag| {
            tag.start = tag.start.saturating_sub(scrollback_split);
            if tag.end != usize::MAX {
                tag.end -= scrollback_split;
            }
            tag
        })
        .collect();

    TerminalSections {
        scrollback: scrollback_tags,
        visible: canvas_tags,
    }
}

/// Where the frame hold reads the time in test builds.
#[cfg(any(test, feature = "test-utils"))]
#[derive(Debug, Clone, Copy, Default)]
enum FrameHoldClock {
    /// The system clock.
    #[default]
    System,
    /// A time the test sets and advances.
    Manual(Instant),
}

/// Capacity, in messages, of the bounded queue that carries terminal-generated
/// replies to the PTY writer thread.
///
/// Each message is a single reply (one DA1 answer, one XTGETTCAP name, ...).
/// This bound is on the **number of messages**; the queue is additionally
/// bounded in bytes by [`MAX_QUEUED_REPLY_BYTES`]. Most replies are small
/// (with the XTGETTCAP caps, `MAX_XTGETTCAP_NAMES` and
/// `MAX_XTGETTCAP_NAME_HEX_LEN`, each is bounded), but some are not: an OSC 52
/// query reply carries the clipboard contents (only when
/// `allow_clipboard_read` is on), and a reply routed back from the GUI can be
/// larger than a DA answer. A message bound alone would therefore allow this
/// capacity times the largest reply, which is why the byte budget exists.
///
/// The capacity is generous because a legitimate client can have hundreds of
/// replies outstanding at once (for example many kitty graphics transmissions
/// sent with `q=0`, each answered). Replies arriving while the queue is full
/// are dropped. User input does not use this queue.
pub const REPLY_QUEUE_CAPACITY: usize = 1024;

/// Budget, in bytes, for the replies queued on the bounded reply channel and
/// not yet written to the PTY.
///
/// The handler drops a reply that would push the queued total past this, unless
/// the queue is empty: a single reply larger than the budget (a big clipboard
/// answer) is still sent when nothing else is waiting. This is the byte-side
/// companion of [`REPLY_QUEUE_CAPACITY`], which bounds messages only.
pub const MAX_QUEUED_REPLY_BYTES: usize = 4 * 1024 * 1024;

/// Change signal carried forward across snapshots the GUI will not render.
///
/// `scroll_changed` is edge-triggered: it is computed by diffing the current
/// snapshot against the *previous* one. That is only sound if the GUI renders
/// every snapshot — and it does not. A snapshot with `skip_draw = true`
/// (Synchronized Output, DEC `?2026`) is deliberately dropped by the GUI
/// without inspecting its content, so the edge it reported is never acted on.
/// The next snapshot then diffs against the dropped one, finds no *further*
/// change, and reports `scroll_changed = false`.
///
/// The result is a permanently stale screen: an application that wraps a
/// scroll in `?2026h` … `?2026l` loses the whole update whenever a PTY read
/// boundary falls between the scroll and the closing `?2026l`, and nothing
/// redraws until an unrelated event forces a rebuild.
///
/// This type closes that gap by making the signal **level-triggered across
/// skipped frames**: an edge observed while `skip_draw` is set is accumulated
/// here and replayed on the first snapshot the GUI will actually render.
///
/// This type used to carry a parallel `content` flag for the equivalent
/// `content_changed` bool. Both that bool and this deferral for it are gone:
/// `TerminalSnapshot::row_epochs` is a
/// monotonic per-row stamp compared against a baseline the *consumer* holds,
/// not an edge diffed against the previous snapshot, so a skipped frame
/// cannot lose it — there is nothing left to defer. The content case is not an
/// oversight here; it was fixed by removing the bool that needed deferring,
/// not by extending the deferral.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct DeferredChangeFlags {
    /// A `scroll_changed` edge that has not yet reached a rendered snapshot.
    scroll: bool,
}

impl DeferredChangeFlags {
    /// Combine this frame's freshly computed scroll edge with anything owed
    /// from previously skipped frames, and return the value the snapshot
    /// should actually carry.
    ///
    /// When the frame will be skipped the accumulated signal is retained, so
    /// it survives an arbitrarily long run of skipped frames. When the frame
    /// will be rendered the debt is paid and cleared.
    const fn resolve_for_frame(&mut self, skip_draw: bool, scroll_changed: bool) -> bool {
        let scroll = scroll_changed || self.scroll;

        self.scroll = skip_draw && scroll;

        scroll
    }
}

/// Whether [`TerminalEmulator::return_to_live_bottom`] changed the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMove {
    /// The view was scrolled back and now sits at the live bottom, so the
    /// published snapshot is out of date.
    Moved,
    /// The view was already at the live bottom; nothing changed.
    Unchanged,
}

/// The row at the top of a scrolled-back view, named so it can be found again
/// after a resize or output has moved the live bottom.
#[derive(Debug, Clone, Copy)]
struct ScrolledViewTop {
    /// The row's logical number when it was noted.
    row: RowNumber,
    /// The reflow generation `row` was numbered in; reflows after it are
    /// followed to find where the row's text went.
    numbered_in: ReflowGeneration,
    /// The history `row` was taken from. When the buffer's history has since
    /// been erased or swapped away, the row names nothing and the view goes to
    /// the live bottom instead of being treated as evicted.
    history: HistoryEpoch,
}

/// The view as it was before output was applied.
#[derive(Debug, Clone, Copy)]
enum ViewBeforeOutput {
    /// Following the live bottom.
    AtLiveBottom,
    /// Scrolled back onto this row, to find again afterwards.
    OnRow(ScrolledViewTop),
    /// Scrolled back with no row to keep: the alternate screen was showing.
    OnNoRow,
}

/// Whether output applied at the live bottom drops a command-block fold
/// extension of the flatten window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FoldAtBottom {
    ClearIfExtended,
    Leave,
}

/// The most cells [`TerminalEmulator::command_texts`] reads for one batch of
/// output. A cell of text is at least a byte, so this is as much as the command
/// text a pane can have waiting for the GUI.
pub const MAX_COMMAND_CELLS_PER_BATCH: usize = 256 * 1024;

pub struct TerminalEmulator {
    pub internal: TerminalState,
    /// PTY I/O layer (holds the terminfo `TempDir` and child-exit receiver).
    /// `None` in headless/benchmark mode where no PTY is started.
    pty_io: Option<FreminalPtyInputOutput>,
    write_tx: crossbeam_channel::Sender<PtyWrite>,
    /// Cached flat representation of the visible window from the last
    /// `build_snapshot` call.  `None` until the first snapshot is built.
    ///
    /// Stored as two separate `Arc<Vec<T>>` matching the types in
    /// `TerminalSnapshot`, so the clean path (no dirty rows) hands them
    /// directly into the snapshot with a refcount bump — no Vec allocation.
    previous_visible_snap: VisibleSnap,
    /// The `Arc<[CommandBlock]>` handed to the last snapshot, with the buffer's
    /// command-block generation it was built from.
    ///
    /// Building the slice clones every block (heap `String`s included), which
    /// is far costlier than the rest of a clean snapshot at the 10 000-block
    /// cap, while the blocks change only on OSC 133 events and pruning. While
    /// the generation is unchanged the same `Arc` is handed out again.
    command_blocks_cache: Option<(CommandBlocksGeneration, Arc<[CommandBlock]>)>,
    /// The bottom row of the last window that may cut rows, and the column of
    /// its last cell. A snapshot that reuses the one before it unpacks
    /// nothing, and that row may be in compressed scrollback by then.
    window_row_end: Option<(RowNumber, usize)>,
    /// The `Arc<[ProgramStatusEntry]>` handed to the last snapshot, with the
    /// program-status record generation it was built from.
    ///
    /// The records change only on an OSC 7501 report or a lifetime event, so
    /// while the generation is unchanged the same `Arc` is handed out again
    /// and the GUI can tell "nothing new" with `Arc::ptr_eq`.
    program_status_cache: Option<(u64, Arc<[ProgramStatusEntry]>)>,
    /// The `Arc<[RowJoin]>` handed to the last snapshot.
    ///
    /// Joins change rarely, so each snapshot compares the window's joins with
    /// these without allocating and hands the same `Arc` out again when they
    /// are equal; see [`Self::snapshot_row_joins`].
    row_joins_cache: Option<Arc<[RowJoin]>>,

    /// The newest answer to a selection-unit request of each slot, published by
    /// every snapshot until a newer request of the same slot replaces it. See
    /// [`Self::resolve_selection_unit`].
    resolved_units: ResolvedUnits,
    /// The `Arc<ExtraCursors>` handed to the last snapshot, with the key it
    /// was built for: the extras' generation, the resolved-colour `Arc` the
    /// palette lookup used, and whether the view was scrolled back.
    ///
    /// The extras change only on a multiple-cursors request, but their colours
    /// are resolved through the palette, so an OSC 4 change must rebuild them
    /// too; while the key is unchanged the same `Arc` is handed out again.
    extra_cursors_cache: Option<(ExtraCursorsKey, Arc<ExtraCursors>)>,
    /// The `Arc<[ResolvedPlacement]>` handed to the last snapshot as
    /// `image_placements`, with the key it was built for. See
    /// [`ImagePlacementsCache`].
    ///
    /// Resolving and filtering the placements allocates, while they change only
    /// when an image is put, moved or deleted, so an idle terminal reuses the
    /// list. One slot, as the active screen is the only one a snapshot shows;
    /// a screen switch changes the generation and so rebuilds it.
    image_placements_cache: Option<ImagePlacementsCache>,
    /// The list handed to the last snapshot as `multicells` (`None` when empty),
    /// with the row-epoch `Arc` of the merge it came from.
    ///
    /// Every merge that touches the window replaces its row-epoch `Arc`, so
    /// while the same one is handed out the block slices cannot have changed,
    /// and an idle terminal reuses the list without asking the buffer. The
    /// cache holds the epoch `Arc` itself, so its allocation cannot be reused
    /// for a later merge's epochs while the entry lives.
    multicells_cache: Option<MulticellsCache>,
    /// The flatten cache for the buffer that is **not** currently active.
    ///
    /// On a primary↔alternate switch we cannot reuse the active
    /// `previous_visible_snap` (it holds the other buffer's content), but we
    /// also must not force a needless re-flatten when returning to a buffer
    /// whose restored content is byte-identical to what we last rendered on
    /// it. So instead of dropping the cache on a switch, we **swap** it with
    /// the stashed cache for the buffer we are switching *to* (avoiding a
    /// one-frame full redraw on every alt/primary switch). The very next flatten then compares
    /// against the correct same-buffer baseline, and `switch_to_primary` restoring
    /// byte-identical primary rows no longer forces a full-flatten redraw.
    ///
    /// `previous_visible_snap` always holds the cache for the buffer identified
    /// by `previous_screen`; this field holds the other one.
    stashed_visible_snap_other_buffer: VisibleSnap,
    /// The screen the previous snapshot was taken on.  Used to detect primary↔alternate transitions and swap
    /// `previous_visible_snap` with `stashed_visible_snap_other_buffer` so the
    /// wrong buffer's content is never reused across a switch, while the
    /// correct same-buffer baseline is preserved for change detection.
    previous_screen: BufferType,
    /// Scroll offset requested by the GUI (rows from the bottom, 0 = live).
    ///
    /// Updated when an `InputEvent::ScrollView` is received, by resolving the
    /// row it names (`set_requested_scroll_target`).
    ///
    /// A resize or new PTY output translates a nonzero offset instead of
    /// keeping it: the offset counts rows from the live bottom, which both
    /// move, so [`TerminalEmulator::handle_resize_event`] and
    /// [`TerminalEmulator::handle_incoming_data`] note the row at the top of
    /// the view before and recompute the offset from where that text lands
    /// afterwards. An offset of 0 follows the live bottom. Output that
    /// switches to or from the alternate screen returns the view to 0.
    requested_scroll_offset: usize,
    /// Number of extra rows the GUI wants flattened **above** the normal
    /// visible window (command-block fold support).
    ///
    /// Updated alongside `requested_scroll_offset` when an
    /// `InputEvent::ScrollView` is received. When the GUI has folds active
    /// in the visible window, it requests extra rows so the renderer can fill
    /// the screen after collapsing folds (keeping the live bottom pinned).
    /// `0` for the common case (no folds). Kept while new PTY output leaves
    /// the view scrolled back; cleared together with the scroll offset
    /// whenever the view ends at the live bottom (including on the alternate
    /// screen), because leaving it stale would extend the flatten window
    /// above the live bottom against a buffer with no fold there.
    extra_flatten_rows: usize,
    /// The **effective** scroll offset used for the previous snapshot — i.e.
    /// `requested_scroll_offset` after clamping to `max_scroll_offset`, and
    /// forced to `0` on the alternate screen. Deliberately NOT named
    /// `previous_requested_*`: it is compared against the effective value
    /// computed each frame, not against the raw request, so a request that
    /// clamps to the same effective offset correctly does not invalidate the
    /// cache. When it differs, the visible window has moved and the cached
    /// snapshot must be invalidated.
    previous_effective_scroll_offset: usize,
    /// The logical number of the row at the top of the window the previous
    /// snapshot flattened. Eviction renumbers nothing but moves the window's
    /// first row, so a view that keeps the same offset over different rows
    /// (pinned to the oldest retained row while output evicts) is told apart
    /// from an unchanged one by this, which the offset alone cannot do.
    previous_window_top: RowNumber,
    /// The **effective** extra-row count used for the previous snapshot — i.e.
    /// `extra_flatten_rows` after clamping to the rows actually available
    /// above the window, and forced to `0` on the alternate screen. Same
    /// naming reasoning as `previous_effective_scroll_offset` above. When it
    /// differs, the flatten window grew or shrank and the cached snapshot must
    /// be invalidated.
    previous_effective_extra_rows: usize,
    /// The terminal dimensions (cols, rows) at the time of the previous
    /// snapshot.  When these change (e.g. after a pane resize), the cached
    /// snapshot must be invalidated — it was built for a different grid size.
    previous_term_size: (usize, usize),
    /// The instant at which `SynchronizedUpdates::DontDraw` was first observed
    /// during `build_snapshot`.  Used to enforce the 200 ms auto-resume timeout:
    /// if `DontDraw` is still active when this deadline passes, the mode is
    /// automatically reset to `Draw` and rendering resumes.
    ///
    /// `None` when `SynchronizedUpdates` is not currently `DontDraw`.
    ///
    /// NOTE: The timeout is implemented here in `TerminalEmulator::build_snapshot()`
    /// rather than inside `SynchronizedUpdates` itself (which is a pure data type).
    /// See `freminal-common/src/buffer_states/modes/sync_updates.rs` for the spec
    /// references.
    dont_draw_entered_at: Option<Instant>,
    /// Holds snapshots back from being drawn while a chunked graphics transfer
    /// is in progress, combined with the `?2026` suppression above.
    draw_hold: DrawHold,
    /// Where the frame hold reads the time: the system clock, or a time a test
    /// sets and advances itself.
    #[cfg(any(test, feature = "test-utils"))]
    frame_hold_clock: FrameHoldClock,
    /// Change signals owed to the GUI from snapshots it was told to skip.
    ///
    /// See [`DeferredChangeFlags`] for why edge-triggered change detection is
    /// unsound in the presence of `skip_draw`, and the permanently stale
    /// screen it can cause.
    deferred_changes: DeferredChangeFlags,
}

impl TerminalEmulator {
    /// Creates a headless terminal emulator for benchmarks or tests.
    ///
    /// This version skips PTY setup and I/O threads, initializing only the
    /// fields required for data processing and snapshot building.
    #[must_use]
    pub fn dummy_for_bench() -> Self {
        use crossbeam_channel::unbounded;

        let (write_tx, _write_rx) = unbounded();

        Self {
            internal: TerminalState::default(),
            pty_io: None,
            write_tx,
            previous_visible_snap: None,
            command_blocks_cache: None,
            window_row_end: None,
            program_status_cache: None,
            row_joins_cache: None,
            resolved_units: ResolvedUnits::default(),
            extra_cursors_cache: None,
            image_placements_cache: None,
            multicells_cache: None,
            stashed_visible_snap_other_buffer: None,
            previous_screen: BufferType::Primary,
            requested_scroll_offset: 0,
            extra_flatten_rows: 0,
            previous_effective_scroll_offset: 0,
            previous_window_top: RowNumber::ZERO,
            previous_effective_extra_rows: 0,
            previous_term_size: (0, 0),
            dont_draw_entered_at: None,
            draw_hold: DrawHold::default(),
            #[cfg(any(test, feature = "test-utils"))]
            frame_hold_clock: FrameHoldClock::default(),
            deferred_changes: DeferredChangeFlags::default(),
        }
    }

    /// Creates a headless terminal emulator without a PTY.
    ///
    /// No PTY is spawned.  The returned `Receiver<PtyWrite>` drains any
    /// escape-sequence responses that the emulator's handler sends (DA, CPR,
    /// etc.) so channels never block.  The caller feeds data via
    /// `handle_incoming_data`.
    ///
    /// Used by playback mode, tests, and benchmarks.
    ///
    /// Keeps a single **unbounded** channel for both user input and replies
    /// (unlike [`Self::new`], which bounds replies with
    /// [`REPLY_QUEUE_CAPACITY`]): the caller drains the returned receiver, and
    /// the fuzz harness relies on seeing every reply.
    #[must_use]
    pub fn new_headless(scrollback_limit: Option<usize>) -> (Self, Receiver<PtyWrite>) {
        use crossbeam_channel::unbounded;

        let (write_tx, write_rx) = unbounded();

        let emulator = Self {
            internal: TerminalState::new(write_tx.clone(), scrollback_limit),
            pty_io: None,
            write_tx,
            previous_visible_snap: None,
            command_blocks_cache: None,
            window_row_end: None,
            program_status_cache: None,
            row_joins_cache: None,
            resolved_units: ResolvedUnits::default(),
            extra_cursors_cache: None,
            image_placements_cache: None,
            multicells_cache: None,
            stashed_visible_snap_other_buffer: None,
            previous_screen: BufferType::Primary,
            requested_scroll_offset: 0,
            extra_flatten_rows: 0,
            previous_effective_scroll_offset: 0,
            previous_window_top: RowNumber::ZERO,
            previous_effective_extra_rows: 0,
            previous_term_size: (0, 0),
            dont_draw_entered_at: None,
            draw_hold: DrawHold::default(),
            #[cfg(any(test, feature = "test-utils"))]
            frame_hold_clock: FrameHoldClock::default(),
            deferred_changes: DeferredChangeFlags::default(),
        };
        (emulator, write_rx)
    }

    /// Create a new terminal emulator
    ///
    /// `scrollback_limit` overrides the default scrollback history size when
    /// `Some(n)` is provided.  `None` keeps the compiled-in default (10000).
    ///
    /// `spawn_env` carries the pane's own spawn settings (what to run, working
    /// directory, extra environment, shell override, shell integration,
    /// resolved `TERM`); see [`PaneSpawnEnv`].  `args` supplies only `--shell`:
    /// the command line's positional command is not read here, so a command
    /// runs only in the panes whose `program` is a command.  The spawn
    /// environment's `term` is set on the child's environment and reported by
    /// XTGETTCAP `TN`, so the two cannot disagree.
    ///
    /// An `initial_size` one column wide starts the terminal, and the child, at
    /// [`MIN_COLUMNS`]: a resize would take it there anyway, after wide
    /// characters written before it were lost.
    ///
    /// # Errors
    ///
    pub fn new(
        args: &Args,
        scrollback_limit: Option<usize>,
        initial_size: FreminalTerminalSize,
        pane_id: u32,
        spawn_env: PaneSpawnEnv<'_>,
    ) -> Result<(Self, Receiver<PtyRead>), InterfaceError> {
        let PaneSpawnEnv {
            program,
            cwd,
            extra_env,
            shell_override,
            term_program,
            sudo_terminfo,
            term,
        } = spawn_env;
        let initial_size = spawn_size(initial_size);
        // Two channels feed the PTY writer thread:
        // `write_tx`, unbounded, carries user input; `reply_tx`, bounded,
        // carries terminal-generated replies, so output made of queries cannot
        // grow memory without bound when the child does not read its tty.
        let (write_tx, read_rx) = unbounded();
        let (reply_tx, reply_rx) = crossbeam_channel::bounded(REPLY_QUEUE_CAPACITY);
        // Bytes queued on `reply_tx` and not yet written; shared by the handler
        // (adds) and the PTY writer thread (subtracts).
        let queued_reply_bytes = Arc::new(AtomicUsize::new(0));
        // Latest-value slot for DECCOLM resizes, shared by the handler (stores)
        // and the PTY writer thread (takes), so repeated column-mode toggles
        // cannot grow the unbounded `write_tx` channel.
        let pending_resize = Arc::new(arc_swap::ArcSwapOption::const_empty());
        // Bounded: a held pane stalls the reader on this channel and so, through
        // the kernel's buffer, the program (see `PTY_READ_QUEUE_CAPACITY`).
        let (pty_tx, pty_rx) = crate::io::pty_read_channel();

        // A command runs only when the caller's `program` is one; the shell
        // chain (pane override, then `--shell`) applies otherwise.  The
        // command line's own positional command is the caller's concern.
        let ResolvedProgram { command, shell } =
            program.resolve(shell_override, args.shell.as_deref());

        let io = FreminalPtyInputOutput::new(
            read_rx,
            ReplyQueue {
                rx: reply_rx,
                queued_bytes: Arc::clone(&queued_reply_bytes),
                pending_resize: Arc::clone(&pending_resize),
            },
            pty_tx,
            PtySpawnConfig {
                command,
                shell,
                cwd,
                extra_env,
                term_program,
                sudo_terminfo,
                term,
            },
            &initial_size,
            pane_id,
        )?;

        // The model starts at the size the child was spawned with, so the
        // first snapshot and the first size query agree with the kernel's
        // window size instead of the default grid.
        //
        // The handler answers queries through the bounded `reply_tx`.  The
        // state's own `write_tx` carries user input (`TerminalState::write`,
        // focus events), so it stays on the unbounded user channel: a full
        // reply queue must never block or drop a keystroke.
        let mut internal = TerminalState::with_size(reply_tx, scrollback_limit, &initial_size);

        send_or_log!(
            write_tx,
            PtyWrite::Resize(initial_size),
            "Failed to send resize to pty"
        );

        internal.write_tx = write_tx.clone();
        internal.handler.set_control_tx(write_tx.clone());
        internal.handler.set_reply_budget(queued_reply_bytes);
        internal.handler.set_pending_resize(pending_resize);
        // XTGETTCAP `TN` reports the same `TERM` the child was just given.
        internal.handler.set_term_name(term.clone());

        let ret = Self {
            internal,
            pty_io: Some(io),
            write_tx,
            previous_visible_snap: None,
            command_blocks_cache: None,
            window_row_end: None,
            program_status_cache: None,
            row_joins_cache: None,
            resolved_units: ResolvedUnits::default(),
            extra_cursors_cache: None,
            image_placements_cache: None,
            multicells_cache: None,
            stashed_visible_snap_other_buffer: None,
            previous_screen: BufferType::Primary,
            requested_scroll_offset: 0,
            extra_flatten_rows: 0,
            previous_effective_scroll_offset: 0,
            previous_window_top: RowNumber::ZERO,
            previous_effective_extra_rows: 0,
            previous_term_size: (0, 0),
            dont_draw_entered_at: None,
            draw_hold: DrawHold::default(),
            #[cfg(any(test, feature = "test-utils"))]
            frame_hold_clock: FrameHoldClock::default(),
            deferred_changes: DeferredChangeFlags::default(),
        };
        Ok((ret, pty_rx))
    }

    /// Return the child-exit receiver from the PTY I/O layer.
    ///
    /// Returns `Some(Receiver<ChildExitStatus>)` in normal mode (where a real PTY child
    /// process exists) or `None` in headless/benchmark/playback mode.
    ///
    /// Used by `main.rs` to add a third arm to the `select!` loop so the
    /// consumer thread can detect child exit on platforms (Windows) where the
    /// PTY read pipe does not close when the child exits.
    #[must_use]
    pub fn child_exit_rx(&self) -> Option<crossbeam_channel::Receiver<crate::io::ChildExitStatus>> {
        self.pty_io.as_ref().map(|io| io.child_exit_rx.clone())
    }

    /// Tell the emulator its child process has exited.
    ///
    /// Drops the program-status records that describe a running or blocked
    /// program (`working`, `blocked`); `idle`, `done` and `error` stay. Called
    /// by the PTY consumer on the thread that owns the emulator, once it
    /// learns the child ended.
    ///
    /// Every file-transfer session ends with the child: no new replies are
    /// sent, and replies already queued drain to the closed PTY.
    pub fn note_child_exited(&mut self) {
        self.internal.handler.note_child_exited();
    }

    /// Extract text from the full buffer for a selection range.
    ///
    /// Rows are stable logical [`RowNumber`]s and columns are 0-indexed.
    /// With [`SelectionShape::Block`] the same `start_col`..=`end_col` column
    /// range is extracted from every row, producing a rectangular block of text.
    /// Delegates to `Buffer::extract_text` or `Buffer::extract_block_text`,
    /// which clamp a start row that has been evicted to the oldest retained row.
    #[must_use]
    pub fn extract_selection_text(
        &self,
        start_row: RowNumber,
        start_col: usize,
        end_row: RowNumber,
        end_col: usize,
        shape: SelectionShape,
    ) -> String {
        let buf = self.internal.handler.buffer();
        match shape {
            SelectionShape::Block => buf.extract_block_text(start_row, start_col, end_row, end_col),
            SelectionShape::Linear => buf.extract_text(start_row, start_col, end_row, end_col),
        }
    }

    /// The text typed as `block`'s command, on one line: the rows from its
    /// command start (OSC 133 B) up to its output start (C), each trimmed,
    /// the blank ones left out, joined with single spaces. A soft wrap adds no
    /// space.
    ///
    /// `None` without both markers, when no text is left, or when the rows
    /// cannot be read within the cost limits. Reading stops, with `None`, as
    /// soon as the rows hold more than `max_bytes` bytes, counted before
    /// trimming. A program
    /// decides how far apart the markers are and how often a command ends, so a
    /// command of more rows than the screen is tall is not read, and nor is one
    /// whose reading would take a row in compressed scrollback: one of its own,
    /// or the top row of a text sizing block that reaches down into it.
    #[must_use]
    pub fn command_text(&self, block: &CommandBlock, max_bytes: usize) -> Option<String> {
        let mut bytes_left = max_bytes;
        let mut cells_left = MAX_COMMAND_CELLS_PER_BATCH;
        self.read_command_text(block, &mut bytes_left, &mut cells_left)
    }

    /// [`Self::command_text`] for each of the `blocks` a batch of output
    /// finished, in order.
    ///
    /// A program decides how many there are, so the batch as a whole is
    /// bounded: the newest are read first, at most `newest` of them, until
    /// `max_bytes` bytes of text have been built or the rows read hold
    /// [`MAX_COMMAND_CELLS_PER_BATCH`] cells. What is read and yields no text
    /// counts all the same.
    #[must_use]
    pub fn command_texts(
        &self,
        blocks: &[CommandBlock],
        newest: usize,
        max_bytes: usize,
    ) -> Vec<Option<String>> {
        let mut bytes_left = max_bytes;
        let mut cells_left = MAX_COMMAND_CELLS_PER_BATCH;
        let mut texts: Vec<Option<String>> = blocks
            .iter()
            .rev()
            .enumerate()
            .map(|(newer, block)| {
                if newer >= newest || bytes_left == 0 {
                    return None;
                }
                self.read_command_text(block, &mut bytes_left, &mut cells_left)
            })
            .collect();
        texts.reverse();
        texts
    }

    /// [`Self::command_text`] against `bytes_left`, which pays for the text
    /// built, and `cells_left`, which pays for the rows read. Nothing is looked
    /// at once the cells are spent; the command that spends them is still read,
    /// so the overrun is at most a screenful.
    fn read_command_text(
        &self,
        block: &CommandBlock,
        bytes_left: &mut usize,
        cells_left: &mut usize,
    ) -> Option<String> {
        if *cells_left == 0 {
            return None;
        }
        let buffer = self.internal.handler.buffer();
        let start = buffer.row_index_of(block.command_start_row?)?;
        let end = buffer.row_index_of(block.output_start_row?)?;
        let rows = buffer.rows().get(start..end)?;
        if rows.is_empty() || rows.len() > buffer.terminal_height() {
            return None;
        }
        // A row's width bounds the blanks a copy can pad it with.
        let cells = rows.iter().fold(0usize, |cells, row| {
            cells.saturating_add(row.stored_cell_count().max(row.max_width()))
        });
        *cells_left = cells_left.saturating_sub(cells);
        let (text, built) = buffer.extract_text_unpacked(
            buffer.row_number_at(start),
            0,
            buffer.row_number_at(end - 1),
            END_OF_ROW,
            *bytes_left,
        );
        *bytes_left = bytes_left.saturating_sub(built);
        let text = text?;
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        (!lines.is_empty()).then(|| lines.join(" "))
    }

    /// Extract text for a selection whose rows are numbered as of the reflow
    /// generation `reflow`.
    ///
    /// A width-changing resize renumbers every row, and a resize that drops
    /// blank rows from the bottom re-issues their numbers, so a request formed
    /// before one names different text afterwards. When `reflow` is current
    /// this is [`Self::extract_selection_text`]. When later reflows are still
    /// in the log, both corners are carried through each of them in order, and
    /// the text between the translated corners is extracted. A corner past the
    /// last row (Select All in a terminal younger than its window is tall)
    /// stays past the last row and extracts as it did before. If a corner's
    /// row was evicted, or dropped as blank, before a later entry, or the log
    /// no longer reaches back to `reflow` (so the request no longer names
    /// known text), the result is the empty string.
    #[must_use]
    pub fn extract_selection_text_since(
        &self,
        reflow: ReflowGeneration,
        start_row: RowNumber,
        start_col: usize,
        end_row: RowNumber,
        end_col: usize,
        shape: SelectionShape,
    ) -> String {
        match self.internal.handler.reflow_log().since(reflow) {
            ReflowSince::Current => {
                self.extract_selection_text(start_row, start_col, end_row, end_col, shape)
            }
            ReflowSince::Stages(stages) => {
                // A corner past the last row (Select All in a young terminal)
                // stays past the new last row; the extraction clamps it.
                let carry = |row: RowNumber, col: usize| {
                    stages.iter().try_fold((row, col), |(row, col), stage| {
                        match stage.follow_cell(row, col) {
                            MappedCell::At(row, col) => Some((row, col)),
                            MappedCell::Gone => None,
                        }
                    })
                };
                // The end of a row is not a column of it until a reflow has
                // re-wrapped the row.
                let end_column = (end_col != END_OF_ROW).then_some(end_col);
                let end = ReflowRemap::follow_end(stages.iter().copied(), end_row, end_column)
                    .map(|(row, col)| (row, col.unwrap_or(END_OF_ROW)));
                match (carry(start_row, start_col), end) {
                    (Some((start_row, start_col)), Some((end_row, end_col))) => {
                        self.extract_selection_text(start_row, start_col, end_row, end_col, shape)
                    }
                    _ => String::new(),
                }
            }
            ReflowSince::Gap => String::new(),
        }
    }

    /// The GUI settled request `id` with `answer`: the user's decision, or the
    /// reason no prompt was shown.
    ///
    /// The handler's registry routes the answer to the request's owner and
    /// returns it in the receipt. An id that is not pending (never asked,
    /// already answered, or withdrawn) is ignored.
    pub fn receive_consent_answer(
        &mut self,
        id: ConsentId,
        answer: ConsentAnswer,
    ) -> ConsentReceipt {
        let receipt = self.internal.deliver_consent(id, answer);
        // The answer may have run the command that waited for it, and with
        // nothing held behind that command no batch ends to record the rows it
        // renumbered. A corpus cut before they are recorded would have the new
        // numbers under the old reflow generation.
        self.internal.handler.record_scroll_reflow_remap();
        receipt
    }

    /// The GUI has translated its row anchors through every reflow up to and
    /// including `generation`: drop those entries from the reflow log.
    pub fn acknowledge_reflow(&mut self, generation: ReflowGeneration) {
        self.internal.handler.acknowledge_reflow(generation);
    }

    /// Drop every scrollback row, for the user's "clear scrollback", and return
    /// the view to the live bottom. The visible screen is unaffected, except
    /// that a text-sizing block reaching from the scrollback onto it is erased
    /// whole.
    pub fn clear_scrollback(&mut self) {
        self.internal.handler.buffer_mut().erase_scrollback();
        self.set_requested_scroll_offset(0);
        self.internal.handler.advance_output_generation();
    }

    /// Process a chunk of raw PTY bytes.
    ///
    /// This wraps `TerminalState::handle_incoming_data` for the consumer thread.
    /// A view scrolled back into the primary screen's history stays on the
    /// same text while output arrives: the offset counts rows from the live
    /// bottom, which output moves, so the row at the top of the view is noted
    /// by number first and the offset recomputed from it afterwards. That
    /// holds through new lines, scrollback eviction (the view pins to the
    /// oldest retained row) and a reflow the output causes (such as a shell's
    /// redraw after a resize). A view at the live bottom keeps following it.
    ///
    /// The view returns to the live bottom when the output switches to or from
    /// the alternate screen, or erases the scrollback (the row it showed is
    /// gone). It also drops any command-block fold extension of the flatten
    /// window (`extra_flatten_rows`) at that point, or when output arrives at
    /// the live bottom: a fold extension is measured against a buffer that
    /// output has changed.
    pub fn handle_incoming_data(&mut self, incoming: &[u8]) {
        let view = self.note_view_before_output();
        self.internal.handle_incoming_data(incoming);
        self.settle_view_after_output(view, FoldAtBottom::ClearIfExtended);
    }

    /// Run `apply`, which may act on output that waited behind a partly
    /// applied file-transfer packet, and keep the scrolled-back view on its
    /// row through it, as [`Self::handle_incoming_data`] does for fresh bytes.
    ///
    /// Held output reaches the buffer from the pump, a consent answer's
    /// expiry and the end of the program, not only from a read, so each of
    /// those goes through here. With nothing waiting, `apply` can change no
    /// row and runs as it is, which keeps the idle pump free of the noting.
    fn resume_keeping_view<R>(&mut self, apply: impl FnOnce(&mut TerminalState) -> R) -> R {
        if !self.internal.has_deferred_outputs() {
            return apply(&mut self.internal);
        }
        let view = self.note_view_before_output();
        let result = apply(&mut self.internal);
        // A resume that stopped again at another held packet has applied
        // some output but not necessarily at the live bottom; the fold
        // extension is dropped only once the output has really flowed.
        let fold_at_bottom = match self.internal.handler.input_hold() {
            InputHold::Held => FoldAtBottom::Leave,
            InputHold::Flowing => FoldAtBottom::ClearIfExtended,
        };
        self.settle_view_after_output(view, fold_at_bottom);
        result
    }

    /// What the view was before output that is about to be applied.
    fn note_view_before_output(&self) -> ViewBeforeOutput {
        match self.note_scrolled_view_top() {
            Some(top) => ViewBeforeOutput::OnRow(top),
            None if self.requested_scroll_offset > 0 => ViewBeforeOutput::OnNoRow,
            None => ViewBeforeOutput::AtLiveBottom,
        }
    }

    /// Put the view back on the row it showed before the output, or at the
    /// live bottom when there is no such row any more.
    fn settle_view_after_output(&mut self, view: ViewBeforeOutput, fold_at_bottom: FoldAtBottom) {
        match view {
            ViewBeforeOutput::OnRow(top) => {
                self.requested_scroll_offset = self.scroll_offset_below(top);
                if self.requested_scroll_offset == 0 {
                    self.reset_scroll_offset();
                }
            }
            ViewBeforeOutput::OnNoRow => self.reset_scroll_offset(),
            // At the live bottom: only touch the state when there is a fold
            // extension to clear, so ordinary output (the common case) does
            // not needlessly invalidate the snapshot cache.
            ViewBeforeOutput::AtLiveBottom => {
                if fold_at_bottom == FoldAtBottom::ClearIfExtended && self.extra_flatten_rows > 0 {
                    self.reset_scroll_offset();
                }
            }
        }
    }

    /// The row at the top of the scrolled-back view, to find again after the
    /// buffer has changed under it. `None` at the live bottom and on the
    /// alternate screen, where there is nothing to keep.
    ///
    /// A requested offset that clamps to 0 (there is no scrollback to scroll
    /// into) is a view at the live bottom, and gets `None` too: noting the
    /// live top row would pin a view that is really following the output.
    ///
    /// The reflow generation is recorded with the row so that a reflow in
    /// between can be followed.
    fn note_scrolled_view_top(&self) -> Option<ScrolledViewTop> {
        if self.requested_scroll_offset == 0
            || self.internal.handler.buffer().max_scroll_offset() == 0
        {
            return None;
        }
        self.internal
            .handler
            .scrolled_view_top_row(self.requested_scroll_offset)
            .map(|row| ScrolledViewTop {
                row,
                numbered_in: self.internal.handler.reflow_log().latest(),
                history: self.internal.handler.buffer().history_epoch(),
            })
    }

    /// The scroll offset that puts the noted row back at the top of the view
    /// in the buffer as it is now. Also the answer when the screen has become
    /// the alternate one, which has no scrollback to be scrolled into, and
    /// when the history the row came from has been erased or swapped away
    /// (even if the screen is primary again by now): the view goes to the live
    /// bottom.
    fn scroll_offset_below(&self, top: ScrolledViewTop) -> usize {
        let buffer = self.internal.handler.buffer();
        if buffer.is_alternate_screen() || buffer.history_epoch() != top.history {
            return 0;
        }
        self.internal
            .handler
            .scroll_offset_for_top_row(top.row, top.numbered_in)
    }

    /// Copy out the shell prompt that is open, to keep across a full reset.
    ///
    /// Returns `None` while output is held behind a partly applied
    /// file-transfer packet. See
    /// [`TerminalHandler::capture_prompt_for_reset`](crate::terminal_handler::TerminalHandler::capture_prompt_for_reset).
    #[must_use]
    pub fn capture_prompt_for_reset(&self) -> Option<PromptRestore> {
        // Bytes fed while output is held are kept unparsed, so a reset fed now
        // would take effect after the restore instead of before it.
        if self.internal.defers_new_input() {
            return None;
        }
        self.internal.handler.capture_prompt_for_reset()
    }

    /// Put a captured prompt back after a full reset.
    ///
    /// The rows it writes are marked dirty in the buffer, which is what the
    /// next [`Self::build_snapshot`] reads, so no other signal needs setting.
    /// See [`TerminalHandler::restore_prompt_after_reset`](crate::terminal_handler::TerminalHandler::restore_prompt_after_reset).
    pub fn restore_prompt_after_reset(&mut self, restore: PromptRestore) {
        self.internal.handler.restore_prompt_after_reset(restore);
        // Written outside the parser, after the reset's own batch ended.
        self.internal.handler.advance_output_generation();
    }

    pub const fn win_size(&mut self) -> (usize, usize) {
        self.internal.win_size()
    }

    /// Set the terminal window dimensions in characters and notify the PTY of the size change.
    ///
    /// Updates the internal buffer to the new `(width_chars × height_chars)` grid and, if the
    /// dimensions have changed, sends a `PtyWrite::Resize` through the write channel so that
    /// the kernel's tty layer (TIOCSWINSZ) sees the new size.
    ///
    /// A width below [`MIN_COLUMNS`] is taken as that many, here and not only in the buffer, so
    /// that the program is told the size the buffer has.
    ///
    /// # Errors
    /// Returns an error if the `PtyWrite::Resize` message cannot be sent through the channel.
    pub fn set_win_size(
        &mut self,
        width_chars: usize,
        height_chars: usize,
        font_pixel_width: usize,
        font_pixel_height: usize,
    ) -> Result<(), InterfaceError> {
        let width_chars = width_chars.max(MIN_COLUMNS);
        let (old_width, old_height) = self.internal.win_size();
        self.internal.set_win_size(
            width_chars,
            height_chars,
            u32::value_from(font_pixel_width).unwrap_or(0),
            u32::value_from(font_pixel_height).unwrap_or(0),
        );

        if old_width != width_chars || old_height != height_chars {
            // A resize can clip or re-wrap text.
            self.internal.handler.advance_output_generation();
            // TIOCGWINSZ expects total window pixel dimensions, not per-cell.
            // Routed through the pending-resize slot so it stays ordered with
            // DECCOLM resizes (see `route_pty_resize`).
            if let PtyResizeSend::Message(msg) =
                self.internal
                    .handler
                    .route_pty_resize(FreminalTerminalSize {
                        width: width_chars,
                        height: height_chars,
                        pixel_width: font_pixel_width.saturating_mul(width_chars),
                        pixel_height: font_pixel_height.saturating_mul(height_chars),
                    })
            {
                self.write_tx
                    .send(msg)
                    .map_err(|e| InterfaceError::PtySendFailed(e.to_string()))?;
            }
        }

        Ok(())
    }

    /// Wrap the history a program's column switch left at another width.
    ///
    /// The caller decides when: only once the terminal is quiet, because this
    /// costs what the history costs, and a program can switch columns as often
    /// as it likes. A scrolled-back view stays on the row at its top, as on a
    /// resize.
    pub fn wrap_pending_history(&mut self) -> HistoryWrap {
        let view_top = self.note_scrolled_view_top();
        let wrapped = self.internal.handler.wrap_pending_history();
        if wrapped == HistoryWrap::Wrapped {
            self.internal.handler.advance_output_generation();
            if let Some(top) = view_top {
                self.requested_scroll_offset = self.scroll_offset_below(top);
            }
        }
        wrapped
    }

    /// Handle a resize event delivered via the `InputEvent` channel.
    ///
    /// This is called by the PTY consumer thread (or, currently, the inline
    /// `input_rx` receiver in `main.rs`) when the GUI detects a change in
    /// terminal dimensions.  It updates the emulator's internal size and
    /// forwards a `PtyWrite::Resize` to the PTY writer so the kernel's tty
    /// layer sees the new window size.
    ///
    /// Unlike `set_win_size`, this method does not need to return `Result`
    /// because send failures are logged rather than propagated — the caller
    /// is on the consumer thread which has no caller to propagate to.
    ///
    /// A width below [`MIN_COLUMNS`] is taken as that many, as in
    /// `set_win_size`.
    pub fn handle_resize_event(
        &mut self,
        width_chars: usize,
        height_chars: usize,
        font_pixel_width: usize,
        font_pixel_height: usize,
    ) {
        let width_chars = width_chars.max(MIN_COLUMNS);

        // A scrolled-back view is an offset from the live bottom, which a
        // resize changes the meaning of: note the row at its top now, by
        // number, and find it again once the resize has been applied. A view
        // at the live bottom (and the alternate screen) has nothing to keep.
        let view_top = self.note_scrolled_view_top();

        // A resize can clip or re-wrap text.
        if self.internal.win_size() != (width_chars, height_chars) {
            self.internal.handler.advance_output_generation();
        }

        self.internal.set_win_size(
            width_chars,
            height_chars,
            u32::value_from(font_pixel_width).unwrap_or(0),
            u32::value_from(font_pixel_height).unwrap_or(0),
        );

        if let Some(top) = view_top {
            self.requested_scroll_offset = self.scroll_offset_below(top);
        }

        // The PTY's TIOCGWINSZ expects the *total* window pixel dimensions
        // (ws_xpixel, ws_ypixel), not per-cell sizes.  Applications like nvim
        // compute cell size as ws_xpixel/ws_col, so passing per-cell values here
        // would give them a near-zero cell width.
        // Routed through the pending-resize slot so it stays ordered with
        // DECCOLM resizes (see `route_pty_resize`).
        if let PtyResizeSend::Message(msg) =
            self.internal
                .handler
                .route_pty_resize(FreminalTerminalSize {
                    width: width_chars,
                    height: height_chars,
                    pixel_width: font_pixel_width.saturating_mul(width_chars),
                    pixel_height: font_pixel_height.saturating_mul(height_chars),
                })
        {
            send_or_log!(self.write_tx, msg, "Failed to send resize to PTY");
        }
    }

    /// Update the requested scroll offset, a distance in rows from the
    /// current live bottom.
    ///
    /// The value is clamped to `max_scroll_offset()` during the next
    /// `build_snapshot()` call. A request that names a row (the GUI's) goes
    /// through [`Self::set_requested_scroll_target`] instead.
    ///
    /// Leaves `extra_flatten_rows` unchanged; use
    /// [`Self::set_requested_scroll_window`] to update both at once.
    pub const fn set_requested_scroll_offset(&mut self, offset: usize) {
        self.requested_scroll_offset = offset;
    }

    /// Update the GUI-requested scroll offset together with the number of
    /// extra rows to flatten above the visible window (command-block fold
    /// support).
    ///
    /// `offset` is a distance in rows from the current live bottom. Both
    /// values are clamped during the next `build_snapshot()` call (`offset` to
    /// `max_scroll_offset()`, and the effective `extra_rows` to the available
    /// scrollback above the window).
    pub const fn set_requested_scroll_window(&mut self, offset: usize, extra_rows: usize) {
        self.requested_scroll_offset = offset;
        self.extra_flatten_rows = extra_rows;
    }

    /// Apply a scroll request from the GUI, resolving the row it names against
    /// the buffer as it is now.
    ///
    /// Called by the PTY consumer thread when it receives an
    /// `InputEvent::ScrollView`. The GUI computed `target` from an older
    /// snapshot, and output, eviction or a reflow may have moved rows since;
    /// resolving the named row here (rather than trusting a distance from the
    /// bottom) lands the view on the rows the user was looking at.
    pub fn set_requested_scroll_target(&mut self, target: ScrollTarget, extra_rows: usize) {
        let offset = match target {
            ScrollTarget::LiveBottom => 0,
            ScrollTarget::TopRow {
                row,
                numbered_in,
                history,
            } => self.scroll_offset_below(ScrolledViewTop {
                row,
                numbered_in,
                history,
            }),
        };
        self.set_requested_scroll_window(offset, extra_rows);
    }

    /// Reset the scroll offset to 0 (live bottom) and clear any extra-row
    /// fold request.
    ///
    /// Called whenever the view must end at the live bottom: output after
    /// which the alternate screen is active, output that erases or replaces
    /// the history the view was showing, a view that was already at the live
    /// bottom with a fold extension to drop, and a return to the live bottom
    /// ([`Self::return_to_live_bottom`]).
    pub const fn reset_scroll_offset(&mut self) {
        self.requested_scroll_offset = 0;
        self.extra_flatten_rows = 0;
    }

    /// Return a scrolled-back view to the live bottom, reporting whether the
    /// view moved.
    ///
    /// Typing goes to the live bottom, where the cursor is, so the PTY thread
    /// calls this before it writes typed bytes to the child. At the live bottom
    /// nothing changes: a fold that extends the window there is kept, and the
    /// caller has no new snapshot to publish.
    pub const fn return_to_live_bottom(&mut self) -> ViewMove {
        if self.requested_scroll_offset == 0 {
            return ViewMove::Unchanged;
        }
        self.reset_scroll_offset();
        ViewMove::Moved
    }

    /// Write raw bytes directly to the PTY write channel.
    ///
    /// Used by the PTY consumer thread to forward input bytes that arrived via
    /// `InputEvent::Key`, `InputEvent::KeyReport` or `InputEvent::PointerInput`,
    /// already encoded by the GUI.
    ///
    /// # Errors
    /// Returns an error if the send to the PTY write channel fails.
    pub fn write_raw_bytes(&self, bytes: &[u8]) -> Result<(), InterfaceError> {
        self.write_tx
            .send(PtyWrite::Write(bytes.to_vec()))
            .map_err(|e| InterfaceError::PtySendFailed(format!("write_raw_bytes: {e}")))
    }

    /// Serialise a GUI-originated reply and write it to the PTY.
    ///
    /// The handler frames the reply in the application's current S8C1T mode.
    /// Silently dropped when the handler has no write channel.
    pub fn write_gui_reply(&mut self, reply: &GuiReply) {
        self.internal.handler.handle_gui_reply(reply);
    }

    /// Write as many chunks of the paced reply streams as the reply queue has
    /// room for.
    ///
    /// Call after every batch of input and PTY reads
    /// ([`PumpTrigger::Activity`]), and again when
    /// [`Self::time_until_paced_retry`] elapses ([`PumpTrigger::Timer`]); only
    /// the latter backs the retry delay off. Costs nothing when no stream is
    /// running.
    ///
    /// A pump can also end a file-transfer session whose client went quiet,
    /// which takes its consent prompt back. That window command is moved to
    /// `internal.window_commands` here so the consumer forwards it to the GUI
    /// with the rest, rather than leaving it until the next PTY read.
    #[inline]
    pub fn pump_paced_replies(&mut self, trigger: PumpTrigger) -> PacedProgress {
        // The idle pump runs after every event: with no stream running and no
        // window command waiting it is two length checks.
        if !self.internal.handler.has_paced_replies()
            && !self.internal.handler.has_window_commands()
            && !self.internal.has_deferred_outputs()
        {
            return PacedProgress::Idle;
        }
        self.pump_paced_replies_busy(trigger)
    }

    /// [`Self::pump_paced_replies`] once a stream is running, a window
    /// command is waiting, or output is waiting for a file-transfer packet to
    /// be applied. Out of line so the idle check stays small.
    #[inline(never)]
    fn pump_paced_replies_busy(&mut self, trigger: PumpTrigger) -> PacedProgress {
        // The pump gives a partly applied packet its next step; if that
        // finished it, the output that waited behind it is acted on now.
        let progress = self.resume_keeping_view(|internal| internal.pump_paced_replies(trigger));
        if self.internal.handler.has_window_commands() {
            self.move_handler_window_commands();
        }
        progress
    }

    /// Whether output is waiting for a file-transfer packet to be applied.
    #[must_use]
    pub const fn has_deferred_output(&self) -> bool {
        self.internal.has_deferred_outputs()
    }

    /// End file transfer and act on all the output that waited behind a
    /// partly applied packet, now.
    ///
    /// For a consumer whose program has ended: the held file fails (its
    /// staged file is deleted), every file-transfer session ends, OSC 5113 is
    /// ignored from here on, and the program's last output reaches the screen
    /// before the pane is closed or held.
    pub fn finish_deferred_output(&mut self) {
        self.resume_keeping_view(TerminalState::finish_deferred_work);
        if self.internal.handler.has_window_commands() {
            self.move_handler_window_commands();
        }
    }

    /// Time until the image request waiting for the user, if any, is refused
    /// for want of an answer, so the PTY consumer can arm its idle deadline for
    /// exactly that instant.
    ///
    /// `None` when no request waits; `Some(Duration::ZERO)` once its time is
    /// up and [`Self::expire_image_consent`] has not run yet.
    #[must_use]
    pub fn time_until_image_consent_expires(&self) -> Option<Duration> {
        self.internal
            .handler
            .time_until_image_consent_expires_at(Instant::now())
    }

    /// Refuse the waiting image request if its time is up: its prompt is taken
    /// back, the program is answered as for any refusal, and the output that
    /// waited behind it is applied. Does nothing otherwise.
    pub fn expire_image_consent(&mut self) {
        self.settle_expired_image_consent(Instant::now());
    }

    /// [`Self::expire_image_consent`] as of `now`, so a test can age a request
    /// without waiting. Compiled only for this crate's tests and the
    /// `test-utils` feature.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn expire_image_consent_at(&mut self, now: Instant) {
        self.settle_expired_image_consent(now);
    }

    fn settle_expired_image_consent(&mut self, now: Instant) {
        self.resume_keeping_view(|internal| {
            internal.handler.expire_image_consent_at(now);
            internal.resume_deferred_outputs();
        });
        if self.internal.handler.has_window_commands() {
            self.move_handler_window_commands();
        }
    }

    /// Whether output that had waited for a file-transfer packet was acted on
    /// since this was last called. The consumer publishes a new snapshot when
    /// it was: the screen changed without any input having been handed in.
    pub const fn take_resumed_output(&mut self) -> ResumedOutput {
        self.internal.take_resumed_output()
    }

    /// [`Self::pump_paced_replies`] as of `now`, so a test can age a
    /// file-transfer session without waiting. Compiled only for this crate's
    /// tests and the `test-utils` feature.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn pump_paced_replies_at(&mut self, trigger: PumpTrigger, now: Instant) -> PacedProgress {
        let progress = self.resume_keeping_view(|internal| {
            let progress = internal
                .handler
                .pump_paced_replies_with_clock(trigger, || now);
            internal.resume_deferred_outputs();
            progress
        });
        if self.internal.handler.has_window_commands() {
            self.move_handler_window_commands();
        }
        progress
    }

    /// Move the handler's queued window commands to `internal.window_commands`,
    /// where the consumer forwards them. Out of line: the pump rarely has any.
    #[inline(never)]
    fn move_handler_window_commands(&mut self) {
        self.internal
            .window_commands
            .extend(self.internal.handler.take_window_commands());
    }

    /// Time until [`Self::pump_paced_replies`] should run again without any
    /// new input, so the PTY consumer can arm its idle deadline for it.
    ///
    /// `Some(ZERO)` after a pump that yielded at its per-pump bound, so the
    /// consumer services anything else that is ready and pumps again at once;
    /// `Some(delay)` while a chunk is staged on a full reply queue; `None`
    /// otherwise: an emulator with no streams, or whose streams all wait for
    /// input, asks for no wake.
    #[must_use]
    pub fn time_until_paced_retry(&self) -> Option<Duration> {
        self.internal.handler.time_until_paced_retry()
    }

    /// Return a shared handle to the atomic flag that tracks whether the PTY
    /// slave has `ECHO` disabled (i.e. a password prompt is active).
    ///
    /// Returns a clone of the shared `Arc<AtomicBool>` — the caller reads it
    /// with a cheap `Relaxed` atomic load each frame.  The underlying flag is
    /// refreshed by the reader thread once per PTY read burst (event-driven; no
    /// standing timer) via `tcgetattr()` on a reader-side fd clone (Unix only).
    ///
    /// Returns `None` in headless / benchmark / playback mode where there is
    /// no real PTY.
    #[must_use]
    pub fn echo_off_atomic(&self) -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
        self.pty_io
            .as_ref()
            .map(|io| std::sync::Arc::clone(&io.echo_off))
    }

    /// Return the shared PTY-reader shutdown flag.
    ///
    /// The PTY consumer thread sets this to `true` immediately before it
    /// exits because the GUI dropped its input channel, so the reader thread
    /// can treat the resulting send failure as an expected teardown rather
    /// than an error.
    ///
    /// Returns `None` in headless / benchmark mode where there is no real PTY.
    #[must_use]
    pub fn reader_shutdown_atomic(&self) -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
        self.pty_io
            .as_ref()
            .map(|io| std::sync::Arc::clone(&io.reader_shutdown))
    }

    /// Return the OS process ID of the PTY child shell.
    ///
    /// Used by the GUI layer for CWD discovery (via a platform-specific path readback) when saving layouts and recording snapshots.
    /// Returns `None` on headless terminals or platforms where the PID is unavailable.
    #[must_use]
    pub fn child_pid(&self) -> Option<u32> {
        self.pty_io.as_ref().and_then(|io| io.child_pid)
    }

    /// Build a point-in-time snapshot of the terminal state.
    ///
    /// This is cheap to call: the visible content is flattened here on the
    /// PTY thread so the GUI render path never has to do it.
    ///
    /// `row_epochs` carries per-row content-change information (bumped only
    /// when a row's merged content actually differs, not merely when it was
    /// written to). Cursor-only moves do not bump any row's epoch because
    /// cursor position is carried separately in the snapshot struct.
    #[must_use]
    #[allow(clippy::too_many_lines)] // Struct literal dominates line count; logic is linear and clear
    pub fn build_snapshot(&mut self) -> TerminalSnapshot {
        // ── Cheap immutable reads (no &mut borrow of handler needed) ────────
        let (term_width, term_height) = self.internal.handler.win_size();
        let active_screen = self.internal.handler.buffer().kind();
        let is_alternate_screen = matches!(active_screen, BufferType::Alternate);

        let total_rows = self.internal.handler.buffer().rows().len();

        // On the alternate screen scrollback is meaningless — clamp to 0.
        let (scroll_offset, max_scroll_offset) = if is_alternate_screen {
            (0, 0)
        } else {
            // Clamp to the maximum scrollback offset so an out-of-range value
            // (e.g. from a previous buffer state) doesn't panic.
            let max = self.internal.handler.buffer().max_scroll_offset();
            (self.requested_scroll_offset.min(max), max)
        };

        // ── Extra rows above the visible window (command-block folds) ────────
        //
        // The GUI requests `extra_flatten_rows` extra rows flattened ABOVE the
        // normal visible window so it can fill the screen after collapsing
        // folded command blocks (keeping the live bottom pinned). The
        // effective count is clamped to the rows actually available above the
        // window (`visible_window_start`), and forced to 0 on the alternate
        // screen (no scrollback). This never moves the live bottom — only the
        // top of the flatten window — so `scroll_offset`, `show_cursor`, and
        // `scroll_changed` are all unaffected by folding.
        let extra_rows = if is_alternate_screen {
            0
        } else {
            let available_above = total_rows
                .saturating_sub(term_height)
                .saturating_sub(scroll_offset);
            self.extra_flatten_rows.min(available_above)
        };

        // ── Swap the snap cache on primary ↔ alternate screen switch ─────────
        //
        // The active `previous_visible_snap` holds the OTHER buffer's content
        // after a switch, so it must not be reused directly. But dropping it
        // outright forces the next flatten to needlessly re-run even when the
        // buffer we switched *to* was restored byte-identical to what we last
        // rendered on it (the common `switch_to_primary` case). Instead we
        // swap the active cache with the stashed cache for the buffer we are
        // switching to: `previous_visible_snap` becomes that buffer's last-seen
        // baseline (or `None` if we've never rendered it), and the buffer we
        // just left is stashed for when we return. This preserves same-buffer
        // change detection across the switch.
        let screen_switched = active_screen != self.previous_screen;
        if screen_switched {
            std::mem::swap(
                &mut self.previous_visible_snap,
                &mut self.stashed_visible_snap_other_buffer,
            );
            self.previous_screen = active_screen;
        }

        // ── Invalidate the snap cache when the window's rows change ──────────
        //
        // The visible window moved — the cached flat content is from a
        // different set of rows and must not be reused. That is either a new
        // scroll offset, or the same offset over different rows: at scrollback
        // capacity every new line evicts the oldest row, so a view pinned to
        // the oldest retained row keeps its offset while the rows under it
        // slide, and none of the rows in the window need be dirty. The number
        // of the row at the window's top says which rows it covers. A screen
        // switch compares numbers from two different namespaces, so it does
        // not count as a slide (its own cache swap and offset check above and
        // below handle it).
        let window_top = self.internal.handler.buffer().row_base().saturating_add(
            total_rows
                .saturating_sub(term_height)
                .saturating_sub(scroll_offset),
        );
        let window_slid = !screen_switched && window_top != self.previous_window_top;
        self.previous_window_top = window_top;
        let scroll_changed = scroll_offset != self.previous_effective_scroll_offset;
        if scroll_changed || window_slid {
            self.previous_visible_snap = None;
            // The stashed other-buffer cache also covers a specific viewport.
            // A primary snapshot stashed while scrolled back must not be
            // restored after a scroll change (e.g. entering the alternate
            // screen forces offset 0): its content is for a different visible
            // window. Clear it so the buffer switch re-flattens instead of
            // reusing viewport-stale rows.
            self.stashed_visible_snap_other_buffer = None;
            self.previous_effective_scroll_offset = scroll_offset;
        }

        // ── Invalidate the snap cache when the extra-row count changes ───────
        //
        // A fold/unfold changes how many rows are flattened above the window;
        // the cached flat content covers a different row span and must not be
        // reused.
        if extra_rows != self.previous_effective_extra_rows {
            self.previous_visible_snap = None;
            // Same reasoning as the scroll-change case: the stashed cache
            // covers a specific flatten window and must not be restored across
            // an extra-row change.
            self.stashed_visible_snap_other_buffer = None;
            self.previous_effective_extra_rows = extra_rows;
        }

        // ── Invalidate the snap cache when terminal dimensions change ────
        //
        // After a resize the grid has a different number of columns and/or
        // rows.  The cached snapshot was flattened for the old dimensions
        // and must not be reused — otherwise full-screen TUIs like nvim
        // that rely on absolute cursor positioning after SIGWINCH see
        // stale content (gaps, uncolored cells, mispositioned text).
        let current_size = (term_width, term_height);
        if current_size != self.previous_term_size {
            self.previous_visible_snap = None;
            // A resize applies to BOTH buffers, so the stashed other-buffer
            // cache is also the wrong dimensions and must not be restored on a
            // later buffer switch. Clear it too.
            self.stashed_visible_snap_other_buffer = None;
            self.previous_term_size = current_size;
        }

        // ── Determine whether any visible row changed since last snapshot ────
        let any_dirty = self
            .internal
            .handler
            .any_visible_dirty_extended(scroll_offset, extra_rows);

        // ── Produce (visible_chars, visible_tags, row_offsets, url_tag_indices) ──
        //
        // Only flatten the *visible* rows (plus any fold-requested extra rows
        // above them) — scrollback below the window is not part of the
        // snapshot.
        let (visible_chars, visible_tags, row_offsets, url_tag_indices, visible_widths) =
            self.flatten_visible(any_dirty, scroll_offset, extra_rows);

        // ── Remaining cheap reads ────────────────────────────────────────────
        self.apply_sync_updates_timeout();

        // Expire a stale OSC 9;4 progress report before reading it below —
        // see `TerminalHandler::expire_stale_progress`. This
        // covers every snapshot built in response to PTY or GUI activity.
        // A fully idle pane (no further PTY/GUI activity to trigger a
        // fresh `build_snapshot` call) is covered separately: the PTY
        // consumer thread's idle tick (`freminal/src/gui/pty.rs`, the
        // `idle_deadline` arm) re-arms itself for the EXACT remaining time
        // until staleness (`TerminalHandler::time_until_progress_stale`)
        // rather than polling, also calls `expire_stale_progress` when that
        // deadline fires, and republishes a snapshot only when doing so
        // actually flips progress from active to inactive.
        self.internal.handler.expire_stale_progress();

        let mode_fields = self.collect_mode_fields();

        // ── Carry the scroll change signal across frames the GUI will not render ──
        //
        // Must run after `apply_sync_updates_timeout` and `collect_mode_fields`,
        // because the timeout can flip the `?2026` suppression back off and this
        // decision depends on the *final* value the snapshot will carry, which
        // also folds in the graphics transfer hold.
        let sync_hold = if mode_fields.skip_draw {
            SyncHold::Holding
        } else {
            SyncHold::Drawing
        };
        #[cfg(any(test, feature = "test-utils"))]
        let clock = self.frame_hold_now_source();
        #[cfg(not(any(test, feature = "test-utils")))]
        let clock = Instant::now;
        let skip_draw = self.draw_hold.decide(
            clock,
            sync_hold,
            self.internal.handler.kitty_transfer_awaiting_display(),
        ) == FrameHold::Hold;
        let scroll_changed = self
            .deferred_changes
            .resolve_for_frame(skip_draw, scroll_changed);
        let cursor_pos = self.internal.cursor_pos();
        // Hide the cursor when the user is scrolled back into history —
        // the live cursor line is not visible on screen.
        let show_cursor = self.internal.show_cursor() && scroll_offset == 0;
        let cursor_visual_style = self.internal.cursor_visual_style();
        let screen_inversion = self.internal.screen_inversion();

        // ── Blink detection ──────────────────────────────────────────────────
        let has_blinking_text = visible_tags.iter().any(|tag| {
            tag.attributes.blink() != freminal_common::buffer_states::fonts::BlinkState::None
        });

        // ── URL presence detection ───────────────────────────────────────────
        // O(1) — `url_tag_indices` already enumerates exactly those tags with a
        // URL, so we skip the O(n) scan of `visible_tags`.
        let has_urls = !url_tag_indices.is_empty();

        let cwd = self
            .internal
            .handler
            .current_working_directory()
            .map(String::from);

        let shell_histfile = self
            .internal
            .handler
            .shell_histfile()
            .map(std::path::PathBuf::from);

        let ftcs_state = self.internal.handler.ftcs_state();
        let last_exit_code = self.internal.handler.last_exit_code();
        let row_base = self.internal.handler.buffer().row_base();
        let prompt_rows = Arc::<[RowNumber]>::from(self.internal.handler.buffer().prompt_rows());
        let command_blocks = self.snapshot_command_blocks();
        let program_status = self.snapshot_program_status();
        let theme = self.internal.handler.theme().clone();
        let resolved_colors = self.internal.handler.resolved_colors();
        let extra_cursors = self.snapshot_extra_cursors(scroll_offset, &resolved_colors);

        // ── Per-row line-width attributes (DECDWL / DECDHL) ──────────────────
        let visible_line_widths = Arc::new(
            self.internal
                .handler
                .buffer()
                .visible_line_widths_extended(scroll_offset, extra_rows),
        );

        // ── Per-row soft-wrap state and the wrap at the window's edges ───────
        //
        // Compared against the last snapshot's by value every time: a
        // join-only change leaves a row's epoch alone, so this cannot ride the
        // epoch-keyed reuse below.
        let row_joins = self.snapshot_row_joins(scroll_offset, extra_rows);
        let join_below_window = self
            .internal
            .handler
            .buffer()
            .join_below_window(scroll_offset, extra_rows);
        let window_rows = self.snapshot_window_rows(scroll_offset);
        let rows_of_other_widths: Arc<[usize]> = match window_rows {
            WindowRows::Whole => Arc::default(),
            WindowRows::MayBeCut { .. } => self
                .internal
                .handler
                .buffer()
                .window_rows_of_other_widths(scroll_offset, extra_rows)
                .collect(),
        };

        // ── Per-row content epochs ───────────────────────────────────────────
        //
        // Must run after `flatten_visible` above and with the same
        // `(scroll_offset, extra_rows)`. `visible_row_epochs` reads the
        // buffer's merge cache; when no cached merge covers the window it
        // conservatively re-stamps every row as changed, which is safe (an
        // over-report costs one repaint) but throws away the whole point.
        //
        // Ordering makes that fallback rare rather than normal.
        // `flatten_visible` has, just above, either merged over exactly this
        // window — leaving a matching cache — or reused the previous
        // snapshot precisely *because* nothing in this window was dirty, in
        // which case the merge cached by the earlier flatten still matches.
        // So the fallback fires only where an invalidation site cleared
        // `merge_cache` without dirtying a row.
        //
        // The non-obvious way to break this: `merge_cache` holds one window,
        // a differently-windowed call to
        // `Buffer::visible_as_tchars_and_tags_extended*` misses that
        // fingerprint, takes the full-merge fallback, and replaces the cache.
        // `TerminalHandler::search_corpus` (Ctrl-F) used to be exactly such a
        // caller: it always requested the plain `extra_rows ==
        // 0` window regardless of this snapshot path's fold state, so a single
        // search replaced `merge_cache` with the mismatched window.
        // `flatten_visible` above tolerates that —
        // it only re-invokes the incremental merge when a row is dirty, and
        // otherwise reuses its own separate `previous_visible_snap` cache
        // without consulting `merge_cache` at all — but `visible_row_epochs`
        // does not: it checks `merge_cache`'s fingerprint on every call, and
        // its mismatch fallback mints a throwaway fresh epoch stamp for
        // every row without writing anything back. So the one mismatched
        // write was enough to make every subsequent *idle* snapshot's
        // `visible_row_epochs` call keep missing and keep minting a brand
        // new, unstable set of epochs — indefinitely, with no second search
        // required — until a genuinely dirty row drove a fresh
        // `visible_as_tchars_and_tags_extended*` call for the correct window
        // and repaired `merge_cache`. `search_corpus` now reads
        // the rows directly (`Buffer::search_text_corpus`) and never reads or
        // writes `merge_cache`, so it no longer participates in this hazard
        // at all. The warning still stands for any *other* future caller: a
        // per-frame (or otherwise differently-windowed) caller of the
        // incremental `visible_as_tchars_and_tags_extended*` path would
        // silently defeat this and every downstream damage optimisation
        // with it.
        let row_epochs: Arc<[u64]> = self
            .internal
            .handler
            .buffer_mut()
            .visible_row_epochs(scroll_offset, extra_rows);

        // The block slices of the window, from the merge that just produced
        // the rows. The same `Arc` while no row of the window changed what a
        // block draws, and the shared empty list when it holds no block.
        let multicells = self.snapshot_multicells(scroll_offset, extra_rows, &row_epochs);

        // ── Inline image data ────────────────────────────────────────────────
        //
        // After the row epochs above: the image caches are keyed on them.
        let (image_placements, image_placeholder_runs) =
            self.snapshot_image_placements(scroll_offset, extra_rows, &row_epochs);
        let images = self.collect_visible_images(
            image_placements.as_deref().unwrap_or(&[]),
            image_placeholder_runs.as_deref().unwrap_or(&[]),
        );

        // An `Arc` clone of the cluster table's entries. A sweep
        // frees only entries no row holds, so a fresh view resolves every id in
        // `visible_chars`, including ids carried over unchanged from the
        // previous snapshot.
        let clusters = self.internal.handler.buffer().clusters().view();

        let word_characters = Arc::clone(self.internal.handler.buffer().word_characters());

        let (reflow_latest, reflow_log) = self.internal.handler.reflow_snapshot();

        TerminalSnapshot {
            visible_chars,
            visible_widths,
            visible_tags,
            clusters,
            word_characters,
            output_generation: self.internal.handler.output_generation(),
            scroll_offset,
            max_scroll_offset,
            window_extra_rows: extra_rows,
            height: term_height,
            cursor_pos,
            cursor_wrap: self.internal.handler.buffer().wrap_state(),
            prompt_click: self.internal.handler.prompt_click(),
            show_cursor,
            cursor_visual_style,
            active_screen,
            screen_inversion,
            term_width,
            term_height,
            total_rows,
            has_blinking_text,
            has_urls,
            row_offsets,
            row_epochs,
            url_tag_indices,
            scroll_changed,
            bracketed_paste: mode_fields.bracketed_paste,
            paste_events: mode_fields.paste_events,
            mouse_tracking: mode_fields.mouse_tracking,
            mouse_encoding: mode_fields.mouse_encoding,
            repeat_keys: mode_fields.repeat_keys,
            cursor_key_app_mode: mode_fields.cursor_key_app_mode,
            keypad_app_mode: mode_fields.keypad_app_mode,
            vt52_mode: mode_fields.vt52_mode,
            skip_draw,
            modify_other_keys: mode_fields.modify_other_keys,
            application_escape_key: mode_fields.application_escape_key,
            backarrow_sends_bs: mode_fields.backarrow_sends_bs,
            alternate_scroll: mode_fields.alternate_scroll,
            line_feed_mode: mode_fields.line_feed_mode,
            s8c1t: mode_fields.s8c1t,
            meta_sends_escape: mode_fields.meta_sends_escape,
            kitty_keyboard_flags: mode_fields.kitty_keyboard_flags,
            cwd,
            shell_histfile,
            ftcs_state,
            last_exit_code,
            row_base,
            prompt_rows,
            command_blocks,
            extra_cursors,
            theme,
            resolved_colors,
            images,
            image_placements,
            multicells,
            image_placeholder_runs,
            visible_line_widths,
            row_joins,
            join_below_window,
            window_rows,
            rows_of_other_widths,
            resolved_units: self.resolved_units,
            reflow_latest,
            reflow_log,
            history_epoch: self.internal.handler.buffer().history_epoch(),
            cursor_colors: self.internal.handler.cursor_colors(),
            visual_bell: self.internal.handler.visual_bell_color(),
            transparent_background_colors: self.internal.handler.transparent_background_colors(),
            pointer_shape: self.internal.handler.pointer_shape(),
            progress: self.internal.handler.progress(),
            program_status,
        }
    }

    /// Resolve the unit around the cell `(row, col)`, numbered as of the
    /// reflow generation `reflow`, and keep the answer for the snapshots that
    /// follow. The answer is kept in `slot`: the newest answer of each slot is
    /// kept, so a request of one slot never replaces the other slot's answer.
    ///
    /// The cell is carried through every reflow since `reflow` exactly as
    /// [`Self::extract_selection_text_since`] carries its corners. A cell whose
    /// row was evicted or dropped before a later entry, a log that no longer
    /// reaches back to `reflow`, and a row the active screen does not hold all
    /// answer [`UnitResolution::Gone`], so the requester can stop waiting.
    pub fn resolve_selection_unit(
        &mut self,
        request: UnitRequestId,
        slot: UnitRequestSlot,
        kind: SelectionUnitKind,
        row: RowNumber,
        col: usize,
        reflow: ReflowGeneration,
    ) {
        let log = self.internal.handler.reflow_log();
        let current = log.latest();
        let cell = match log.since(reflow) {
            ReflowSince::Current => Some((row, col)),
            ReflowSince::Stages(stages) => {
                stages.iter().try_fold((row, col), |(row, col), stage| {
                    match stage.follow_cell(row, col) {
                        MappedCell::At(row, col) => Some((row, col)),
                        MappedCell::Gone => None,
                    }
                })
            }
            ReflowSince::Gap => None,
        };
        let buffer = self.internal.handler.buffer();
        let extent = cell.and_then(|(row, col)| match kind {
            SelectionUnitKind::Word => buffer.resolve_word_around(row, col),
            SelectionUnitKind::Line => buffer.resolve_line_around(row),
        });
        self.resolved_units.set(ResolvedSelectionUnit {
            request,
            slot,
            kind,
            reflow: current,
            resolution: extent.map_or(UnitResolution::Gone, UnitResolution::Resolved),
        });
    }

    /// Whether the window at `scroll_offset` may cut rows.
    ///
    /// Constant work for each snapshot: the bottom row's cell count, or the
    /// one remembered for it. A block is decompressed only if that row is
    /// packed and was never seen unpacked.
    fn snapshot_window_rows(&mut self, scroll_offset: usize) -> WindowRows {
        let buffer = self.internal.handler.buffer();
        // The alternate screen has no history, only the screen.
        if buffer.is_alternate_screen() || buffer.history_width() == HistoryWidth::Current {
            // Rows can be written while nothing cuts them.
            if buffer.history_width() == HistoryWidth::Current {
                self.window_row_end = None;
            }
            return WindowRows::Whole;
        }
        let rows = buffer.rows();
        let height = buffer.terminal_height();
        let bottom = rows
            .len()
            .saturating_sub(height)
            .saturating_sub(scroll_offset)
            .saturating_add(height.saturating_sub(1));
        let number = buffer.row_number_at(bottom);
        let remembered = match (rows.get(bottom), self.window_row_end) {
            (Some(row), Some((seen, end))) if row.is_evicted() && seen == number => Some(end),
            _ => None,
        };
        let last_row_end =
            remembered.unwrap_or_else(|| buffer.stored_row_len(bottom).saturating_sub(1));
        self.window_row_end = Some((number, last_row_end));
        WindowRows::MayBeCut { last_row_end }
    }

    /// The program-status entries for a snapshot, reusing the previous slice
    /// when the record generation has not moved. See
    /// [`Self::program_status_cache`].
    fn snapshot_program_status(&mut self) -> Arc<[ProgramStatusEntry]> {
        let records = self.internal.handler.program_status();
        let generation = records.generation();
        if let Some((cached, entries)) = &self.program_status_cache
            && *cached == generation
        {
            return Arc::clone(entries);
        }
        let entries: Arc<[ProgramStatusEntry]> = records
            .iter()
            .map(|record| ProgramStatusEntry {
                id: record.id.clone(),
                state: record.state,
                app: records.effective_app(record).cloned(),
                title: record.title.clone(),
                msg: record.msg.clone(),
                updated: record.updated,
            })
            .collect::<Vec<_>>()
            .into();
        self.program_status_cache = Some((generation, Arc::clone(&entries)));
        entries
    }

    /// The window's row joins for a snapshot, reusing the previous slice when
    /// the joins have not changed. See [`Self::row_joins_cache`].
    ///
    /// Equal by value, so scrolling, a fold, a resize, a screen switch and a
    /// change of one row's join are each seen: the length or a value differs
    /// and a new slice is built, in one allocation.
    fn snapshot_row_joins(&mut self, scroll_offset: usize, extra_rows: usize) -> Arc<[RowJoin]> {
        let buffer = self.internal.handler.buffer();
        if let Some(cached) = &self.row_joins_cache
            && buffer.window_row_joins_equal(scroll_offset, extra_rows, cached)
        {
            return Arc::clone(cached);
        }
        let joins: Arc<[RowJoin]> = buffer.window_row_joins(scroll_offset, extra_rows).collect();
        self.row_joins_cache = Some(Arc::clone(&joins));
        joins
    }

    /// The command blocks for a snapshot, reusing the previous slice when the
    /// buffer's command-block generation has not moved. See
    /// [`Self::command_blocks_cache`].
    fn snapshot_command_blocks(&mut self) -> Arc<[CommandBlock]> {
        let buffer = self.internal.handler.buffer();
        let generation = buffer.command_blocks_generation();
        if let Some((cached, blocks)) = &self.command_blocks_cache
            && *cached == generation
        {
            return Arc::clone(blocks);
        }
        let blocks: Arc<[CommandBlock]> = buffer
            .command_blocks()
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .into();
        self.command_blocks_cache = Some((generation, Arc::clone(&blocks)));
        blocks
    }

    /// The extra cursors for a snapshot, reusing the previous value while the
    /// extras' generation, the resolved-colour `Arc` and the visibility are
    /// unchanged. See [`Self::extra_cursors_cache`].
    ///
    /// Gated on the scroll offset alone: DECTCEM does not hide them.
    fn snapshot_extra_cursors(
        &mut self,
        scroll_offset: usize,
        resolved_colors: &Arc<ResolvedColors>,
    ) -> Arc<ExtraCursors> {
        let generation = self.internal.handler.multi_cursor_generation();
        let visibility = if scroll_offset == 0 {
            ExtraCursorVisibility::Live
        } else {
            ExtraCursorVisibility::ScrolledBack
        };
        // The hit path runs every frame: compare in place, without building a
        // key (which would clone the colour `Arc`).
        if let Some((cached_key, extras)) = &self.extra_cursors_cache
            && cached_key.matches(generation, resolved_colors, visibility)
        {
            return Arc::clone(extras);
        }
        let key = ExtraCursorsKey {
            generation,
            colors: Arc::clone(resolved_colors),
            visibility,
        };
        let (text, cursor) = self.internal.handler.multi_cursor_colors();
        let runs = match key.visibility {
            ExtraCursorVisibility::Live => self.internal.handler.multi_cursor_runs(),
            ExtraCursorVisibility::ScrolledBack => Box::new([]),
        };
        let extras = Arc::new(ExtraCursors {
            runs,
            text: resolve_extra_cursor_color(text, resolved_colors),
            cursor: resolve_extra_cursor_color(cursor, resolved_colors),
        });
        self.extra_cursors_cache = Some((key, Arc::clone(&extras)));
        extras
    }

    /// The block slices of the snapshot window, reusing the previous list while
    /// the window's row epochs (`row_epochs`, from the merge that just produced
    /// the snapshot's rows) are the same `Arc`. See [`Self::multicells_cache`].
    fn snapshot_multicells(
        &mut self,
        scroll_offset: usize,
        extra_rows: usize,
        row_epochs: &Arc<[u64]>,
    ) -> Option<Arc<[MulticellSpan]>> {
        if let Some(cached) = &self.multicells_cache
            && Arc::ptr_eq(&cached.row_epochs, row_epochs)
        {
            return cached.list.clone();
        }
        let list = Some(
            self.internal
                .handler
                .buffer_mut()
                .visible_multicell_spans(scroll_offset, extra_rows),
        )
        .filter(|list| !list.is_empty());
        self.multicells_cache = Some(MulticellsCache {
            row_epochs: Arc::clone(row_epochs),
            list: list.clone(),
        });
        list
    }

    /// The resolved placements intersecting the snapshot window and the
    /// Unicode placeholder runs of the window, reusing the previous ones when
    /// the placement generation, the window and the window's row epochs
    /// (`row_epochs`, from the merge that just produced the snapshot's rows)
    /// are all unchanged. See [`Self::image_placements_cache`].
    fn snapshot_image_placements(
        &mut self,
        scroll_offset: usize,
        extra_rows: usize,
        row_epochs: &Arc<[u64]>,
    ) -> SnapshotPlacementLists {
        let buffer = self.internal.handler.buffer();
        let generation = buffer.placements().generation();
        let (window_start, window_rows) = buffer.placement_window(scroll_offset, extra_rows);
        if let Some(cached) = &self.image_placements_cache
            && cached.generation == generation
            && cached.window_start == window_start
            && cached.window_rows == window_rows
            && (!buffer.has_virtual_placements() || Arc::ptr_eq(&cached.row_epochs, row_epochs))
        {
            return (cached.list.clone(), cached.runs.clone());
        }
        let list = Some(buffer.placements_in_window(scroll_offset, extra_rows))
            .filter(|list| !list.is_empty());
        let runs = Some(buffer.placeholder_runs_in_window(scroll_offset, extra_rows))
            .filter(|runs| !runs.is_empty());
        self.image_placements_cache = Some(ImagePlacementsCache {
            generation,
            window_start,
            window_rows,
            row_epochs: Arc::clone(row_epochs),
            list: list.clone(),
            runs: runs.clone(),
        });
        (list, runs)
    }

    /// Flatten the visible rows into
    /// `(chars, tags, row_offsets, url_tag_indices, widths)`, using the
    /// snapshot-level cache to avoid work when no visible row is dirty.
    ///
    /// The `row_offsets` contains per-row flat-index offsets into the chars vec
    /// (one entry per visible row).  `url_tag_indices` contains the indices of
    /// tags in `tags` that carry a URL.
    fn flatten_visible(
        &mut self,
        any_dirty: bool,
        scroll_offset: usize,
        extra_rows: usize,
    ) -> FlattenResult {
        if any_dirty {
            // At least one visible row is dirty — re-flatten via the cache.
            let (vc, vt, vr, vu, vw) = self
                .internal
                .handler
                .buffer_mut()
                .visible_as_tchars_and_tags_extended_arc(scroll_offset, extra_rows);

            self.previous_visible_snap = Some((
                Arc::clone(&vc),
                Arc::clone(&vt),
                Arc::clone(&vr),
                Arc::clone(&vu),
                Arc::clone(&vw),
            ));
            (vc, vt, vr, vu, vw)
        } else if let Some((
            prev_chars,
            prev_tags,
            prev_row_offsets,
            prev_url_indices,
            prev_widths,
        )) = &self.previous_visible_snap
        {
            // No visible row is dirty — reuse cached Arcs (refcount bump only).
            (
                Arc::clone(prev_chars),
                Arc::clone(prev_tags),
                Arc::clone(prev_row_offsets),
                Arc::clone(prev_url_indices),
                Arc::clone(prev_widths),
            )
        } else {
            // First-ever snapshot and nothing is marked dirty yet (e.g. the
            // buffer was just created).  Flatten once to populate the cache.
            let (vc, vt, vr, vu, vw) = self
                .internal
                .handler
                .buffer_mut()
                .visible_as_tchars_and_tags_extended_arc(scroll_offset, extra_rows);
            self.previous_visible_snap = Some((
                Arc::clone(&vc),
                Arc::clone(&vt),
                Arc::clone(&vr),
                Arc::clone(&vu),
                Arc::clone(&vw),
            ));
            (vc, vt, vr, vu, vw)
        }
    }

    /// Time remaining until the `?2026` auto-resume timeout fires, so the PTY
    /// consumer thread can arm its idle deadline for exactly that instant.
    ///
    /// The timeout itself is applied only inside [`Self::build_snapshot`]; this
    /// accessor is read-only and never starts, advances or clears the clock.
    ///
    /// Returns `None` when synchronized updates are not suppressing drawing, or
    /// when the clock has not started yet (it starts in the first snapshot built
    /// while `DontDraw` is active). Returns `Some(Duration::ZERO)` once the
    /// timeout has elapsed but the snapshot that applies it has not been built.
    #[must_use]
    pub fn time_until_sync_updates_timeout(&self) -> Option<Duration> {
        if !self.internal.skip_draw_always() {
            return None;
        }
        let entered_at = self.dont_draw_entered_at?;
        Some(Duration::from_millis(SYNC_UPDATES_TIMEOUT_MS).saturating_sub(entered_at.elapsed()))
    }

    /// Time remaining until the graphics transfer hold's limit releases the
    /// transfer being held, so the PTY consumer thread can arm its idle
    /// deadline for exactly that instant.
    ///
    /// The limit is applied only inside [`Self::build_snapshot`]; this accessor
    /// is read-only and never starts, advances or clears the clock.
    ///
    /// Returns `None` when no chunked graphics transfer is being held back.
    /// Returns `Some(Duration::ZERO)` once the limit has elapsed but the
    /// snapshot that applies it has not been built.
    #[must_use]
    pub fn time_until_graphics_hold_expires(&self) -> Option<Duration> {
        #[cfg(any(test, feature = "test-utils"))]
        let now = self.frame_hold_now_source()();
        #[cfg(not(any(test, feature = "test-utils")))]
        let now = Instant::now();
        self.draw_hold.time_until_graphics_limit(now)
    }

    /// How many graphics transfer holds the limit has released so far.
    ///
    /// Monotonic. A caller compares it before and after a
    /// [`Self::build_snapshot`] to learn that the build released a hold on its
    /// limit, as opposed to the transfer completing normally.
    #[must_use]
    pub const fn graphics_hold_expiries(&self) -> u64 {
        self.draw_hold.expiries()
    }

    /// Test support: age the time-driven clocks by `by`, so the `?2026`
    /// auto-resume, OSC 9;4 progress-staleness and graphics transfer hold paths
    /// can be driven without sleeping.
    ///
    /// Each clock moves only if it has started: the sync-update clock starts in
    /// the first snapshot built while `DontDraw` is active, the progress
    /// clock when an OSC 9;4 report is received, and the graphics hold's run
    /// clock in the first snapshot held back. A clock that has not started,
    /// or that the platform cannot represent `by` earlier, is left untouched.
    /// Compiled only for this crate's tests and the `test-utils` feature, which
    /// production builds never enable.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn backdate_time_driven_clocks(&mut self, by: Duration) {
        self.dont_draw_entered_at = self
            .dont_draw_entered_at
            .and_then(|entered_at| entered_at.checked_sub(by));
        self.internal.handler.backdate_progress_clock(by);
        self.draw_hold.backdate(by);
    }

    /// Test support: switch the frame hold to manual time, starting at `at`.
    ///
    /// From now on the graphics transfer hold (its run, its limit and its
    /// cooldown) reads this time instead of the system clock, until
    /// [`Self::advance_frame_hold_clock`] moves it. The `?2026` timeout and the
    /// progress clock are unaffected. Compiled only for this crate's tests and
    /// the `test-utils` feature.
    #[cfg(any(test, feature = "test-utils"))]
    pub const fn set_frame_hold_clock(&mut self, at: Instant) {
        self.frame_hold_clock = FrameHoldClock::Manual(at);
    }

    /// Test support: move the frame hold's manual time forward by `by`.
    ///
    /// If the frame hold is still on the system clock, it switches to manual
    /// time at the current instant plus `by`. A time the platform cannot
    /// represent leaves the clock unchanged. Compiled only for this crate's
    /// tests and the `test-utils` feature.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn advance_frame_hold_clock(&mut self, by: Duration) {
        let from = match self.frame_hold_clock {
            FrameHoldClock::System => Instant::now(),
            FrameHoldClock::Manual(at) => at,
        };
        if let Some(to) = from.checked_add(by) {
            self.frame_hold_clock = FrameHoldClock::Manual(to);
        }
    }

    /// The frame hold's time source as it is right now: a closure that reads
    /// the system clock, or returns the manual time.
    #[cfg(any(test, feature = "test-utils"))]
    fn frame_hold_now_source(&self) -> impl FnOnce() -> Instant + use<> {
        let clock = self.frame_hold_clock;
        move || match clock {
            FrameHoldClock::System => Instant::now(),
            FrameHoldClock::Manual(at) => at,
        }
    }

    /// Enforce the 200 ms auto-resume timeout for `SynchronizedUpdates::DontDraw`.
    ///
    /// DEC ?2026 lets programs suppress rendering while composing a frame.  A
    /// crashed program that sets `DontDraw` and never resets it would freeze the
    /// display indefinitely.  This method starts `dont_draw_entered_at` on the
    /// first snapshot where `DontDraw` is active and resets `synchronized_updates`
    /// back to `Draw` once `SYNC_UPDATES_TIMEOUT_MS` milliseconds have elapsed.
    ///
    /// When the mode is not `DontDraw` the timer is cleared so it does not carry
    /// stale state into the next `DontDraw` activation.
    fn apply_sync_updates_timeout(&mut self) {
        use freminal_common::buffer_states::modes::sync_updates::SynchronizedUpdates;

        if self.internal.skip_draw_always() {
            match self.dont_draw_entered_at {
                None => {
                    // First snapshot with DontDraw active — start the clock.
                    self.dont_draw_entered_at = Some(Instant::now());
                }
                Some(entered_at)
                    if entered_at.elapsed() >= Duration::from_millis(SYNC_UPDATES_TIMEOUT_MS) =>
                {
                    // Timeout expired — reset to Draw so the next snapshot
                    // carries skip_draw = false, and clear the timer.
                    self.internal.modes.synchronized_updates = SynchronizedUpdates::Draw;
                    self.dont_draw_entered_at = None;
                }
                Some(_) => {}
            }
        } else {
            // Mode is Draw (or Query) — clear stale timer state.
            self.dont_draw_entered_at = None;
        }
    }

    /// Collect all mode flags needed by the snapshot in a single pass.
    fn collect_mode_fields(&self) -> SnapshotModeFields {
        SnapshotModeFields {
            bracketed_paste: self.internal.modes.bracketed_paste.clone(),
            paste_events: self.internal.handler.paste_events(),
            mouse_tracking: self.internal.modes.mouse_tracking.clone(),
            mouse_encoding: self.internal.modes.mouse_encoding.clone(),
            repeat_keys: self.internal.modes.repeat_keys,
            cursor_key_app_mode: self.internal.cursor_key_mode(),
            keypad_app_mode: self.internal.modes.keypad_mode,
            vt52_mode: self.internal.handler.vt52_mode(),
            skip_draw: self.internal.skip_draw_always(),
            modify_other_keys: self.internal.handler.modify_other_keys_level(),
            application_escape_key: self.internal.handler.application_escape_key(),
            backarrow_sends_bs: self.internal.modes.backarrow_key_mode,
            alternate_scroll: self.internal.modes.alternate_scroll,
            line_feed_mode: self.internal.modes.line_feed_mode,
            s8c1t: *self.internal.handler.s8c1t_mode(),
            meta_sends_escape: self.internal.modes.meta_sends_escape,
            kitty_keyboard_flags: self.internal.handler.kitty_keyboard_flags(),
        }
    }

    /// Build the image map for the visible window.
    ///
    /// The map holds every image an entry of `image_placements` or a run of
    /// `placeholder_runs` names, as the store's own shared handle: an image is
    /// never copied, so its frames are shared with the store, and the store
    /// replaces an edited image rather than changing it, so the snapshot keeps
    /// the data it was built from.
    /// `None` when nothing is listed (the common case) or none of the listed
    /// images is in the store, with zero allocation; the snapshot field is
    /// `None` exactly when its map is empty.
    fn collect_visible_images(
        &self,
        image_placements: &[ResolvedPlacement],
        placeholder_runs: &[PlaceholderRun],
    ) -> Option<Arc<HashMap<u64, Arc<InlineImage>>>> {
        if placeholder_runs.is_empty() && image_placements.is_empty() {
            return None;
        }

        // Collect only the images a listed placement or a run names so the
        // snapshot doesn't grow without bound.
        let image_store = self.internal.handler.buffer().image_store();
        let mut img_map: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        let listed_ids = image_placements.iter().map(|p| p.image_id);
        let run_ids = placeholder_runs.iter().map(|run| run.image_id);
        for id in listed_ids.chain(run_ids) {
            if let std::collections::hash_map::Entry::Vacant(entry) = img_map.entry(id)
                && let Some(img) = image_store.get_shared(id)
            {
                entry.insert(Arc::clone(img));
            }
        }

        (!img_map.is_empty()).then(|| Arc::new(img_map))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_remembered_row_end_is_dropped_once_no_row_can_be_cut() {
        let (mut emulator, _replies) = TerminalEmulator::new_headless(None);
        emulator.handle_resize_event(20, 6, 8, 16);
        emulator.handle_incoming_data("line\r\n".repeat(20).as_bytes());
        emulator.handle_incoming_data(b"\x1b[?40h\x1b[?3h");
        let _ = emulator.build_snapshot();
        assert!(emulator.window_row_end.is_some(), "setup");

        emulator.handle_resize_event(40, 6, 8, 16);
        let _ = emulator.build_snapshot();

        assert_eq!(emulator.window_row_end, None);
    }
    use freminal_common::buffer_states::program_status::{ProgramStatusApp, ReportedState};

    // ── Helpers ────────────────────────────────────────────────────────────────

    /// Create a headless emulator; drop the write receiver (we don't need it).
    fn make_headless() -> TerminalEmulator {
        let (emu, _rx) = TerminalEmulator::new_headless(None);
        emu
    }

    /// Return the first visible row's chars (up to the first `NewLine`).
    /// Used to compare which window of content a snapshot flattened.
    fn first_visible_row(
        chars: &[freminal_common::buffer_states::tchar::TChar],
    ) -> Vec<freminal_common::buffer_states::tchar::TChar> {
        chars
            .iter()
            .take_while(|c| !matches!(c, freminal_common::buffer_states::tchar::TChar::NewLine))
            .copied()
            .collect()
    }

    // ── paced pump ─────────────────────────────────────────────────────────────

    #[test]
    fn a_pump_that_expires_a_session_awaiting_consent_leaves_the_withdrawal_for_the_gui() {
        use freminal_common::buffer_states::window_manipulation::WindowManipulation;
        use freminal_common::host_capabilities::{FileTransferPolicy, HostCapabilities};

        let mut emu = make_headless();
        emu.internal
            .handler
            .set_host_capabilities(HostCapabilities {
                file_transfer: FileTransferPolicy::Ask,
                ..HostCapabilities::default()
            });
        emu.handle_incoming_data(b"\x1b]5113;ac=send;id=s1\x1b\\");
        let requested = std::mem::take(&mut emu.internal.window_commands);
        assert!(
            matches!(
                requested.as_slice(),
                [WindowManipulation::RequestConsent { .. }]
            ),
            "the session asked the user: {requested:?}"
        );

        let idle = Instant::now() + Duration::from_secs(601);
        let _ = emu.pump_paced_replies_at(PumpTrigger::Timer, idle);

        assert!(
            matches!(
                emu.internal.window_commands.as_slice(),
                [WindowManipulation::WithdrawConsent(_)]
            ),
            "the withdrawal is queued for the consumer, not stranded on the handler: {:?}",
            emu.internal.window_commands
        );
        assert_eq!(emu.internal.handler.take_window_commands(), vec![]);
    }

    // ── word characters ────────────────────────────────────────────────────────

    #[test]
    fn a_snapshot_carries_the_buffers_word_character_rule() {
        use freminal_common::buffer_states::word_characters::{WordCharacterSet, WordCharacters};

        let mut emu = make_headless();
        let first = emu.build_snapshot();
        assert_eq!(*first.word_characters, WordCharacters::default());

        let rule = Arc::new(WordCharacters::new(
            WordCharacterSet::new(":,"),
            WordCharacterSet::empty(),
        ));
        emu.internal
            .handler
            .buffer_mut()
            .set_word_characters(Arc::clone(&rule));
        let next = emu.build_snapshot();
        assert!(Arc::ptr_eq(&next.word_characters, &rule));
        let again = emu.build_snapshot();
        assert!(
            Arc::ptr_eq(&again.word_characters, &rule),
            "an unchanged rule is published again, not rebuilt"
        );
    }

    // ── extract_selection_text ─────────────────────────────────────────────────

    #[test]
    fn extract_selection_text_empty_buffer() {
        let emu = make_headless();
        // An all-zero range on an empty buffer should return empty or whitespace.
        let text = emu.extract_selection_text(
            RowNumber::ZERO,
            0,
            RowNumber::ZERO,
            0,
            SelectionShape::Linear,
        );
        // We just care that it doesn't panic; the exact content depends on buffer state.
        let _ = text;
    }

    #[test]
    fn extract_selection_text_after_write() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        // Write "Hello" into the buffer.
        emu.handle_incoming_data(b"Hello");
        // Extract across row 0 columns 0-4.
        let text = emu.extract_selection_text(
            RowNumber::ZERO,
            0,
            RowNumber::ZERO,
            4,
            SelectionShape::Linear,
        );
        assert!(
            text.contains("Hello"),
            "expected 'Hello' in selection, got: {text:?}"
        );
    }

    /// A selection named by logical row numbers keeps copying the
    /// same text after rows have been evicted from the front, and a start row
    /// that has itself been evicted clamps to the oldest retained row.
    #[test]
    fn extract_selection_text_follows_rows_across_capacity_eviction() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(Some(10));
        let _ = emu.set_win_size(20, 5, 8, 16);
        for i in 0..8 {
            emu.handle_incoming_data(format!("old {i}\r\n").as_bytes());
        }
        // Nothing is evicted yet; name the rows holding "old 6" and "old 7".
        let find = |emu: &TerminalEmulator, text: &str| -> RowNumber {
            let buf = emu.internal.handler.buffer();
            (0..buf.rows().len())
                .map(|i| buf.row_number_at(i))
                .find(|&n| buf.extract_text(n, 0, n, 19) == text)
                .unwrap_or_else(|| panic!("{text:?} is not in the buffer"))
        };
        let (first, last) = (find(&emu, "old 6"), find(&emu, "old 7"));
        let before = emu.extract_selection_text(first, 0, last, 19, SelectionShape::Linear);
        assert_eq!(before, "old 6\nold 7");

        // Push at capacity until the base has advanced, with the rows retained.
        let mut evicted_base = None;
        for i in 0..4 {
            emu.handle_incoming_data(format!("new {i}\r\n").as_bytes());
            let base = emu.build_snapshot().row_base;
            if base > RowNumber::ZERO {
                evicted_base = Some(base);
                break;
            }
        }
        let base = evicted_base.unwrap_or_else(|| {
            for i in 4..8 {
                emu.handle_incoming_data(format!("new {i}\r\n").as_bytes());
            }
            emu.build_snapshot().row_base
        });
        assert!(base > RowNumber::ZERO, "setup: rows must have been evicted");
        assert!(
            base <= first,
            "setup: the selected rows must still be retained"
        );

        let after = emu.extract_selection_text(first, 0, last, 19, SelectionShape::Linear);
        assert_eq!(after, before, "same logical rows, same copied text");

        // A start row that was evicted clamps to the oldest retained row.
        let clamped =
            emu.extract_selection_text(RowNumber::ZERO, 4, last, 19, SelectionShape::Linear);
        assert!(
            !clamped.is_empty() && clamped.ends_with("old 7"),
            "evicted start must clamp, not drop the copy: {clamped:?}"
        );
    }

    #[test]
    fn extract_selection_text_block_mode() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        // Write two lines.
        emu.handle_incoming_data(b"AB\r\nCD");
        // Block selection on column 0 only, rows 0-1.
        let text = emu.extract_selection_text(
            RowNumber::ZERO,
            0,
            RowNumber::new(1),
            0,
            SelectionShape::Block,
        );
        // Block should give us column 0 from each row.
        let _ = text; // Content may vary; just verify no panic.
    }

    // ── handle_incoming_data ───────────────────────────────────────────────────

    /// The text of the row at the top of the view `emu`'s next snapshot shows,
    /// with trailing blanks trimmed.
    fn top_of_view(emu: &mut TerminalEmulator) -> String {
        let snap = emu.build_snapshot();
        first_visible_row(&snap.visible_chars)
            .iter()
            .map(|c| match c {
                TChar::Ascii(b) => char::from(*b),
                TChar::Space => ' ',
                _ => '?',
            })
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    /// A 20x5 emulator with `lines` numbered lines ("row0", "row1", ...)
    /// written, so there is scrollback to scroll into.
    fn scrollable_emulator(scrollback_limit: Option<usize>, lines: usize) -> TerminalEmulator {
        let (mut emu, _rx) = TerminalEmulator::new_headless(scrollback_limit);
        let _ = emu.set_win_size(20, 5, 8, 16);
        for i in 0..lines {
            emu.handle_incoming_data(format!("row{i}\r\n").as_bytes());
        }
        emu
    }

    #[test]
    fn handle_incoming_data_keeps_a_scrolled_back_view_on_the_same_row() {
        let mut emu = scrollable_emulator(None, 40);
        emu.set_requested_scroll_offset(10);
        let before = top_of_view(&mut emu);
        let max_before = emu.build_snapshot().max_scroll_offset;

        emu.handle_incoming_data(b"a\r\nb\r\nc\r\n");

        let snap = emu.build_snapshot();
        assert_eq!(top_of_view(&mut emu), before, "same text at the top");
        assert_eq!(snap.scroll_offset, 13, "offset grew by the rows added");
        assert_eq!(snap.max_scroll_offset, max_before + 3);
    }

    #[test]
    fn handle_incoming_data_near_the_bottom_view_keeps_its_row() {
        let mut emu = scrollable_emulator(None, 40);
        emu.set_requested_scroll_offset(1);
        let before = top_of_view(&mut emu);

        emu.handle_incoming_data(b"more\r\n");

        assert_eq!(emu.requested_scroll_offset, 2);
        assert_eq!(top_of_view(&mut emu), before);
    }

    #[test]
    fn handle_incoming_data_pins_the_view_to_the_oldest_row_once_its_row_is_evicted() {
        let mut emu = scrollable_emulator(Some(10), 6);
        let middle = emu.build_snapshot().max_scroll_offset / 2;
        assert!(middle > 0, "setup: there is scrollback to scroll into");
        emu.set_requested_scroll_offset(middle);
        let before = top_of_view(&mut emu);
        let top_row = emu
            .internal
            .handler
            .scrolled_view_top_row(emu.requested_scroll_offset)
            .expect("primary screen");

        let mut kept_while_evicting = false;
        let mut pinned = false;
        for i in 0..40 {
            emu.handle_incoming_data(format!("new{i}\r\n").as_bytes());
            let snap = emu.build_snapshot();
            if snap.row_base <= top_row {
                assert_eq!(top_of_view(&mut emu), before, "retained row stays on top");
                kept_while_evicting |= snap.row_base > RowNumber::ZERO;
            } else {
                assert_eq!(
                    snap.scroll_offset, snap.max_scroll_offset,
                    "an evicted top row pins the view to the oldest retained row"
                );
                pinned = true;
            }
        }
        assert!(
            kept_while_evicting,
            "setup: the row must stay through some eviction"
        );
        assert!(pinned, "setup: the row must eventually be evicted");
    }

    #[test]
    fn handle_incoming_data_keeps_the_view_through_a_resize_and_the_redraw_after_it() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(20, 5, 8, 16);
        for i in 0..30 {
            emu.handle_incoming_data(format!("L{i:02}-xxxxxxxxxxxx\r\n").as_bytes());
        }
        emu.set_requested_scroll_offset(12);
        let before = top_of_view(&mut emu);

        emu.handle_resize_event(10, 5, 8, 16);
        let resized = top_of_view(&mut emu);
        assert!(
            before.starts_with(&resized),
            "the resize keeps the text: {before:?} vs {resized:?}"
        );

        // The shell's redraw after SIGWINCH.
        emu.handle_incoming_data(b"\r\x1b[K$ ");
        assert!(emu.requested_scroll_offset > 0);
        assert_eq!(top_of_view(&mut emu), resized);
    }

    #[test]
    fn handle_incoming_data_follows_the_top_row_through_a_deccolm_reflow() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(20, 5, 8, 16);
        // Each line wraps onto a second row at 20 columns.
        for i in 0..30 {
            emu.handle_incoming_data(format!("L{i:02}-aaaaaaaaaaaaaaaaaaaaaaaa\r\n").as_bytes());
        }
        // Put a line's first row at the top of the view.
        let offset = (6..20)
            .find(|&o| {
                emu.set_requested_scroll_offset(o);
                top_of_view(&mut emu).starts_with('L')
            })
            .expect("a line start within reach");
        emu.set_requested_scroll_offset(offset);
        let label: String = top_of_view(&mut emu).chars().take(4).collect();

        // Allow DECCOLM, then switch to 132 columns: the history keeps its
        // width until it is wrapped.
        emu.handle_incoming_data(b"\x1b[?40h\x1b[?3h");
        assert!(emu.requested_scroll_offset > 0, "view stays scrolled back");
        let switched = top_of_view(&mut emu);
        assert!(switched.starts_with(&label), "got {switched:?}");
        assert_eq!(switched.len(), 20, "the line is still split");

        // The wrap rejoins the lines and the view follows the text.
        assert_eq!(emu.wrap_pending_history(), HistoryWrap::Wrapped);

        assert!(emu.requested_scroll_offset > 0, "view stays scrolled back");
        let after = top_of_view(&mut emu);
        assert!(
            after.starts_with(&label),
            "view follows the text: wanted {label:?}, got {after:?}"
        );
        assert!(after.len() > 20, "the line has rejoined: {after:?}");
    }

    /// Every row of the view `emu`'s next snapshot shows, trailing blanks
    /// trimmed, joined with newlines.
    fn view_text(emu: &mut TerminalEmulator) -> String {
        use freminal_common::buffer_states::tchar::TChar;
        let snap = emu.build_snapshot();
        let mut text = String::new();
        for c in snap.visible_chars.iter() {
            match c {
                TChar::Ascii(b) => text.push(char::from(*b)),
                TChar::NewLine => text.push('\n'),
                TChar::Space => text.push(' '),
                _ => text.push('?'),
            }
        }
        text.lines()
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_view_held_at_the_oldest_row_shows_the_new_oldest_rows_as_output_evicts() {
        // At capacity every new line evicts the oldest row, so a view pinned
        // to the oldest retained row has different text under it each time
        // even though its offset does not change.
        // Each line is rendered at the live bottom as it arrives, as a window
        // on screen does, so every row that has since scrolled up is clean.
        let (mut emu, _rx) = TerminalEmulator::new_headless(Some(10));
        let _ = emu.set_win_size(20, 5, 8, 16);
        for i in 0..30 {
            emu.handle_incoming_data(format!("row{i}\r\n").as_bytes());
            let _ = emu.build_snapshot();
        }
        emu.set_requested_scroll_offset(usize::MAX);
        let _ = emu.build_snapshot();
        let at_max = emu.build_snapshot();
        assert_eq!(at_max.scroll_offset, at_max.max_scroll_offset);
        let base_before = at_max.row_base;

        for i in 0..12 {
            let line = format!("extra{i}\r\n");
            emu.handle_incoming_data(line.as_bytes());
            let after = emu.build_snapshot();
            assert!(after.row_base > base_before, "setup: a row was evicted");
            assert_eq!(after.scroll_offset, after.max_scroll_offset, "still pinned");
            let shown = view_text(&mut emu);

            // The same bytes on an emulator that never cached the old window.
            let mut fresh = scrollable_emulator(Some(10), 30);
            for j in 0..=i {
                fresh.handle_incoming_data(format!("extra{j}\r\n").as_bytes());
            }
            fresh.set_requested_scroll_offset(usize::MAX);
            assert_eq!(shown, view_text(&mut fresh), "after line {i}");
        }
    }

    #[test]
    fn a_view_held_mid_history_at_capacity_shows_the_same_rows_as_output_evicts() {
        let mut emu = scrollable_emulator(Some(10), 30);
        emu.set_requested_scroll_offset(4);
        let before = view_text(&mut emu);

        emu.handle_incoming_data(b"extra\r\n");

        assert_eq!(view_text(&mut emu), before);
        assert_eq!(emu.build_snapshot().scroll_offset, 5);
    }

    /// The ways output held behind a pending image-file consent can be acted
    /// on.
    #[derive(Clone, Copy, Debug)]
    enum Resume {
        AnswerThenPump,
        AnswerThenPumpAt,
        ConsentExpires,
        ProgramEnds,
    }

    const ALL_RESUMES: [Resume; 4] = [
        Resume::AnswerThenPump,
        Resume::AnswerThenPumpAt,
        Resume::ConsentExpires,
        Resume::ProgramEnds,
    ];

    /// A scrolled-back emulator holding `tail` behind an image-file request
    /// that waits for the user, with the request's id.
    fn emulator_holding_output_behind_a_consent(
        tail: &[u8],
    ) -> (
        TerminalEmulator,
        freminal_common::buffer_states::consent::ConsentId,
    ) {
        use freminal_common::buffer_states::window_manipulation::WindowManipulation;
        use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};

        let mut emu = scrollable_emulator(None, 40);
        emu.internal
            .handler
            .set_host_capabilities(HostCapabilities {
                kitty_file_transmission: KittyFileTransmission::Ask,
                ..HostCapabilities::default()
            });
        emu.set_requested_scroll_offset(10);
        let mut bytes = format!(
            "\x1b_Ga=T,t=f,f=100,i=7;{}\x1b\\",
            freminal_common::base64::encode(b"/nonexistent/scrolled-view.png")
        )
        .into_bytes();
        bytes.extend_from_slice(tail);
        emu.handle_incoming_data(&bytes);
        assert!(emu.has_deferred_output(), "setup: output is held");
        let id = std::mem::take(&mut emu.internal.window_commands)
            .into_iter()
            .find_map(|command| match command {
                WindowManipulation::RequestConsent { id, .. } => Some(id),
                _ => None,
            })
            .expect("setup: the request is waiting for the user");
        (emu, id)
    }

    /// Act on the held output the way `how` does.
    fn resume(
        emu: &mut TerminalEmulator,
        id: freminal_common::buffer_states::consent::ConsentId,
        how: Resume,
    ) {
        use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentDecision};

        let denied = ConsentAnswer::Decided(ConsentDecision::Denied);
        match how {
            Resume::AnswerThenPump => {
                let _ = emu.receive_consent_answer(id, denied);
                let _ = emu.pump_paced_replies(PumpTrigger::Activity);
            }
            Resume::AnswerThenPumpAt => {
                let _ = emu.receive_consent_answer(id, denied);
                let _ = emu.pump_paced_replies_at(PumpTrigger::Activity, Instant::now());
            }
            Resume::ConsentExpires => {
                emu.expire_image_consent_at(Instant::now() + Duration::from_secs(3600));
            }
            Resume::ProgramEnds => emu.finish_deferred_output(),
        }
        assert!(
            !emu.has_deferred_output(),
            "{how:?}: the held output was acted on"
        );
    }

    /// Output waiting behind a consent is a batch when it is resumed, with no
    /// answer to advance the generation for it.
    #[test]
    fn a_batch_resumed_after_a_hold_advances_the_output_generation() {
        let (mut emu, _id) = emulator_holding_output_behind_a_consent(b"tail");
        let before = emu.internal.handler.output_generation();
        emu.finish_deferred_output();
        assert!(emu.internal.handler.output_generation() > before);
    }

    /// A refusal writes no text of its own: what makes a corpus stale is the
    /// output it releases.
    #[test]
    fn output_released_by_an_expired_consent_makes_a_corpus_stale() {
        let (mut emu, _id) = emulator_holding_output_behind_a_consent(b"tail");
        let corpus = emu.internal.handler.search_corpus(0);

        emu.expire_image_consent_at(Instant::now() + Duration::from_secs(3600));

        assert!(!emu.has_deferred_output(), "fixture: the output is applied");
        assert!(emu.build_snapshot().output_generation > corpus.output_generation);
    }

    /// A 20x5 terminal with an image request waiting for the user, asked for
    /// from the bottom row of a region that starts at the top, over a pinned
    /// line, with nothing held behind it. Running it scrolls the region.
    fn emulator_waiting_on_an_image_over_a_pinned_line() -> (
        TerminalEmulator,
        freminal_common::buffer_states::consent::ConsentId,
        tempfile::TempDir,
    ) {
        use freminal_common::buffer_states::window_manipulation::WindowManipulation;
        use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};

        let dir = tempfile::tempdir().expect("create a temp dir");
        let image = dir.path().join("pixel.rgba");
        std::fs::write(&image, [255, 0, 0, 255]).expect("write the pixel file");

        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(20, 5, 8, 16);
        emu.internal
            .handler
            .set_host_capabilities(HostCapabilities {
                kitty_file_transmission: KittyFileTransmission::Ask,
                ..HostCapabilities::default()
            });
        emu.handle_incoming_data(
            format!(
                "\x1b[5;1Hpinned\x1b[1;4r\x1b[4;1H\x1b_Ga=T,t=f,f=32,s=1,v=1,c=1,r=3,i=7;{}\x1b\\",
                freminal_common::base64::encode(image.to_string_lossy().as_bytes())
            )
            .as_bytes(),
        );
        assert!(!emu.has_deferred_output(), "setup: nothing waits behind");
        let id = std::mem::take(&mut emu.internal.window_commands)
            .into_iter()
            .find_map(|command| match command {
                WindowManipulation::RequestConsent { id, .. } => Some(id),
                _ => None,
            })
            .expect("setup: the request is waiting for the user");
        (emu, id, dir)
    }

    /// How the waiting image command comes to be run.
    #[derive(Debug, Clone, Copy)]
    enum Allow {
        Answer,
        PolicyChange,
    }

    /// An image request held on the bottom row of a region that starts at the
    /// top, over a pinned line, with nothing held behind it. Running it
    /// scrolls the region, which inserts rows above the pinned line and so
    /// renumbers it, with no batch of output to end.
    fn an_allowed_image_records_the_rows_it_renumbers(how: Allow) {
        use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentDecision};
        use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};

        let (mut emu, id, _dir) = emulator_waiting_on_an_image_over_a_pinned_line();
        let policy = |kitty_file_transmission| HostCapabilities {
            kitty_file_transmission,
            ..HostCapabilities::default()
        };

        let pinned_row = |emu: &mut TerminalEmulator| {
            let corpus = emu.internal.handler.search_corpus(0);
            let index = corpus
                .chars
                .split(|c| matches!(c, TChar::NewLine))
                .position(|row| row.starts_with(&[TChar::from('p'), TChar::from('i')]))
                .expect("the pinned line");
            (corpus.extent.row_base.saturating_add(index), corpus)
        };
        let (row_before, before) = pinned_row(&mut emu);

        match how {
            Allow::Answer => {
                let _ = emu
                    .receive_consent_answer(id, ConsentAnswer::Decided(ConsentDecision::Allowed));
            }
            Allow::PolicyChange => emu
                .internal
                .handler
                .set_host_capabilities(policy(KittyFileTransmission::Allowed)),
        }

        // Cut before any snapshot, as a request handled straight after the
        // answer is.
        let (row, corpus) = pinned_row(&mut emu);
        let snap = emu.build_snapshot();
        assert!(
            row > row_before,
            "{how:?}: fixture: the line was renumbered"
        );
        assert!(snap.reflow_latest > before.reflow, "{how:?}");
        assert_eq!(corpus.reflow, snap.reflow_latest, "{how:?}");
        assert!(
            corpus.output_generation > before.output_generation,
            "{how:?}"
        );

        // Nothing is left to be recorded by the next batch, which would carry
        // the corpus's rows a second time.
        emu.handle_incoming_data(b"x");
        let after = emu.build_snapshot();
        assert_eq!(after.reflow_latest, corpus.reflow, "{how:?}");
        assert_eq!(pinned_row(&mut emu).0, row, "{how:?}");
    }

    #[test]
    fn an_allowed_consent_records_the_rows_its_image_renumbers() {
        an_allowed_image_records_the_rows_it_renumbers(Allow::Answer);
    }

    #[test]
    fn an_allowing_policy_records_the_rows_its_image_renumbers() {
        an_allowed_image_records_the_rows_it_renumbers(Allow::PolicyChange);
    }

    #[test]
    fn output_held_behind_a_consent_keeps_a_scrolled_back_view_on_its_row_when_resumed() {
        for how in ALL_RESUMES {
            let (mut emu, id) = emulator_holding_output_behind_a_consent(b"a\r\nb\r\nc\r\n");
            let before = top_of_view(&mut emu);

            resume(&mut emu, id, how);

            assert_eq!(top_of_view(&mut emu), before, "{how:?}: same row on top");
            assert_eq!(emu.requested_scroll_offset, 13, "{how:?}: offset followed");
        }
    }

    #[test]
    fn held_ed3_returns_a_scrolled_back_view_to_the_bottom_when_resumed() {
        for how in ALL_RESUMES {
            let (mut emu, id) =
                emulator_holding_output_behind_a_consent(b"\x1b[H\x1b[2J\x1b[3Jnew\r\nmore\r\n");

            resume(&mut emu, id, how);

            assert_eq!(emu.requested_scroll_offset, 0, "{how:?}");
            assert_eq!(emu.build_snapshot().scroll_offset, 0, "{how:?}");
        }
    }

    #[test]
    fn held_alternate_screen_switch_returns_a_scrolled_back_view_to_the_bottom_when_resumed() {
        for how in ALL_RESUMES {
            let (mut emu, id) = emulator_holding_output_behind_a_consent(b"\x1b[?1049h");

            resume(&mut emu, id, how);

            assert_eq!(emu.requested_scroll_offset, 0, "{how:?}");
        }
    }

    #[test]
    fn handle_incoming_data_entering_the_alternate_screen_returns_to_the_bottom() {
        let mut emu = scrollable_emulator(None, 40);
        emu.set_requested_scroll_window(10, 3);

        emu.handle_incoming_data(b"\x1b[?1049h");
        assert_eq!(emu.requested_scroll_offset, 0);
        assert_eq!(emu.extra_flatten_rows, 0, "extra rows go with the offset");

        emu.handle_incoming_data(b"\x1b[?1049l");
        assert_eq!(emu.requested_scroll_offset, 0, "leaving keeps the bottom");
    }

    // ── set_requested_scroll_target ────────────────────────────────────────────

    /// The target the GUI builds for a view `offset` rows above the bottom of
    /// `snap`: the logical number of the top row and the generation it is
    /// numbered in.
    fn target_for(snap: &TerminalSnapshot, offset: usize) -> ScrollTarget {
        let offset = offset.min(snap.max_scroll_offset);
        let top_index = snap
            .total_rows
            .saturating_sub(snap.term_height)
            .saturating_sub(offset);
        ScrollTarget::TopRow {
            row: snap.row_base.saturating_add(top_index),
            numbered_in: snap.reflow_latest,
            history: snap.history_epoch,
        }
    }

    #[test]
    fn scroll_target_built_before_the_scrollback_was_erased_goes_to_the_bottom() {
        let mut emu = scrollable_emulator(None, 40);
        let target = target_for(&emu.build_snapshot(), 10);

        emu.handle_incoming_data(b"\x1b[H\x1b[2J\x1b[3J");
        for i in 0..20 {
            emu.handle_incoming_data(format!("new{i}\r\n").as_bytes());
        }
        emu.set_requested_scroll_target(target, 0);

        assert_eq!(emu.requested_scroll_offset, 0);
        assert_eq!(emu.build_snapshot().scroll_offset, 0);
    }

    #[test]
    fn scroll_target_built_before_a_reset_goes_to_the_bottom() {
        let mut emu = scrollable_emulator(None, 40);
        let target = target_for(&emu.build_snapshot(), 10);

        emu.handle_incoming_data(b"\x1bc");
        for i in 0..20 {
            emu.handle_incoming_data(format!("new{i}\r\n").as_bytes());
        }
        emu.set_requested_scroll_target(target, 0);

        assert_eq!(emu.requested_scroll_offset, 0);
    }

    #[test]
    fn scroll_target_built_before_a_visit_to_the_alternate_screen_goes_to_the_bottom() {
        let mut emu = scrollable_emulator(None, 40);
        let target = target_for(&emu.build_snapshot(), 10);

        emu.handle_incoming_data(b"\x1b[?1049hhello\x1b[?1049l");
        emu.set_requested_scroll_target(target, 0);

        assert_eq!(emu.requested_scroll_offset, 0);
    }

    #[test]
    fn scroll_target_lands_on_the_named_row_after_later_output() {
        let mut emu = scrollable_emulator(None, 40);
        let older = emu.build_snapshot();
        let target = target_for(&older, 10);
        emu.set_requested_scroll_offset(10);
        let wanted = top_of_view(&mut emu);
        emu.reset_scroll_offset();

        // Output the GUI had not seen when it computed the request.
        for i in 0..7 {
            emu.handle_incoming_data(format!("late{i}\r\n").as_bytes());
        }
        emu.set_requested_scroll_target(target, 0);

        assert_eq!(top_of_view(&mut emu), wanted, "the named row, not 10 up");
        assert_eq!(emu.build_snapshot().scroll_offset, 17);
    }

    #[test]
    fn scroll_target_lands_on_the_named_row_when_it_survives_eviction() {
        // Filled well past the scrollback limit, so every later line evicts.
        let mut emu = scrollable_emulator(Some(10), 30);
        let older = emu.build_snapshot();
        assert!(
            older.row_base > RowNumber::ZERO,
            "setup: already at capacity, evicting"
        );
        let target = target_for(&older, 4);
        let ScrollTarget::TopRow { row, .. } = target else {
            panic!("target_for names a row");
        };
        emu.set_requested_scroll_offset(4);
        let wanted = top_of_view(&mut emu);
        emu.reset_scroll_offset();

        emu.handle_incoming_data(b"late0\r\nlate1\r\n");
        let after = emu.build_snapshot();
        assert!(
            after.row_base > older.row_base,
            "setup: the new lines evicted rows"
        );
        assert!(row >= after.row_base, "setup: the target row is retained");
        emu.set_requested_scroll_target(target, 0);

        assert_eq!(top_of_view(&mut emu), wanted, "the named row is on top");
        assert_eq!(emu.requested_scroll_offset, 6, "two lines further up");
    }

    #[test]
    fn scroll_target_for_an_evicted_row_pins_to_the_oldest_retained_row() {
        let mut emu = scrollable_emulator(Some(10), 6);
        let older = emu.build_snapshot();
        let target = target_for(&older, older.max_scroll_offset / 2);

        for i in 0..40 {
            emu.handle_incoming_data(format!("late{i}\r\n").as_bytes());
        }
        emu.set_requested_scroll_target(target, 0);

        let snap = emu.build_snapshot();
        assert!(snap.max_scroll_offset > 0);
        assert_eq!(snap.scroll_offset, snap.max_scroll_offset);
    }

    #[test]
    fn scroll_target_follows_the_text_through_a_resize_after_it_was_built() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(20, 5, 8, 16);
        for i in 0..30 {
            emu.handle_incoming_data(format!("L{i:02}-xxxxxxxxxxxx\r\n").as_bytes());
        }
        let older = emu.build_snapshot();
        let target = target_for(&older, 12);
        emu.set_requested_scroll_offset(12);
        let wanted = top_of_view(&mut emu);
        emu.reset_scroll_offset();

        // Narrower: every line wraps, so a distance from the bottom is wrong.
        emu.handle_resize_event(10, 5, 8, 16);
        emu.set_requested_scroll_target(target, 0);

        let after = top_of_view(&mut emu);
        assert!(
            wanted.starts_with(&after) && after.starts_with('L'),
            "follows the text: wanted {wanted:?}, got {after:?}"
        );
    }

    #[test]
    fn scroll_target_live_bottom_requests_offset_zero_and_keeps_extra_rows() {
        let mut emu = scrollable_emulator(None, 40);
        emu.set_requested_scroll_window(10, 0);

        emu.set_requested_scroll_target(ScrollTarget::LiveBottom, 3);

        assert_eq!(emu.requested_scroll_offset, 0);
        assert_eq!(emu.extra_flatten_rows, 3);
    }

    #[test]
    fn scroll_target_top_row_on_the_alternate_screen_requests_offset_zero() {
        let mut emu = scrollable_emulator(None, 40);
        let target = target_for(&emu.build_snapshot(), 10);
        emu.handle_incoming_data(b"\x1b[?1049h");

        emu.set_requested_scroll_target(target, 0);

        assert_eq!(emu.requested_scroll_offset, 0);
    }

    #[test]
    fn handle_incoming_data_on_the_alternate_screen_resets_a_requested_offset() {
        let mut emu = scrollable_emulator(None, 40);
        emu.handle_incoming_data(b"\x1b[?1049h");
        emu.set_requested_scroll_window(5, 2);

        emu.handle_incoming_data(b"x");

        assert_eq!(emu.requested_scroll_offset, 0);
        assert_eq!(emu.extra_flatten_rows, 0);
    }

    #[test]
    fn handle_incoming_data_leaving_the_alternate_screen_in_one_chunk_returns_to_the_bottom() {
        let mut emu = scrollable_emulator(None, 40);
        emu.handle_incoming_data(b"\x1b[?1049h");
        emu.set_requested_scroll_offset(5);

        emu.handle_incoming_data(b"\x1b[?1049lx");

        assert_eq!(emu.requested_scroll_offset, 0);
    }

    #[test]
    fn handle_incoming_data_ed3_returns_to_the_bottom() {
        let mut emu = scrollable_emulator(None, 40);
        emu.set_requested_scroll_offset(10);

        emu.handle_incoming_data(b"\x1b[3J");

        assert_eq!(emu.requested_scroll_offset, 0);
        assert_eq!(emu.build_snapshot().scroll_offset, 0);
    }

    #[test]
    fn handle_incoming_data_ris_returns_to_the_bottom() {
        let mut emu = scrollable_emulator(None, 40);
        emu.set_requested_scroll_offset(10);

        emu.handle_incoming_data(b"\x1bc");

        assert_eq!(emu.requested_scroll_offset, 0);
        assert_eq!(emu.build_snapshot().scroll_offset, 0);
    }

    #[test]
    fn handle_incoming_data_ed3_then_output_in_one_chunk_returns_to_the_bottom() {
        let mut emu = scrollable_emulator(None, 40);
        emu.set_requested_scroll_offset(10);

        let mut chunk = b"\x1b[H\x1b[2J\x1b[3J".to_vec();
        for i in 0..20 {
            chunk.extend_from_slice(format!("new{i}\r\n").as_bytes());
        }
        emu.handle_incoming_data(&chunk);

        assert_eq!(emu.requested_scroll_offset, 0);
        assert_eq!(emu.build_snapshot().scroll_offset, 0);
    }

    #[test]
    fn handle_incoming_data_ris_then_output_in_one_chunk_returns_to_the_bottom() {
        let mut emu = scrollable_emulator(None, 40);
        emu.set_requested_scroll_offset(10);

        let mut chunk = b"\x1bc".to_vec();
        for i in 0..20 {
            chunk.extend_from_slice(format!("new{i}\r\n").as_bytes());
        }
        emu.handle_incoming_data(&chunk);

        assert_eq!(emu.requested_scroll_offset, 0);
        assert_eq!(emu.build_snapshot().scroll_offset, 0);
    }

    #[test]
    fn handle_incoming_data_a_visit_to_the_alternate_screen_in_one_chunk_returns_to_the_bottom() {
        for (enter, leave) in [
            (&b"\x1b[?1049h"[..], &b"\x1b[?1049l"[..]),
            (&b"\x1b[?47h"[..], &b"\x1b[?47l"[..]),
            (&b"\x1b[?1047h"[..], &b"\x1b[?1047l"[..]),
        ] {
            let mut emu = scrollable_emulator(None, 40);
            emu.set_requested_scroll_offset(10);

            let mut chunk = enter.to_vec();
            chunk.extend_from_slice(b"hello");
            chunk.extend_from_slice(leave);
            emu.handle_incoming_data(&chunk);

            assert_eq!(
                emu.requested_scroll_offset,
                0,
                "{}",
                String::from_utf8_lossy(enter).escape_debug()
            );
        }
    }

    #[test]
    fn eviction_does_not_advance_the_history_epoch() {
        let mut emu = scrollable_emulator(Some(10), 6);
        let before = emu.internal.handler.buffer().history_epoch();

        for i in 0..40 {
            emu.handle_incoming_data(format!("new{i}\r\n").as_bytes());
        }

        assert!(emu.build_snapshot().row_base > RowNumber::ZERO, "evicted");
        assert_eq!(emu.internal.handler.buffer().history_epoch(), before);
    }

    #[test]
    fn handle_incoming_data_requested_offset_that_clamps_to_zero_keeps_following_output() {
        // No scrollback yet: the requested offset clamps to 0, so the view is
        // at the live bottom and must not be pinned to the row that was on top.
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(20, 5, 8, 16);
        // Fill the screen exactly: every row exists, none is scrollback.
        emu.handle_incoming_data(b"a\r\nb\r\nc\r\nd\r\ne");
        assert_eq!(emu.build_snapshot().max_scroll_offset, 0, "setup");
        emu.set_requested_scroll_offset(5);

        for i in 0..20 {
            emu.handle_incoming_data(format!("line{i}\r\n").as_bytes());
        }

        assert_eq!(emu.requested_scroll_offset, 0);
        assert_eq!(emu.build_snapshot().scroll_offset, 0);
    }

    #[test]
    fn handle_incoming_data_ed22_keeps_a_scrolled_back_view() {
        // ED 22 pushes the screen into the scrollback; the history stays, so
        // the view stays on its row.
        let mut emu = scrollable_emulator(None, 40);
        emu.set_requested_scroll_offset(10);
        let before = top_of_view(&mut emu);

        emu.handle_incoming_data(b"\x1b[22J");

        assert!(emu.requested_scroll_offset > 0);
        assert_eq!(top_of_view(&mut emu), before);
    }

    #[test]
    fn handle_incoming_data_a_query_keeps_the_view_and_is_answered() {
        let (mut emu, rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(20, 5, 8, 16);
        for i in 0..40 {
            emu.handle_incoming_data(format!("row{i}\r\n").as_bytes());
        }
        emu.set_requested_scroll_offset(10);
        let before = top_of_view(&mut emu);
        while rx.try_recv().is_ok() {}

        // Device attributes, then a cursor position report: neither adds a
        // row, so the view must not move.
        for query in [&b"\x1b[c"[..], &b"\x1b[6n"[..]] {
            emu.handle_incoming_data(query);

            assert_eq!(emu.requested_scroll_offset, 10);
            assert_eq!(top_of_view(&mut emu), before);
            assert!(
                matches!(rx.try_recv(), Ok(PtyWrite::Write(_))),
                "the query was answered"
            );
        }
    }

    #[test]
    fn clearing_the_scrollback_leaves_nothing_to_stay_scrolled_into() {
        let mut emu = scrollable_emulator(None, 40);
        emu.set_requested_scroll_offset(10);

        emu.internal.handler.buffer_mut().erase_scrollback();
        emu.handle_incoming_data(b"x");

        assert_eq!(emu.requested_scroll_offset, 0);
        assert_eq!(emu.build_snapshot().scroll_offset, 0);
        assert_eq!(emu.build_snapshot().max_scroll_offset, 0);
    }

    #[test]
    fn handle_incoming_data_at_the_live_bottom_keeps_following_it() {
        let mut emu = scrollable_emulator(None, 40);
        assert_eq!(emu.requested_scroll_offset, 0);

        emu.handle_incoming_data(b"a\r\nb\r\n");

        assert_eq!(emu.requested_scroll_offset, 0);
        assert_eq!(emu.build_snapshot().scroll_offset, 0);
    }

    #[test]
    fn handle_incoming_data_keeps_extra_rows_while_the_view_stays_scrolled_back() {
        let mut emu = scrollable_emulator(None, 40);
        emu.set_requested_scroll_window(10, 3);

        emu.handle_incoming_data(b"a\r\n");

        assert_eq!(emu.requested_scroll_offset, 11);
        assert_eq!(emu.extra_flatten_rows, 3);
    }

    #[test]
    fn handle_incoming_data_zero_offset_unchanged() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.requested_scroll_offset = 0;
        emu.handle_incoming_data(b"data");
        assert_eq!(emu.requested_scroll_offset, 0);
    }

    #[test]
    fn handle_incoming_data_clears_extra_rows() {
        // New output must clear the fold extra-rows request,
        // not just the scroll offset.  Here the offset is already 0 but a fold
        // has extended the window (extra_flatten_rows > 0); new data must still
        // snap fully to the live bottom.
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.set_requested_scroll_window(0, 4);
        emu.handle_incoming_data(b"new data");
        assert_eq!(
            emu.requested_scroll_offset, 0,
            "offset stays at live bottom"
        );
        assert_eq!(
            emu.extra_flatten_rows, 0,
            "fold extra-rows request must be cleared on new output"
        );
    }

    #[test]
    fn handle_incoming_data_clears_extra_rows_with_an_offset_the_scrollback_cannot_hold() {
        // No scrollback: the requested offset clamps to the live bottom, so
        // the view ends there and the fold request goes with it.
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.set_requested_scroll_window(7, 3);
        emu.handle_incoming_data(b"new data");
        assert_eq!(emu.requested_scroll_offset, 0);
        assert_eq!(emu.extra_flatten_rows, 0);
    }

    // ── set_win_size ───────────────────────────────────────────────────────────

    #[test]
    fn set_win_size_same_size_does_not_send_resize() {
        let (mut emu, rx) = TerminalEmulator::new_headless(None);
        // Drain any initial messages.
        while rx.try_recv().is_ok() {}

        let (w, h) = emu.internal.win_size();
        // Setting the same size should not enqueue a Resize message.
        emu.set_win_size(w, h, 8, 16).unwrap();
        assert!(
            rx.try_recv().is_err(),
            "no resize message expected when dimensions are unchanged"
        );
    }

    #[test]
    fn set_win_size_different_size_sends_resize() {
        let (mut emu, rx) = TerminalEmulator::new_headless(None);
        // Drain any initial messages.
        while rx.try_recv().is_ok() {}

        let (w, h) = emu.internal.win_size();
        let new_w = w + 10;
        let new_h = h + 5;
        emu.set_win_size(new_w, new_h, 8, 16).unwrap();

        match rx.try_recv() {
            Ok(PtyWrite::Resize(size)) => {
                assert_eq!(size.width, new_w);
                assert_eq!(size.height, new_h);
            }
            other => panic!("expected Resize message, got: {other:?}"),
        }
    }

    // ── build_snapshot: S8C1T ─────────────────────────────────────────────────

    #[test]
    fn build_snapshot_carries_s8c1t_mode() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        assert_eq!(emu.build_snapshot().s8c1t, S8c1t::SevenBit);

        emu.handle_incoming_data(b"\x1b G");
        assert_eq!(emu.build_snapshot().s8c1t, S8c1t::EightBit);

        emu.handle_incoming_data(b"\x1b F");
        assert_eq!(emu.build_snapshot().s8c1t, S8c1t::SevenBit);
    }

    #[test]
    fn build_snapshot_s8c1t_is_reset_by_ris() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"\x1b G");
        assert_eq!(emu.build_snapshot().s8c1t, S8c1t::EightBit);

        emu.handle_incoming_data(b"\x1bc");
        assert_eq!(emu.build_snapshot().s8c1t, S8c1t::SevenBit);
    }

    // ── build_snapshot: DECANM ────────────────────────────────────────────────

    #[test]
    fn build_snapshot_vt52_mode_follows_decanm() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        assert_eq!(emu.build_snapshot().vt52_mode, Decanm::Ansi);

        emu.handle_incoming_data(b"\x1b[?2l");
        assert_eq!(emu.build_snapshot().vt52_mode, Decanm::Vt52);

        emu.handle_incoming_data(b"\x1b<");
        assert_eq!(emu.build_snapshot().vt52_mode, Decanm::Ansi);
    }

    // ── build_snapshot: transparent background colours ────────────────────────

    /// The rgb in transparent slot 1 of a fresh snapshot, if the slot is set.
    fn snapshot_slot_one_rgb(emu: &mut TerminalEmulator) -> Option<(u8, u8, u8)> {
        let slot = freminal_common::colors::TransparentColorIndex::new(1)?;
        emu.build_snapshot()
            .transparent_background_colors
            .get(slot)
            .map(|color| color.rgb)
    }

    #[test]
    fn build_snapshot_transparent_colours_follow_osc_21_and_the_colour_stack() {
        use freminal_common::colors::{
            BackgroundTransparency, TransparentBackgroundColor, TransparentBackgroundColors,
            TransparentColorIndex, TransparentOpacity,
        };

        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        assert!(
            emu.build_snapshot()
                .transparent_background_colors
                .is_empty()
        );

        // A configured list delivered by the host reaches the snapshot.
        let slot = TransparentColorIndex::new(1).expect("slot 1 exists");
        let configured = TransparentBackgroundColors::empty().with(
            slot,
            Some(TransparentBackgroundColor {
                rgb: (0x10, 0x20, 0x30),
                opacity: TransparentOpacity::Window,
            }),
        );
        emu.internal
            .handler
            .set_background_transparency(BackgroundTransparency {
                window_opacity: 1.0,
                configured,
            });
        assert_eq!(
            emu.build_snapshot().transparent_background_colors,
            configured
        );

        // An OSC 21 set overrides the configured colour.
        emu.handle_incoming_data(b"\x1b]21;transparent_background_color1=red@0.5\x1b\\");
        assert_eq!(snapshot_slot_one_rgb(&mut emu), Some((255, 0, 0)));

        // `key=` empties the slot, hiding the configured colour.
        emu.handle_incoming_data(b"\x1b]21;transparent_background_color1=\x1b\\");
        assert_eq!(snapshot_slot_one_rgb(&mut emu), None);

        // A bare key resets to the configured colour.
        emu.handle_incoming_data(b"\x1b]21;transparent_background_color1\x1b\\");
        assert_eq!(snapshot_slot_one_rgb(&mut emu), Some((0x10, 0x20, 0x30)));

        // Push, change, pop: the pop restores the pushed colour.
        emu.handle_incoming_data(b"\x1b]21;transparent_background_color1=red\x1b\\\x1b[#P");
        emu.handle_incoming_data(b"\x1b]21;transparent_background_color1=blue\x1b\\");
        assert_eq!(snapshot_slot_one_rgb(&mut emu), Some((0, 0, 255)));
        emu.handle_incoming_data(b"\x1b[#Q");
        assert_eq!(snapshot_slot_one_rgb(&mut emu), Some((255, 0, 0)));
    }

    // ── time_until_sync_updates_timeout ───────────────────────────────────────

    /// Pretend `DontDraw` was first observed `age` ago, instead of sleeping.
    fn backdate_sync_clock(emu: &mut TerminalEmulator, age: Duration) {
        emu.dont_draw_entered_at = Some(
            Instant::now()
                .checked_sub(age)
                .expect("backdated instant must not underflow"),
        );
    }

    #[test]
    fn sync_timeout_accessor_is_none_outside_dont_draw() {
        let mut emu = make_headless();
        assert_eq!(emu.time_until_sync_updates_timeout(), None);

        // A snapshot built in the default Draw mode starts no clock.
        let _ = emu.build_snapshot();
        assert_eq!(emu.time_until_sync_updates_timeout(), None);
    }

    #[test]
    fn sync_timeout_accessor_is_none_until_the_first_snapshot_starts_the_clock() {
        let mut emu = make_headless();
        emu.handle_incoming_data(b"\x1b[?2026h");

        // DontDraw is set but no snapshot has been built, so the timeout has no
        // start instant yet and the accessor must not invent one.
        assert_eq!(emu.time_until_sync_updates_timeout(), None);

        let _ = emu.build_snapshot();
        let remaining = emu
            .time_until_sync_updates_timeout()
            .expect("the first DontDraw snapshot starts the clock");
        assert!(
            remaining <= Duration::from_millis(SYNC_UPDATES_TIMEOUT_MS),
            "remaining time must not exceed the full timeout"
        );
        assert!(
            remaining > Duration::ZERO,
            "a fresh clock must not already be expired"
        );
    }

    #[test]
    fn sync_timeout_accessor_reports_the_time_left_inside_dont_draw() {
        let mut emu = make_headless();
        emu.handle_incoming_data(b"\x1b[?2026h");
        let _ = emu.build_snapshot();

        backdate_sync_clock(&mut emu, Duration::from_millis(120));
        let remaining = emu
            .time_until_sync_updates_timeout()
            .expect("DontDraw with a running clock has a remaining time");
        // At least 120 ms have elapsed, so at most 80 ms remain.
        assert!(
            remaining <= Duration::from_millis(80),
            "remaining time must shrink as the clock ages, got {remaining:?}"
        );
        assert!(
            remaining > Duration::ZERO,
            "120 ms is inside the 200 ms window"
        );
    }

    #[test]
    fn sync_timeout_accessor_is_zero_once_expired_and_none_after_the_reset() {
        let mut emu = make_headless();
        emu.handle_incoming_data(b"\x1b[?2026h");
        assert!(
            emu.build_snapshot().skip_draw,
            "DontDraw suppresses drawing"
        );

        backdate_sync_clock(
            &mut emu,
            Duration::from_millis(SYNC_UPDATES_TIMEOUT_MS) + Duration::from_secs(1),
        );
        assert_eq!(
            emu.time_until_sync_updates_timeout(),
            Some(Duration::ZERO),
            "an elapsed deadline saturates to ZERO until a snapshot applies it"
        );

        // The accessor is read-only: asking did not apply the timeout.
        assert!(emu.internal.skip_draw_always());

        let snap = emu.build_snapshot();
        assert!(!snap.skip_draw, "the snapshot applies the timeout");
        assert_eq!(emu.time_until_sync_updates_timeout(), None);
    }

    #[test]
    fn sync_timeout_accessor_is_none_after_the_program_resets_the_mode() {
        let mut emu = make_headless();
        emu.handle_incoming_data(b"\x1b[?2026h");
        let _ = emu.build_snapshot();
        assert!(emu.time_until_sync_updates_timeout().is_some());

        // The mode flips back before the next snapshot clears the clock; the
        // stale start instant must not be reported as a pending deadline.
        emu.handle_incoming_data(b"\x1b[?2026l");
        assert_eq!(emu.time_until_sync_updates_timeout(), None);
    }

    // ── build_snapshot: cache invalidation ────────────────────────────────────

    #[test]
    fn build_snapshot_first_call_stamps_fresh_row_epochs() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"hello");
        let snap = emu.build_snapshot();
        // First-ever snapshot must stamp every row with a distinct epoch —
        // there is no prior cache to compare against, so every row is
        // treated as freshly changed.
        let unique: std::collections::HashSet<u64> = snap.row_epochs.iter().copied().collect();
        assert_eq!(
            unique.len(),
            snap.row_epochs.len(),
            "first snapshot should stamp every row with a distinct epoch"
        );
    }

    #[test]
    fn build_snapshot_second_call_no_data_has_unchanged_row_epochs() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"hello");
        let first = emu.build_snapshot();
        // Second snapshot with no new data: row_epochs should be unchanged.
        let snap2 = emu.build_snapshot();
        assert_eq!(
            first.row_epochs, snap2.row_epochs,
            "second snapshot with no new data should carry identical row_epochs"
        );
    }

    #[test]
    fn build_snapshot_scroll_offset_change_invalidates_cache() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        // Default terminal is 100x100.  Write >100 lines to create scrollback.
        for _ in 0..110 {
            emu.handle_incoming_data(b"line of text\r\n");
        }
        let snap1 = emu.build_snapshot();
        // Confirm we actually have scrollback to scroll into.
        assert!(
            snap1.max_scroll_offset > 0,
            "expected scrollback after writing >100 lines, got max_scroll_offset={}",
            snap1.max_scroll_offset
        );
        // Move scroll offset by 1 — cache should be invalidated.
        emu.set_requested_scroll_offset(1);
        let snap2 = emu.build_snapshot();
        assert_ne!(
            snap1.row_epochs, snap2.row_epochs,
            "scroll offset change should invalidate the cache and re-stamp row_epochs"
        );
    }

    #[test]
    fn build_snapshot_size_change_invalidates_cache() {
        let (mut emu, rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"hello");
        let snap1 = emu.build_snapshot();

        // Resize terminal — this should invalidate the cache.
        let (w, h) = emu.internal.win_size();
        emu.set_win_size(w + 10, h, 8, 16).unwrap();
        // Drain the resize message.
        while rx.try_recv().is_ok() {}

        let snap2 = emu.build_snapshot();
        assert_ne!(
            snap1.row_epochs, snap2.row_epochs,
            "terminal resize should invalidate the visible snap cache and \
             re-stamp row_epochs"
        );
    }

    #[test]
    fn search_corpus_over_open_fold_does_not_thrash_idle_row_epochs() {
        // Regression: `search_corpus` used to flatten the visible
        // window via the incremental/cached merge path with `extra_rows ==
        // 0`, always. When the GUI's snapshot path had a command-block fold
        // open (`extra_rows > 0`), that search overwrote
        // `freminal_buffer::Buffer::merge_cache` with a mismatched
        // fingerprint: that differently-windowed call missed the cached
        // fingerprint, took the full-merge fallback, and replaced the cache.
        // The GUI's own chars/tags path tolerates a
        // stale `merge_cache` — it only re-invokes the incremental merge when
        // a visible row is dirty, otherwise it reuses its own separate
        // snapshot-level cache — but `visible_row_epochs` checks
        // `merge_cache`'s fingerprint on every call regardless of dirtiness,
        // and its mismatch fallback mints a fresh, unstable epoch stamp for
        // every row without writing anything back. So the single mismatched
        // write left every subsequent *idle* snapshot minting a brand new set
        // of throwaway epochs, forever, with no second search required.
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(10, 5, 8, 16);

        // Enough scrollback that an "open fold" extra-rows request actually
        // has real rows above the normal window to pull from.
        for i in 0..20 {
            emu.handle_incoming_data(format!("row{i}\r\n").as_bytes());
        }

        // Simulate an open command-block fold: request 3 extra rows above
        // the normal visible window, then establish a baseline snapshot.
        emu.set_requested_scroll_window(0, 3);
        let baseline = emu.build_snapshot();
        assert!(
            baseline.window_extra_rows > 0,
            "test setup must produce a nonzero effective extra-rows window \
             (open-fold-equivalent), got {}",
            baseline.window_extra_rows
        );

        // Run a search over the plain `extra_rows == 0` window. Before the
        // fix this used `Buffer::visible_as_tchars_and_tags`, which reads and
        // replaces `merge_cache`.
        let _ = emu.internal.handler.search_corpus(0);

        // Two subsequent idle snapshots — no new PTY data, no scroll/fold
        // change in between — must retain byte-identical row_epochs. Neither
        // call below touches `handle_incoming_data`, `set_requested_scroll_window`,
        // or anything else that would legitimately invalidate the cache, so
        // any change here can only be the bug's fingerprint-thrash.
        let idle1 = emu.build_snapshot();
        assert_eq!(
            baseline.row_epochs, idle1.row_epochs,
            "search_corpus must not disturb idle row_epochs (first idle \
             snapshot after search)"
        );

        // Run a second search to prove this isn't a one-shot coincidence —
        // the old bug reproduced on every subsequent idle snapshot, not just
        // the first one after a search.
        let _ = emu.internal.handler.search_corpus(0);
        let idle2 = emu.build_snapshot();
        assert_eq!(
            idle1.row_epochs, idle2.row_epochs,
            "search_corpus must not disturb idle row_epochs (second idle \
             snapshot after a second search)"
        );

        // Control: prove epochs are not frozen outright — a genuine content
        // change must still bump them. Mutate exactly one visible row
        // directly through the public `Buffer` API (`set_cursor_pos` +
        // `insert_text`) rather than `handle_incoming_data`, so the fold
        // window (`extra_flatten_rows`) is left completely undisturbed —
        // `handle_incoming_data` would reset it and change the flatten
        // window's row count, which would make a row_epochs difference prove
        // geometry changed rather than content. Screen row 0 is the top of
        // the *plain* visible window; it lies inside the fold-extended
        // window too (the extra fold rows sit strictly above it), so this
        // keeps the exact same window as `idle2`.
        {
            let buffer = emu.internal.handler.buffer_mut();
            buffer.set_cursor_pos(Some(0), Some(0));
            buffer.insert_text(&[TChar::from('Z')]);
        }
        let mutated = emu.build_snapshot();

        assert_eq!(
            mutated.window_extra_rows, idle2.window_extra_rows,
            "the fold window must be unchanged by this in-place content edit"
        );
        assert!(
            mutated.window_extra_rows > 0,
            "the fold window must still be open for this control to be meaningful"
        );
        assert_eq!(
            mutated.row_epochs.len(),
            idle2.row_epochs.len(),
            "row count must be unchanged by a same-window content edit"
        );

        let differing: Vec<usize> = idle2
            .row_epochs
            .iter()
            .zip(mutated.row_epochs.iter())
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(
            differing.len(),
            1,
            "editing exactly one visible row's content must bump exactly \
             one row's epoch; differing indices: {differing:?}"
        );
        assert_eq!(
            differing[0], mutated.window_extra_rows,
            "the changed epoch must be at window position `window_extra_rows` \
             — the top of the plain visible window, where the edit landed"
        );
    }

    // ── set_requested_scroll_offset / reset_scroll_offset ───────────────────────────

    #[test]
    fn set_and_reset_scroll_offset() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.set_requested_scroll_offset(7);
        assert_eq!(emu.requested_scroll_offset, 7);
        emu.reset_scroll_offset();
        assert_eq!(emu.requested_scroll_offset, 0);
    }

    #[test]
    fn return_to_live_bottom_returns_a_scrolled_back_view_and_reports_the_move() {
        let mut emu = scrollable_emulator(None, 40);
        emu.set_requested_scroll_window(10, 3);

        assert_eq!(emu.return_to_live_bottom(), ViewMove::Moved);

        assert_eq!(emu.requested_scroll_offset, 0);
        assert_eq!(emu.extra_flatten_rows, 0);
    }

    #[test]
    fn return_to_live_bottom_at_the_bottom_changes_nothing() {
        let mut emu = scrollable_emulator(None, 40);
        emu.set_requested_scroll_window(0, 3);

        assert_eq!(emu.return_to_live_bottom(), ViewMove::Unchanged);

        assert_eq!(emu.requested_scroll_offset, 0);
        assert_eq!(emu.extra_flatten_rows, 3, "a fold at the bottom is kept");
    }

    // ── write_gui_reply ───────────────────────────────────────────────────────

    #[test]
    fn write_gui_reply_delivers_framed_bytes_on_write_channel() {
        let (mut emu, rx) = TerminalEmulator::new_headless(None);
        emu.write_gui_reply(&GuiReply::WindowPosition { x: 10, y: 20 });
        match rx.try_recv() {
            Ok(PtyWrite::Write(bytes)) => assert_eq!(bytes, b"\x1b[3;10;20t".to_vec()),
            other => panic!("expected PtyWrite::Write, got {other:?}"),
        }
        assert!(rx.try_recv().is_err());
    }

    // ── write_raw_bytes ──────────────────────────────────────

    #[test]
    fn write_raw_bytes_succeeds() {
        let (emu, rx) = TerminalEmulator::new_headless(None);
        // Drain initial messages.
        while rx.try_recv().is_ok() {}

        emu.write_raw_bytes(b"hello pty").unwrap();

        match rx.try_recv() {
            Ok(PtyWrite::Write(bytes)) => {
                assert_eq!(bytes, b"hello pty");
            }
            other => panic!("expected PtyWrite::Write, got: {other:?}"),
        }
    }

    // ── consent decisions ──────────────────────────────────────────────────────

    fn ask_consent(
        emu: &mut TerminalEmulator,
        owner: crate::terminal_handler::ProtocolOwner,
    ) -> freminal_common::buffer_states::consent::ConsentId {
        use freminal_common::buffer_states::consent::{ConsentProtocol, SessionChoice};
        emu.internal
            .handler
            .request_consent(
                ConsentProtocol::file_send(),
                SessionChoice::NotOffered,
                owner,
            )
            .expect("a request is accepted")
    }

    #[test]
    fn a_decision_for_a_pending_request_is_routed_to_its_owner_once() {
        use crate::terminal_handler::{ProtocolOwner, SessionKey};
        use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentDecision};
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let owner = ProtocolOwner::FileTransfer(SessionKey::new(4));
        let id = ask_consent(&mut emu, owner);

        assert_eq!(
            emu.receive_consent_answer(
                id,
                ConsentAnswer::Decided(ConsentDecision::AllowedForSession)
            ),
            ConsentReceipt::Delivered {
                owner,
                decision: ConsentDecision::AllowedForSession
            }
        );
        assert_eq!(
            emu.receive_consent_answer(id, ConsentAnswer::Decided(ConsentDecision::Allowed)),
            ConsentReceipt::Ignored,
            "an answer is accepted once"
        );
    }

    #[test]
    fn the_snapshot_carries_paste_events_and_a_reset_clears_it() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        assert_eq!(emu.build_snapshot().paste_events, PasteEvents::Disabled);

        emu.handle_incoming_data(b"\x1b[?5522h");
        assert_eq!(emu.build_snapshot().paste_events, PasteEvents::Enabled);

        emu.handle_incoming_data(b"\x1b[?5522l");
        assert_eq!(emu.build_snapshot().paste_events, PasteEvents::Disabled);

        emu.handle_incoming_data(b"\x1b[?5522h\x1bc");
        assert_eq!(emu.build_snapshot().paste_events, PasteEvents::Disabled);
    }

    #[test]
    fn an_allowed_kitty_clipboard_read_reaches_the_gui_queue_without_more_output() {
        use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentDecision};
        use freminal_common::buffer_states::window_manipulation::WindowManipulation;
        use freminal_common::config::KittyClipboardReadPolicy;
        use freminal_common::host_capabilities::{HostCapabilities, KittyClipboardSupport};
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.internal
            .handler
            .set_host_capabilities(HostCapabilities {
                kitty_clipboard: KittyClipboardSupport {
                    read_policy: KittyClipboardReadPolicy::Ask,
                    ..KittyClipboardSupport::CONSERVATIVE
                },
                ..HostCapabilities::default()
            });
        // `dGV4dC9wbGFpbg==` is "text/plain".
        emu.handle_incoming_data(b"\x1b]5522;type=read;dGV4dC9wbGFpbg==\x1b\\");
        let id = std::mem::take(&mut emu.internal.window_commands)
            .into_iter()
            .find_map(|command| match command {
                WindowManipulation::RequestConsent { id, .. } => Some(id),
                _ => None,
            })
            .expect("the read asks the user");

        let _ = emu.receive_consent_answer(id, ConsentAnswer::Decided(ConsentDecision::Allowed));

        assert!(
            emu.internal
                .window_commands
                .iter()
                .any(|command| matches!(command, WindowManipulation::ReadClipboardContent { .. })),
            "the permitted read is queued for the GUI at once"
        );
    }

    #[test]
    fn a_decision_for_an_id_not_pending_is_ignored() {
        use crate::terminal_handler::{ProtocolOwner, SessionKey};
        use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentDecision, ConsentId};
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let owner = ProtocolOwner::FileTransfer(SessionKey::new(4));
        let id = ask_consent(&mut emu, owner);

        assert_eq!(
            emu.receive_consent_answer(
                ConsentId::new(99),
                ConsentAnswer::Decided(ConsentDecision::Allowed)
            ),
            ConsentReceipt::Ignored
        );
        assert_eq!(
            emu.receive_consent_answer(id, ConsentAnswer::Decided(ConsentDecision::Denied)),
            ConsentReceipt::Delivered {
                owner,
                decision: ConsentDecision::Denied
            },
            "the pending request is unaffected"
        );
    }

    #[test]
    fn with_nothing_pending_every_decision_is_ignored() {
        use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentDecision, ConsentId};
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        assert_eq!(
            emu.receive_consent_answer(
                ConsentId::new(0),
                ConsentAnswer::Decided(ConsentDecision::Allowed)
            ),
            ConsentReceipt::Ignored
        );
    }

    // ── dummy_for_bench ────────────────────────────────────────────────────────

    #[test]
    fn dummy_for_bench_does_not_panic() {
        let _ = TerminalEmulator::dummy_for_bench();
    }

    // ── handle_resize_event ────────────────────────────────────────────────────

    #[test]
    fn handle_resize_event_updates_size_and_sends_resize() {
        let (mut emu, rx) = TerminalEmulator::new_headless(None);
        // Drain initial messages.
        while rx.try_recv().is_ok() {}

        emu.handle_resize_event(120, 40, 9, 18);

        let (w, h) = emu.internal.win_size();
        assert_eq!(w, 120);
        assert_eq!(h, 40);

        // Should have sent a PtyWrite::Resize
        match rx.try_recv() {
            Ok(PtyWrite::Resize(size)) => {
                assert_eq!(size.width, 120);
                assert_eq!(size.height, 40);
                // Pixel dimensions are total (per-cell * chars)
                assert_eq!(size.pixel_width, 9 * 120);
                assert_eq!(size.pixel_height, 18 * 40);
            }
            other => panic!("expected PtyWrite::Resize, got: {other:?}"),
        }
    }

    #[test]
    fn handle_resize_event_same_size_still_sends_resize() {
        let (mut emu, rx) = TerminalEmulator::new_headless(None);
        while rx.try_recv().is_ok() {}

        let (w, h) = emu.internal.win_size();
        // handle_resize_event always sends, unlike set_win_size
        emu.handle_resize_event(w, h, 8, 16);

        // Should still send a resize (handle_resize_event doesn't check old==new)
        match rx.try_recv() {
            Ok(PtyWrite::Resize(size)) => {
                assert_eq!(size.width, w);
                assert_eq!(size.height, h);
            }
            other => panic!("expected PtyWrite::Resize, got: {other:?}"),
        }
    }

    // ── key encoding under the modes the terminal publishes ─────────────────

    /// The bytes `key` encodes to under the modes `emu` publishes now.
    fn encoded_under_published_modes(
        emu: &mut TerminalEmulator,
        key: &crate::input::KeyEvent,
    ) -> Vec<u8> {
        let modes = crate::input::EncodeModes::from_snapshot(&emu.build_snapshot());
        match key.encode(&modes) {
            TerminalInputPayload::Single(byte) => vec![byte],
            TerminalInputPayload::Many(bytes) => bytes.to_vec(),
            TerminalInputPayload::Owned(bytes) => bytes,
        }
    }

    fn plain_press(key: crate::input::FunctionalKey) -> crate::input::KeyEvent {
        crate::input::KeyEvent {
            key: crate::input::KeyId::Functional(key),
            mods: KeyModifiers::NONE,
            event: crate::input::KeyEventType::Press,
            text: None,
        }
    }

    #[test]
    fn cursor_key_encoding_follows_decckm_and_s8c1t_set_through_the_stream() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let up = plain_press(crate::input::FunctionalKey::Up);
        assert_eq!(encoded_under_published_modes(&mut emu, &up), b"\x1b[A");

        emu.handle_incoming_data(b"\x1b G");
        assert_eq!(encoded_under_published_modes(&mut emu, &up), b"\x9bA");

        emu.handle_incoming_data(b"\x1b[?1h");
        assert_eq!(encoded_under_published_modes(&mut emu, &up), b"\x8fA");

        emu.handle_incoming_data(b"\x1b F");
        assert_eq!(encoded_under_published_modes(&mut emu, &up), b"\x1bOA");
    }

    #[test]
    fn enter_encoding_follows_lnm_set_through_the_stream() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let enter = plain_press(crate::input::FunctionalKey::Enter);
        assert_eq!(encoded_under_published_modes(&mut emu, &enter), b"\r");

        emu.handle_incoming_data(b"\x1b[20h");
        assert_eq!(encoded_under_published_modes(&mut emu, &enter), b"\r\n");

        emu.handle_incoming_data(b"\x1b[20l");
        assert_eq!(encoded_under_published_modes(&mut emu, &enter), b"\r");
    }

    // ── echo_off_atomic ────────────────────────────────────────────────────────

    #[test]
    fn echo_off_atomic_headless_returns_none() {
        let emu = make_headless();
        assert!(
            emu.echo_off_atomic().is_none(),
            "headless emulator should return None for echo_off_atomic"
        );
    }

    // ── child_exit_rx ────────────────────────────────────────────────────────

    #[test]
    fn child_exit_rx_headless_returns_none() {
        let emu = make_headless();
        assert!(
            emu.child_exit_rx().is_none(),
            "headless emulator should return None for child_exit_rx"
        );
    }

    // ── build_snapshot with alternate screen ──────────────────────────────────

    #[test]
    fn build_snapshot_alternate_screen_zeroes_scroll() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        // Write enough to create scrollback on primary screen.
        for _ in 0..110 {
            emu.handle_incoming_data(b"line\r\n");
        }
        let snap1 = emu.build_snapshot();
        assert!(snap1.max_scroll_offset > 0);

        // Enter alternate screen via DECSET ?1049
        emu.handle_incoming_data(b"\x1b[?1049h");
        let snap2 = emu.build_snapshot();
        assert_eq!(snap2.active_screen, BufferType::Alternate);
        assert_eq!(snap2.scroll_offset, 0);
        assert_eq!(snap2.max_scroll_offset, 0);
    }

    /// The visible text of a snapshot: every ASCII glyph, in order, with row
    /// breaks and padding dropped.
    fn visible_text(snap: &TerminalSnapshot) -> String {
        snap.visible_chars
            .iter()
            .filter_map(|c| match c {
                freminal_common::buffer_states::tchar::TChar::Ascii(b) if *b != b' ' => {
                    Some(char::from(*b))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn build_snapshot_reentered_alternate_screen_is_blank_and_primary_survives() {
        // The alternate screen's contents persist while parked, so
        // the blank screen a second `?1049h` shows is the *clear*, and no
        // per-buffer snapshot cache (which still holds the previous alternate
        // session's flattened "ALT") may mask it.
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"primary");
        let _ = emu.build_snapshot();

        emu.handle_incoming_data(b"\x1b[?1049h");
        emu.handle_incoming_data(b"ALT");
        let first_alt = emu.build_snapshot();
        assert_eq!(first_alt.active_screen, BufferType::Alternate);
        assert!(visible_text(&first_alt).contains("ALT"));

        emu.handle_incoming_data(b"\x1b[?1049l");
        let back = emu.build_snapshot();
        assert_eq!(back.active_screen, BufferType::Primary);
        assert_eq!(visible_text(&back), "primary", "primary text intact");

        emu.handle_incoming_data(b"\x1b[?1049h");
        let second_alt = emu.build_snapshot();
        assert_eq!(second_alt.active_screen, BufferType::Alternate);
        assert_eq!(
            visible_text(&second_alt),
            "",
            "a re-entered alternate screen is blank: the clear must not be \
             masked by the stashed alternate snapshot cache"
        );

        emu.handle_incoming_data(b"\x1b[?1049l");
        let primary_again = emu.build_snapshot();
        assert_eq!(primary_again.active_screen, BufferType::Primary);
        assert_eq!(visible_text(&primary_again), "primary");
    }

    #[test]
    fn build_snapshot_alternate_screen_switch_invalidates_cache() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"primary content");
        let primary_snap = emu.build_snapshot();

        // Switch to alternate screen — the active cache holds primary content,
        // which must not be reused; the blank alt screen differs, so this is a
        // genuine change.
        emu.handle_incoming_data(b"\x1b[?1049h");
        let snap = emu.build_snapshot();
        assert_ne!(
            primary_snap.row_epochs, snap.row_epochs,
            "switching to alternate screen should re-stamp row_epochs"
        );
    }

    #[test]
    fn build_snapshot_return_to_primary_unchanged_content_reuses_visible_chars_arc() {
        // Alt/primary one-frame tax: returning to the primary screen
        // with byte-identical restored content must reuse the SAME
        // `visible_chars` Arc allocation (proving the per-buffer cache swap in
        // `interface.rs` preserves the primary baseline across the alt-screen
        // excursion), even though `row_epochs` cannot make the same claim —
        // `switch_to_alternate`/`switch_to_primary` unconditionally clear
        // `freminal_buffer::Buffer::merge_cache`, an independent cache with no
        // per-buffer stash, so `row_epochs` conservatively takes the "no
        // cached merge covers this window" fallback and re-stamps every row.
        // That is the documented over-report cost, not a bug: see
        // `TerminalEmulator::build_snapshot`'s "Per-row content epochs" comment.
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"primary content");
        let primary_snap = emu.build_snapshot();
        // A second primary snapshot with no changes is stable.
        let stable = emu.build_snapshot();
        assert_eq!(
            primary_snap.row_epochs, stable.row_epochs,
            "idle primary must have unchanged row_epochs"
        );
        let primary_arc = Arc::clone(&stable.visible_chars);

        // Enter the alternate screen and render it (writes some alt content).
        emu.handle_incoming_data(b"\x1b[?1049h");
        emu.handle_incoming_data(b"alt screen stuff");
        let alt_snap = emu.build_snapshot();
        assert_eq!(alt_snap.active_screen, BufferType::Alternate);

        // Leave the alternate screen — `switch_to_primary` restores the primary
        // rows exactly as they were. The restored content is byte-identical to
        // what we last rendered on primary, so the returning snapshot must
        // reuse the same `visible_chars` Arc (the fix; previously verified via
        // the now-deleted sticky `content_changed` bool instead).
        emu.handle_incoming_data(b"\x1b[?1049l");
        let returned = emu.build_snapshot();
        assert_eq!(
            returned.active_screen,
            BufferType::Primary,
            "should be back on the primary screen"
        );
        assert!(
            Arc::ptr_eq(&returned.visible_chars, &primary_arc),
            "returning to a byte-identical primary screen must reuse the same \
             visible_chars Arc (one-frame tax fix)"
        );
        assert_ne!(
            stable.row_epochs, returned.row_epochs,
            "row_epochs is expected to re-stamp on an alt-screen round trip \
             (merge_cache has no per-buffer stash), even though visible_chars \
             is reused — this pins the known over-report, not a regression"
        );
    }

    #[test]
    fn build_snapshot_idle_rebuild_reuses_same_visible_chars_arc() {
        // The GUI relies EXCLUSIVELY on `Arc::ptr_eq` of
        // `visible_chars` (not the deleted sticky `content_changed` flag) to
        // decide whether the GUI must rebuild. That is only sound if an idle
        // `build_snapshot` (nothing dirty) returns the *same* `Arc`
        // allocation, not a fresh clone with identical bytes. Assert the
        // pointer identity directly so the invariant is guarded by a test, not
        // only by inspection.
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"stable content");
        let first = emu.build_snapshot();
        let second = emu.build_snapshot();
        assert_eq!(
            first.row_epochs, second.row_epochs,
            "an idle rebuild must not re-stamp row_epochs"
        );
        assert!(
            Arc::ptr_eq(&first.visible_chars, &second.visible_chars),
            "an idle rebuild must reuse the SAME visible_chars Arc allocation \
             (Arc::ptr_eq) so the GUI's ptr-identity change detection is sound"
        );
    }

    #[test]
    fn build_snapshot_repeated_primary_alt_bounce_without_writes_reuses_arc() {
        // Repeated bounce: walk
        // primary -> alt -> primary -> alt (2nd time) with NO writes to the
        // alt buffer, and assert the returning primary snapshot reuses the
        // byte-identical `visible_chars` Arc. This exercises the per-buffer
        // cache-swap stash across a REPEATED bounce (the existing tests only
        // do a single round trip), which is relied on now that no sticky `content_changed`
        // flag backs up the ptr_eq check on the GUI side.
        //
        // `row_epochs` is asserted to re-stamp on every bounce rather than
        // asserted unchanged: `switch_to_alternate`/`switch_to_primary`
        // unconditionally clear `freminal_buffer::Buffer::merge_cache`
        // (an independent cache with no per-buffer stash), so the epoch
        // conservatively over-reports change on every alt-screen round trip
        // even when `visible_chars` itself is proven byte-identical and reused.
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"primary baseline");
        let _ = emu.build_snapshot();
        let primary_stable = emu.build_snapshot();
        let primary_arc = Arc::clone(&primary_stable.visible_chars);

        // First excursion: enter alt (no writes), render, leave.
        emu.handle_incoming_data(b"\x1b[?1049h");
        let _ = emu.build_snapshot();
        emu.handle_incoming_data(b"\x1b[?1049l");
        let returned_once = emu.build_snapshot();
        assert_eq!(
            returned_once.active_screen,
            BufferType::Primary,
            "back on primary after first excursion"
        );
        assert_ne!(
            primary_stable.row_epochs, returned_once.row_epochs,
            "row_epochs is expected to re-stamp on the first round trip"
        );
        assert!(
            Arc::ptr_eq(&returned_once.visible_chars, &primary_arc),
            "first return must reuse the primary visible_chars Arc"
        );

        // Second excursion: enter alt AGAIN (still no writes), render, leave.
        emu.handle_incoming_data(b"\x1b[?1049h");
        let _ = emu.build_snapshot();
        emu.handle_incoming_data(b"\x1b[?1049l");
        let returned_twice = emu.build_snapshot();
        assert_eq!(
            returned_twice.active_screen,
            BufferType::Primary,
            "back on primary after second excursion"
        );
        assert_ne!(
            returned_once.row_epochs, returned_twice.row_epochs,
            "row_epochs is expected to re-stamp on the second round trip too"
        );
        assert!(
            Arc::ptr_eq(&returned_twice.visible_chars, &primary_arc),
            "second return must STILL reuse the primary visible_chars Arc \
             (repeated bounce must not silently reallocate)"
        );
    }

    #[test]
    fn build_snapshot_scrolled_primary_to_alt_to_primary_does_not_reuse_scrolled_content() {
        // A primary snapshot taken while
        // scrolled back must NOT be restored (via the per-buffer cache swap)
        // after returning from the alternate screen, because entering alt
        // forces scroll_offset = 0 — the stashed content is for a different
        // visible window. Regression guard for the "stale scrolled-back
        // viewport reused at offset 0" bug.
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        // Produce enough distinct lines to create scrollback. Each line's
        // content is unique so we can distinguish the scrolled window from the
        // live bottom.
        for i in 0..200u32 {
            emu.handle_incoming_data(format!("line{i}\r\n").as_bytes());
        }
        // Snapshot at the live bottom first (warms the primary cache clean).
        let _ = emu.build_snapshot();

        // Scroll back into history and snapshot — this caches a primary
        // VisibleSnap for scroll_offset > 0.
        emu.set_requested_scroll_offset(50);
        let scrolled = emu.build_snapshot();
        assert_eq!(scrolled.scroll_offset, 50, "should be scrolled back");
        let scrolled_first_row = first_visible_row(&scrolled.visible_chars);

        // Enter the alternate screen. This forces scroll_offset = 0, swaps the
        // scrolled-back primary cache into the stash, and the scroll-change
        // path must clear that stash.
        emu.handle_incoming_data(b"\x1b[?1049h");
        let _ = emu.build_snapshot();

        // Leave the alternate screen. GUI offset is still 0, so we are at the
        // live bottom. The returned snapshot must reflect the live-bottom
        // primary content, NOT the stale scrolled-back window.
        emu.handle_incoming_data(b"\x1b[?1049l");
        let returned = emu.build_snapshot();
        assert_eq!(
            returned.scroll_offset, 0,
            "should be at the live bottom after returning"
        );
        let returned_first_row = first_visible_row(&returned.visible_chars);
        assert_ne!(
            returned_first_row, scrolled_first_row,
            "returning to the live bottom must not reuse the scrolled-back \
             primary viewport (stale-viewport cache bug)"
        );

        // And it must match a fresh flatten at offset 0 (the source of truth).
        let expected = emu
            .internal
            .handler
            .buffer_mut()
            .visible_as_tchars_and_tags_extended(0, 0)
            .0;
        let expected_first_row = first_visible_row(&expected);
        assert_eq!(
            returned_first_row, expected_first_row,
            "returned content must match a fresh live-bottom flatten"
        );
    }

    #[test]
    fn build_snapshot_return_to_primary_with_changed_content_has_changed_row_epochs() {
        // Guard the other direction: if the primary content genuinely differs
        // when we return (e.g. output arrived on primary via the alt buffer's
        // exit sequence), row_epochs must still differ from the pre-excursion
        // baseline. Here we change the primary AFTER leaving alt to force a
        // real diff.
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"primary content");
        let baseline = emu.build_snapshot();
        emu.handle_incoming_data(b"\x1b[?1049h");
        let _ = emu.build_snapshot();
        emu.handle_incoming_data(b"\x1b[?1049l");
        // New output on the restored primary screen.
        emu.handle_incoming_data(b" plus more");
        let returned = emu.build_snapshot();
        assert_ne!(
            baseline.row_epochs, returned.row_epochs,
            "genuinely changed primary content must re-stamp row_epochs"
        );
    }

    // ── collect_visible_images (no images case is trivially covered; test image path) ──

    #[test]
    fn build_snapshot_without_images_has_empty_image_data() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"plain text");
        let snap = emu.build_snapshot();
        assert!(snap.images().is_empty(), "no images in plain text buffer");
    }

    #[test]
    fn image_free_snapshot_has_none_for_all_three_image_fields() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"plain text");
        // The first snapshot builds the cache, the second serves from it.
        for snap in [emu.build_snapshot(), emu.build_snapshot()] {
            assert!(snap.images.is_none());
            assert!(snap.image_placements.is_none());
            assert!(snap.image_placeholder_runs.is_none());
            assert_eq!(snap.images().len(), 0);
            assert_eq!(snap.image_placements().len(), 0);
            assert_eq!(snap.image_placeholder_runs().len(), 0);
        }
    }

    #[test]
    fn image_snapshot_has_some_for_all_three_image_fields_it_uses() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        send_kitty_pixel(&mut emu, "a=T,i=5");
        let snap = emu.build_snapshot();
        assert!(snap.images.is_some());
        assert!(snap.image_placements.is_some());
        assert!(
            snap.image_placeholder_runs.is_none(),
            "no virtual placement, so no runs"
        );
        assert_eq!(snap.image_placements().len(), 1);
    }

    #[test]
    fn unchanged_terminal_with_a_placement_reuses_the_placement_list() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        send_kitty_pixel(&mut emu, "a=T,i=5");
        let first = emu.build_snapshot();
        let second = emu.build_snapshot();
        assert!(Arc::ptr_eq(
            first.image_placements.as_ref().expect("placed image"),
            second.image_placements.as_ref().expect("placed image"),
        ));
    }

    #[test]
    fn build_snapshot_with_iterm2_image_has_image_data() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        // Build a minimal iTerm2 inline image OSC sequence:
        // OSC 1337 ; File = inline=1 : <base64> BEL
        // Use a tiny 1x1 pixel PNG as the payload.
        let pixel_data = b"\x89PNG\r\n\x1a\nfake";
        let b64 = freminal_common::base64::encode(pixel_data);
        let osc = format!("\x1b]1337;File=inline=1:{b64}\x07");
        emu.handle_incoming_data(osc.as_bytes());
        let snap = emu.build_snapshot();
        // The image should be stored — check placements are populated.
        // Note: The actual rendering may or may not produce placements
        // depending on whether the image was successfully decoded and placed.
        // We primarily verify the code path doesn't panic.
        let _ = snap.images();
    }

    // ── snapshot image sharing ──────────────────────────────────────────────

    /// Send one kitty graphics command carrying a single transparent RGBA
    /// pixel (`AAAAAA==` is four zero bytes in base64).
    fn send_kitty_pixel(emu: &mut TerminalEmulator, control: &str) {
        let command = format!("\x1b_G{control},f=32,s=1,v=1;AAAAAA==\x1b\\");
        emu.handle_incoming_data(command.as_bytes());
    }

    /// The store's shared handle for image `id`.
    fn stored_image(emu: &TerminalEmulator, id: u64) -> Arc<InlineImage> {
        Arc::clone(
            emu.internal
                .handler
                .buffer()
                .image_store()
                .get_shared(id)
                .expect("the image is stored"),
        )
    }

    #[test]
    fn snapshot_images_are_the_stores_own_arcs() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        send_kitty_pixel(&mut emu, "a=T,i=5");

        let first = emu.build_snapshot();
        let stored = stored_image(&emu, 5);
        assert!(
            Arc::ptr_eq(&stored, &first.images()[&5]),
            "the snapshot shares the store's image, not a copy"
        );

        // Nothing changed, so a second snapshot shares the same image too.
        let second = emu.build_snapshot();
        assert!(Arc::ptr_eq(&first.images()[&5], &second.images()[&5]));
    }

    #[test]
    fn image_pixels_are_one_exact_allocation_shared_with_the_snapshot() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        send_kitty_pixel(&mut emu, "a=T,i=5");

        let stored = stored_image(&emu, 5);
        // One RGBA pixel: width x height x 4 bytes, exactly.
        assert_eq!(stored.pixels.len(), 4);
        assert_eq!(
            stored.pixels.len(),
            usize::try_from(stored.width_px * stored.height_px * 4).unwrap()
        );

        let snap = emu.build_snapshot();
        let shared = &snap.images()[&5];
        assert!(
            std::ptr::eq(stored.pixels.as_ptr(), shared.pixels.as_ptr()),
            "the snapshot reads the very pixel buffer the store holds"
        );
        assert!(Arc::ptr_eq(&stored.pixels, &shared.pixels));
    }

    #[test]
    fn a_frame_edit_after_a_snapshot_does_not_change_that_snapshot() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        send_kitty_pixel(&mut emu, "a=T,i=5");
        let before = emu.build_snapshot();
        assert!(before.images()[&5].frames.is_empty());

        // Adding a frame edits the stored image.
        send_kitty_pixel(&mut emu, "a=f,i=5");
        let after = emu.build_snapshot();

        assert!(
            before.images()[&5].frames.is_empty(),
            "the earlier snapshot keeps the data it was built from"
        );
        assert_eq!(
            after.images()[&5].frames.len(),
            1,
            "the next one sees the edit"
        );
        assert!(!Arc::ptr_eq(&before.images()[&5], &after.images()[&5]));
    }

    #[test]
    fn putting_a_stored_image_does_not_replace_it() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        send_kitty_pixel(&mut emu, "a=t,i=5");
        let before = stored_image(&emu, 5);
        let animation_bytes = emu
            .internal
            .handler
            .buffer()
            .image_store()
            .animation_bytes();
        let images = emu.internal.handler.buffer().image_store().len();

        emu.handle_incoming_data(b"\x1b_Ga=p,i=5\x1b\\");

        let buffer = emu.internal.handler.buffer();
        assert_eq!(buffer.placements().len(), 1, "the put placed the image");
        assert!(
            Arc::ptr_eq(&before, buffer.image_store().get_shared(5).unwrap()),
            "a=p places the stored image without storing it again"
        );
        assert_eq!(buffer.image_store().animation_bytes(), animation_bytes);
        assert_eq!(buffer.image_store().len(), images);
    }

    // ── build_snapshot: blink detection ──────────────────────────────────────

    #[test]
    fn build_snapshot_no_blink_by_default() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"hello");
        let snap = emu.build_snapshot();
        assert!(!snap.has_blinking_text);
    }

    #[test]
    fn build_snapshot_with_blink_sgr5() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        // SGR 5 = slow blink
        emu.handle_incoming_data(b"\x1b[5mblinky\x1b[0m");
        let snap = emu.build_snapshot();
        assert!(
            snap.has_blinking_text,
            "SGR 5 should set has_blinking_text=true"
        );
    }

    // ── build_snapshot: URL detection ────────────────────────────────────────

    #[test]
    fn build_snapshot_no_urls_by_default() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"hello world");
        let snap = emu.build_snapshot();
        assert!(!snap.has_urls);
    }

    // ── build_snapshot: shell_histfile (OSC 1338) ────────────────────────────

    #[test]
    fn build_snapshot_no_shell_histfile_by_default() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"hello world");
        let snap = emu.build_snapshot();
        assert!(snap.shell_histfile.is_none());
    }

    #[test]
    fn build_snapshot_propagates_shell_histfile_from_osc_1338() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        // OSC 1338 ; HISTFILE=/home/user/.zsh_history BEL
        emu.handle_incoming_data(b"\x1b]1338;HISTFILE=/home/user/.zsh_history\x07");
        let snap = emu.build_snapshot();
        assert_eq!(
            snap.shell_histfile.as_deref(),
            Some(std::path::Path::new("/home/user/.zsh_history"))
        );
    }

    // ── get_win_size ─────────────────────────────────────────────────────────

    #[test]
    fn get_win_size_returns_headless_defaults() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let (w, h) = emu.win_size();
        // Headless defaults are 100x100
        assert!(w > 0);
        assert!(h > 0);
    }

    // ── spawn size ───────────────────────────────────────────────────────────

    /// `TerminalEmulator::new` builds its model at the size it spawns the child
    /// with, through a real PTY spawn: the first snapshot reports the spawn
    /// grid rather than the default one.  The cell size the state derives from
    /// the spawn size is covered by the `TerminalState::with_size` tests; the
    /// reply channel here belongs to the PTY writer thread, so it cannot be
    /// read back.
    #[cfg(unix)]
    #[test]
    fn new_starts_the_model_at_the_spawn_size() {
        let initial_size = FreminalTerminalSize {
            width: 132,
            height: 43,
            pixel_width: 132 * 7,
            pixel_height: 43 * 15,
        };
        let command = [
            String::from("/bin/sh"),
            String::from("-c"),
            String::from(":"),
        ];
        let term = freminal_common::term_name::TermName::default();
        let cwd = std::env::temp_dir();
        let spawn_env = PaneSpawnEnv {
            program: crate::io::PaneProgram::Command(&command),
            cwd: Some(&cwd),
            extra_env: None,
            shell_override: None,
            term_program: crate::io::TermProgramEnv::Omit,
            sudo_terminfo: crate::io::SudoTerminfo::Unchanged,
            term: &term,
        };

        let (mut emu, _pty_rx) =
            TerminalEmulator::new(&Args::default(), None, initial_size, 0, spawn_env)
                .expect("spawn a PTY child");

        assert_eq!(emu.win_size(), (132, 43));
        let snapshot = emu.build_snapshot();
        assert_eq!(
            (snapshot.term_width, snapshot.term_height),
            (132, 43),
            "the first snapshot must carry the spawn grid, not the default one"
        );
    }

    /// The child is told the size the screen has, also when one column was asked
    /// for: it reports its own window size here, with `stty`, which must be on
    /// the `PATH`.
    ///
    /// The size reaches the child twice, when the PTY is opened and in a resize
    /// queued right after. The resize is applied before `stty` runs, so a wrong
    /// size in the first alone is not seen here.
    #[cfg(unix)]
    #[test]
    fn a_terminal_asked_to_start_one_column_wide_starts_at_two() {
        let initial_size = FreminalTerminalSize {
            width: 1,
            height: 5,
            pixel_width: 8,
            pixel_height: 5 * 16,
        };
        let command = [
            String::from("/bin/sh"),
            String::from("-c"),
            String::from("stty size"),
        ];
        let term = freminal_common::term_name::TermName::default();
        let cwd = std::env::temp_dir();
        let spawn_env = PaneSpawnEnv {
            program: crate::io::PaneProgram::Command(&command),
            cwd: Some(&cwd),
            extra_env: None,
            shell_override: None,
            term_program: crate::io::TermProgramEnv::Omit,
            sudo_terminfo: crate::io::SudoTerminfo::Unchanged,
            term: &term,
        };

        let (mut emu, pty_rx) =
            TerminalEmulator::new(&Args::default(), None, initial_size, 0, spawn_env)
                .expect("spawn a PTY child");
        assert_eq!(emu.win_size(), (2, 5));

        let deadline = Instant::now() + Duration::from_secs(30);
        let mut told = Vec::new();
        while !told.contains(&b'\n') {
            let read = pty_rx.recv_deadline(deadline).expect("the child reports");
            told.extend_from_slice(&read.buf[..read.read_amount]);
        }
        assert_eq!(String::from_utf8_lossy(&told).trim(), "5 2");
    }

    #[test]
    fn a_spawn_size_keeps_its_cell_width_and_an_unknown_width() {
        let size = |width, pixel_width| {
            let size = spawn_size(FreminalTerminalSize {
                width,
                height: 5,
                pixel_width,
                pixel_height: 80,
            });
            (size.width, size.pixel_width)
        };
        assert_eq!(size(1, 8), (2, 16));
        assert_eq!(size(1, 0), (2, 0));
        assert_eq!(size(2, 16), (2, 16));
        assert_eq!(size(80, 640), (80, 640));
        assert_eq!(size(0, 0), (0, 0), "0 stands for the default width");
    }

    // ── PTY read backpressure ────────────────────────────────────────────────

    /// A held image-file request stalls a flooding child: with the consumer not
    /// receiving, the read channel stops at its bound instead of growing, and
    /// once the request is allowed the flood goes on, in order.
    #[cfg(unix)]
    #[test]
    fn a_held_image_request_leaves_a_flooding_child_at_the_read_bound() {
        use crate::io::PTY_READ_QUEUE_CAPACITY;
        use crate::terminal_handler::InputHold;
        use freminal_common::base64;
        use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentDecision};
        use freminal_common::buffer_states::window_manipulation::WindowManipulation;
        use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};
        use std::path::Path;
        use std::time::{Duration, Instant};

        const HANG_GUARD: Duration = Duration::from_secs(30);

        // Dropped, and so removed, even when an assertion fails.
        let dir = tempfile::tempdir().expect("create a temp dir");
        let image = dir.path().join("held-flood.rgba");
        std::fs::write(&image, [255, 0, 0, 255]).expect("write the pixel file");
        let apc = format!(
            "\x1b_Ga=T,t=f,f=32,s=1,v=1,i=7;{}\x1b\\",
            base64::encode(image.to_string_lossy().as_bytes())
        );
        // The request first, then a flood of numbered lines.
        let command = [
            String::from("/bin/sh"),
            String::from("-c"),
            String::from("printf '%s' \"$1\"; i=0; while :; do echo $i; i=$((i+1)); done"),
            String::from("sh"),
            apc,
        ];
        let term = freminal_common::term_name::TermName::default();
        let spawn_env = PaneSpawnEnv {
            program: crate::io::PaneProgram::Command(&command),
            cwd: Some(Path::new("/")),
            extra_env: None,
            shell_override: None,
            term_program: crate::io::TermProgramEnv::Omit,
            sudo_terminfo: crate::io::SudoTerminfo::Unchanged,
            term: &term,
        };
        let initial_size = FreminalTerminalSize {
            width: 80,
            height: 24,
            pixel_width: 0,
            pixel_height: 0,
        };
        let (mut emu, rx) =
            TerminalEmulator::new(&Args::default(), None, initial_size, 0, spawn_env)
                .expect("spawn a PTY child");
        emu.internal
            .handler
            .set_host_capabilities(HostCapabilities {
                kitty_file_transmission: KittyFileTransmission::Ask,
                ..HostCapabilities::default()
            });

        // Receive as the consumer does, until the request holds the output.
        let deadline = Instant::now() + HANG_GUARD;
        while emu.internal.handler.input_hold() != InputHold::Held {
            let read = rx.recv_deadline(deadline).expect("the request arrives");
            emu.handle_incoming_data(&read.buf[..read.read_amount]);
        }

        assert_eq!(rx.capacity(), Some(PTY_READ_QUEUE_CAPACITY));
        // Not receiving now: the flood fills the channel and stops there.
        while rx.len() < PTY_READ_QUEUE_CAPACITY {
            assert!(
                Instant::now() < deadline,
                "the flood never filled the channel"
            );
            std::thread::yield_now();
        }
        assert_eq!(rx.len(), PTY_READ_QUEUE_CAPACITY);

        // Allow it: the consumer receives again and the flood goes on.
        let mut commands = std::mem::take(&mut emu.internal.window_commands);
        commands.extend(emu.internal.handler.take_window_commands());
        let id = commands
            .into_iter()
            .find_map(|command| match command {
                WindowManipulation::RequestConsent { id, .. } => Some(id),
                _ => None,
            })
            .expect("the held request was put to the user");
        let _ = emu.receive_consent_answer(id, ConsentAnswer::Decided(ConsentDecision::Allowed));
        assert_eq!(emu.internal.handler.input_hold(), InputHold::Flowing);
        for _ in 0..2 * PTY_READ_QUEUE_CAPACITY {
            let read = rx.recv_deadline(deadline).expect("the flood goes on");
            assert!(rx.len() <= PTY_READ_QUEUE_CAPACITY);
            emu.handle_incoming_data(&read.buf[..read.read_amount]);
        }

        // The pane ends: the child is hung up once the receiver is gone.
        drop(rx);
        drop(emu);
    }

    // ── scrollback limit ─────────────────────────────────────────────────────

    #[test]
    fn new_headless_with_scrollback_limit() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(Some(10));
        // Write many lines — scrollback should be limited
        for i in 0..100 {
            let line = format!("line {i}\r\n");
            emu.handle_incoming_data(line.as_bytes());
        }
        let snap = emu.build_snapshot();
        // With limit of 10, max_scroll_offset should be limited
        assert!(
            snap.max_scroll_offset <= 10,
            "scrollback limit=10, but max_scroll_offset={}",
            snap.max_scroll_offset
        );
    }

    // ── command_blocks in TerminalSnapshot ───────────────────────────────────

    #[test]
    fn default_snapshot_has_empty_command_blocks() {
        let snap = TerminalSnapshot::empty();
        assert!(snap.command_blocks.is_empty());
    }

    #[test]
    fn build_snapshot_empty_command_blocks() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let snap = emu.build_snapshot();
        assert!(
            snap.command_blocks.is_empty(),
            "fresh emulator should have no command blocks"
        );
    }

    #[test]
    fn build_snapshot_populated_command_blocks() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        // Drive one full A → B → C → D;0 cycle via the byte-stream path.
        // All markers carry the same freminal `aid` for correlation.
        emu.handle_incoming_data(b"\x1b]133;A;aid=freminal-t1\x07");
        emu.handle_incoming_data(b"\x1b]133;B;aid=freminal-t1\x07");
        emu.handle_incoming_data(b"\x1b]133;C;aid=freminal-t1\x07");
        emu.handle_incoming_data(b"\x1b]133;D;0;aid=freminal-t1\x07");
        let snap = emu.build_snapshot();
        assert_eq!(
            snap.command_blocks.len(),
            1,
            "expected 1 command block after A→B→C→D cycle"
        );
        assert!(
            snap.command_blocks[0].end_row.is_some(),
            "end_row should be set after D marker"
        );
        assert_eq!(
            snap.command_blocks[0].exit_code,
            Some(0),
            "exit_code must be Some(0) — OscValue token must not be dropped"
        );
    }

    // ── logical row numbers in TerminalSnapshot ───────────────────────────────

    #[test]
    fn build_snapshot_row_base_is_zero_before_any_eviction() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"hello\r\n");
        let snap = emu.build_snapshot();
        assert_eq!(snap.row_base, RowNumber::ZERO);
        assert_eq!(snap.row_number_at(0), RowNumber::ZERO);
        assert_eq!(snap.retained_index_of(RowNumber::ZERO), Some(0));
    }

    #[test]
    fn build_snapshot_row_base_advances_with_eviction_and_marks_stay_attached() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(Some(10));
        // A prompt mark and block on a row that survives the later eviction.
        for i in 0..20 {
            emu.handle_incoming_data(format!("pad {i}\r\n").as_bytes());
        }
        emu.handle_incoming_data(b"\x1b]133;A;aid=freminal-t1\x07");
        emu.handle_incoming_data(b"prompt$ \r\n");
        let first = emu.build_snapshot();
        assert_eq!(first.row_base, RowNumber::ZERO);
        assert_eq!(first.prompt_rows.len(), 1);
        let mark = first.prompt_rows[0];
        let Some(index_before) = first.retained_index_of(mark) else {
            panic!("the mark must resolve before any eviction");
        };

        // Push past the scrollback limit so rows are evicted from the front,
        // stopping as soon as the first few have gone (the mark's row, well
        // below the top, must survive).
        let evicted = (0..500).find_map(|i| {
            emu.handle_incoming_data(format!("out {i}\r\n").as_bytes());
            let snap = emu.build_snapshot();
            (snap.row_base > RowNumber::ZERO).then_some(snap)
        });
        let Some(snap) = evicted else {
            panic!("500 lines at a scrollback limit of 10 must evict rows");
        };

        assert!(
            snap.row_base > RowNumber::ZERO,
            "at capacity the snapshot's row base must advance (total_rows is frozen)"
        );
        assert_eq!(
            snap.prompt_rows[0], mark,
            "the exported number is unchanged"
        );
        let Some(index_after) = snap.retained_index_of(mark) else {
            panic!("the mark's row is still retained");
        };
        assert!(index_after < index_before, "its retained index moved down");
        assert_eq!(snap.command_blocks[0].prompt_start_row, mark);
    }

    #[test]
    fn build_snapshot_evicted_mark_no_longer_resolves() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(Some(5));
        let before = emu.build_snapshot();
        let first_row = before.row_number_at(0);
        for i in 0..500 {
            emu.handle_incoming_data(format!("line {i}\r\n").as_bytes());
        }
        let snap = emu.build_snapshot();
        assert_eq!(snap.retained_index_of(first_row), None);
        assert!(snap.row_base > first_row);
    }

    // ── command-block slice reuse ───────────────────────────────────────────

    /// Drive one `A -> B -> C -> D` cycle with the given correlation id.
    fn run_cycle(emu: &mut TerminalEmulator, id: &str, code: i32) {
        for marker in ["A", "B", "C"] {
            emu.handle_incoming_data(format!("\x1b]133;{marker};aid=freminal-{id}\x07").as_bytes());
        }
        emu.handle_incoming_data(format!("\x1b]133;D;{code};aid=freminal-{id}\x07").as_bytes());
    }

    #[test]
    fn unchanged_command_blocks_reuse_the_same_arc() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        run_cycle(&mut emu, "t1", 0);
        let first = emu.build_snapshot();
        // Text changes, blocks do not: the slice must not be rebuilt.
        emu.handle_incoming_data(b"hello");
        let second = emu.build_snapshot();
        assert!(
            Arc::ptr_eq(&first.command_blocks, &second.command_blocks),
            "an unchanged block list must be shared, not re-cloned"
        );
        assert_eq!(second.command_blocks.len(), 1);
    }

    /// Where each block's directory text is stored: equal addresses are one
    /// allocation.
    fn cwd_addresses(blocks: &[CommandBlock]) -> Vec<*const u8> {
        blocks
            .iter()
            .map(|block| {
                let cwd = block.cwd.as_deref();
                cwd.expect("every block was opened with a directory reported")
                    .as_ptr()
            })
            .collect()
    }

    /// Shells report the directory before every prompt, so it is the repeated
    /// report, not only the repeated prompt, that has to reuse the text.
    #[test]
    fn blocks_and_snapshots_share_one_copy_of_the_reported_directory() {
        const BLOCKS: usize = 50;
        // `OSC 7` for odd blocks and `OSC 9 ; 9` for even ones: the same
        // directory is the same text whichever sequence names it.
        let (uri, path) = if cfg!(windows) {
            ("file:///C:/Users/x", "C:/Users/x")
        } else {
            ("file:///home/x", "/home/x")
        };
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let mut snapshots = Vec::new();
        for i in 0..BLOCKS {
            let report = if i % 2 == 0 {
                format!("\x1b]9;9;{path}\x07")
            } else {
                format!("\x1b]7;{uri}\x07")
            };
            emu.handle_incoming_data(report.as_bytes());
            run_cycle(&mut emu, &format!("t{i}"), 0);
            snapshots.push(emu.build_snapshot());
        }

        let stored = cwd_addresses(&snapshots[BLOCKS - 1].command_blocks);
        assert_eq!(stored.len(), BLOCKS);
        let shown: Vec<_> = snapshots
            .iter()
            .flat_map(|snapshot| cwd_addresses(&snapshot.command_blocks))
            .collect();
        let copies: std::collections::HashSet<_> = shown.iter().collect();
        assert_eq!(
            copies.len(),
            1,
            "{} uses of one directory hold {} copies of it",
            shown.len(),
            copies.len()
        );
    }

    /// Sharing must not rewrite history: a block keeps the directory its own
    /// prompt was drawn in.
    #[test]
    fn a_block_keeps_its_directory_when_a_later_one_is_reported() {
        let (first, second) = if cfg!(windows) {
            ("C:/a", "C:/b")
        } else {
            ("/a", "/b")
        };
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        for (id, path) in [("t1", first), ("t2", second)] {
            emu.handle_incoming_data(format!("\x1b]9;9;{path}\x07").as_bytes());
            run_cycle(&mut emu, id, 0);
        }
        let snapshot = emu.build_snapshot();
        let directories: Vec<_> = snapshot
            .command_blocks
            .iter()
            .map(|block| block.cwd.as_deref())
            .collect();
        assert_eq!(directories, [Some(first), Some(second)]);
    }

    #[test]
    fn a_new_command_block_rebuilds_the_slice() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        run_cycle(&mut emu, "t1", 0);
        let first = emu.build_snapshot();
        run_cycle(&mut emu, "t2", 0);
        let second = emu.build_snapshot();
        assert!(!Arc::ptr_eq(&first.command_blocks, &second.command_blocks));
        assert_eq!(second.command_blocks.len(), 2);
    }

    /// Every marker edits an existing block; the snapshot must show the edit,
    /// not the cached copy from before it.
    #[test]
    fn each_marker_that_edits_a_block_is_visible_in_the_next_snapshot() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"\x1b]133;A;aid=freminal-e1\x07");
        let after_a = emu.build_snapshot();
        assert!(after_a.command_blocks[0].command_start_row.is_none());

        emu.handle_incoming_data(b"\x1b]133;B;aid=freminal-e1\x07");
        let after_b = emu.build_snapshot();
        assert!(after_b.command_blocks[0].command_start_row.is_some());
        assert!(after_b.command_blocks[0].output_start_row.is_none());

        emu.handle_incoming_data(b"\x1b]133;C;aid=freminal-e1\x07");
        let after_c = emu.build_snapshot();
        assert!(after_c.command_blocks[0].output_start_row.is_some());
        assert!(after_c.command_blocks[0].end_row.is_none());

        emu.handle_incoming_data(b"\x1b]133;D;7;aid=freminal-e1\x07");
        let after_d = emu.build_snapshot();
        assert_eq!(after_d.command_blocks[0].exit_code, Some(7));
        assert!(after_d.command_blocks[0].end_row.is_some());
    }

    #[test]
    fn pruning_blocks_with_evicted_rows_is_visible_in_the_next_snapshot() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(Some(10));
        let _ = emu.set_win_size(20, 5, 8, 16);
        run_cycle(&mut emu, "old", 0);
        let before = emu.build_snapshot();
        assert_eq!(before.command_blocks.len(), 1);
        // Push the block's rows out of the 10-row scrollback.
        for _ in 0..40 {
            emu.handle_incoming_data(b"filler\r\n");
        }
        let after = emu.build_snapshot();
        assert!(after.row_base > before.row_base, "setup: rows were evicted");
        assert!(
            after.command_blocks.is_empty(),
            "the evicted block must not linger in a cached slice"
        );
    }

    #[test]
    fn clearing_the_screen_over_a_block_is_visible_in_the_next_snapshot() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        run_cycle(&mut emu, "t1", 0);
        assert_eq!(emu.build_snapshot().command_blocks.len(), 1);
        // ED 2 drops blocks anchored on the visible screen.
        emu.handle_incoming_data(b"\x1b[2J");
        assert!(emu.build_snapshot().command_blocks.is_empty());
    }

    fn program_status_of(emu: &mut TerminalEmulator) -> Arc<[ProgramStatusEntry]> {
        Arc::clone(&emu.build_snapshot().program_status)
    }

    #[test]
    fn program_status_is_empty_and_shared_before_any_report() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let first = program_status_of(&mut emu);
        let second = program_status_of(&mut emu);
        assert!(first.is_empty());
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn an_unchanged_generation_reuses_the_program_status_arc() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"\x1b]7501;state=working:app=cargo\x07");
        let first = program_status_of(&mut emu);
        // Text output changes the snapshot but not the record set.
        emu.handle_incoming_data(b"some output");
        let second = program_status_of(&mut emu);
        assert_eq!(first.len(), 1);
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn a_report_replaces_the_program_status_arc() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"\x1b]7501;state=working\x07");
        let working = program_status_of(&mut emu);

        emu.handle_incoming_data(b"\x1b]7501;state=done:title=aGk\x07");
        let done = program_status_of(&mut emu);

        assert!(!Arc::ptr_eq(&working, &done));
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].state, ReportedState::Done);
        assert_eq!(done[0].title.as_deref(), Some("hi"));
        assert!(done[0].updated > working[0].updated);
    }

    #[test]
    fn an_entry_carries_the_inherited_app() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"\x1b]7501;id=job:state=working:app=cargo\x07");
        emu.handle_incoming_data(b"\x1b]7501;id=job/test:state=working\x07");
        emu.handle_incoming_data(b"\x1b]7501;id=other:state=working\x07");

        let entries = program_status_of(&mut emu);
        let app_of = |wanted: &str| {
            entries
                .iter()
                .find(|e| e.id.as_ref().is_some_and(|id| id.as_str() == wanted))
                .and_then(|e| e.app.as_ref().map(ProgramStatusApp::as_str))
        };

        assert_eq!(app_of("job"), Some("cargo"));
        assert_eq!(app_of("job/test"), Some("cargo"), "inherited from job");
        assert_eq!(app_of("other"), None, "no ancestor with an app");
    }

    #[test]
    fn clear_and_ris_replace_the_program_status_arc() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"\x1b]7501;id=a:state=done\x07");
        emu.handle_incoming_data(b"\x1b]7501;id=b:state=done\x07");
        let both = program_status_of(&mut emu);
        assert_eq!(both.len(), 2);

        emu.handle_incoming_data(b"\x1b]7501;id=a:state=clear\x07");
        let one = program_status_of(&mut emu);
        assert!(!Arc::ptr_eq(&both, &one));
        assert_eq!(one.len(), 1);

        emu.handle_incoming_data(b"\x1bc");
        let none = program_status_of(&mut emu);
        assert!(!Arc::ptr_eq(&one, &none));
        assert!(none.is_empty());
    }

    #[test]
    fn a_prompt_start_removing_nothing_keeps_the_program_status_arc() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"\x1b]7501;id=d:state=done\x07");
        let before = program_status_of(&mut emu);

        emu.handle_incoming_data(b"\x1b]133;A\x07");
        let after_idle_prompt = program_status_of(&mut emu);
        assert!(Arc::ptr_eq(&before, &after_idle_prompt));

        emu.handle_incoming_data(b"\x1b]7501;id=w:state=working\x07");
        let with_working = program_status_of(&mut emu);
        emu.handle_incoming_data(b"\x1b]133;A\x07");
        let after_prompt = program_status_of(&mut emu);
        assert!(!Arc::ptr_eq(&with_working, &after_prompt));
        assert_eq!(after_prompt.len(), 1, "only the done record survives");
    }

    #[test]
    fn build_snapshot_command_blocks_ordering() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        // Drive 3 full A → B → C → D cycles with a distinct `aid` per cycle so
        // that `aid`-based correlation and block ordering are verified together.
        for code in [0u8, 1, 2] {
            let id = format!("cycle-{code}");
            let seq_a = format!("\x1b]133;A;aid=freminal-{id}\x07");
            let seq_b = format!("\x1b]133;B;aid=freminal-{id}\x07");
            let seq_c = format!("\x1b]133;C;aid=freminal-{id}\x07");
            let seq_d = format!("\x1b]133;D;{code};aid=freminal-{id}\x07");
            emu.handle_incoming_data(seq_a.as_bytes());
            emu.handle_incoming_data(seq_b.as_bytes());
            emu.handle_incoming_data(seq_c.as_bytes());
            emu.handle_incoming_data(seq_d.as_bytes());
        }
        let snap = emu.build_snapshot();
        assert_eq!(
            snap.command_blocks.len(),
            3,
            "expected 3 command blocks after 3 A→B→C→D cycles"
        );
        assert!(
            snap.command_blocks[0].id < snap.command_blocks[1].id,
            "command block IDs must be strictly increasing (oldest first)"
        );
        assert!(
            snap.command_blocks[1].id < snap.command_blocks[2].id,
            "command block IDs must be strictly increasing (oldest first)"
        );
        assert_eq!(
            snap.command_blocks[0].exit_code,
            Some(0),
            "first block exit_code must be Some(0)"
        );
        assert_eq!(
            snap.command_blocks[1].exit_code,
            Some(1),
            "second block exit_code must be Some(1)"
        );
        assert_eq!(
            snap.command_blocks[2].exit_code,
            Some(2),
            "third block exit_code must be Some(2)"
        );
    }

    #[test]
    fn build_snapshot_command_block_preserves_exit_code_127() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        // OSC 133 D;127 must round-trip the exit code through the byte-stream
        // OSC parser (regression guard: the exit code must not be lost).
        emu.handle_incoming_data(b"\x1b]133;A;aid=freminal-t1\x07");
        emu.handle_incoming_data(b"\x1b]133;D;127;aid=freminal-t1\x07");
        let snap = emu.build_snapshot();
        assert_eq!(snap.command_blocks.len(), 1);
        assert_eq!(snap.command_blocks[0].exit_code, Some(127));
        assert_eq!(
            snap.command_blocks[0].status(),
            freminal_common::buffer_states::command_block::CommandStatus::Failure(127),
        );
    }

    #[test]
    fn foreign_osc_133_markers_with_an_aid_drive_a_command_block() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        // WezTerm-style: A;cl=m;aid=12345, D;0;aid=12345, no freminal marker.
        emu.handle_incoming_data(b"\x1b]133;A;cl=m;aid=12345\x07");
        emu.handle_incoming_data(b"\x1b]133;D;0;aid=12345\x07");
        let snap = emu.build_snapshot();
        assert_eq!(snap.command_blocks.len(), 1);
        assert_eq!(snap.command_blocks[0].exit_code, Some(0));
    }

    #[test]
    fn plain_osc_133_markers_without_an_aid_drive_a_command_block() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        // Plain markers: no `aid`, no freminal tag.
        emu.handle_incoming_data(b"\x1b]133;A\x07");
        emu.handle_incoming_data(b"\x1b]133;D;0\x07");
        let snap = emu.build_snapshot();
        assert_eq!(snap.command_blocks.len(), 1);
        assert_eq!(snap.command_blocks[0].exit_code, Some(0));
    }

    /// A grapheme of 15 or 16 bytes is a `Cluster` cell; the snapshot carries
    /// a view that resolves it, on the dirty and the clean path alike, and an
    /// older snapshot's view never sees entries added after it was taken.
    #[test]
    fn build_snapshot_view_resolves_cluster_cells() {
        use freminal_common::buffer_states::{cluster_table::ClusterLookup, tchar::TChar};

        let first = "a\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}";
        let second = "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}";
        assert_eq!(first.len(), 15);
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(format!("x{first}y").as_bytes());

        let snap = emu.build_snapshot();
        let ids: Vec<_> = snap
            .visible_chars
            .iter()
            .filter_map(|c| match c {
                TChar::Cluster(id) => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(ids.len(), 1, "one Cluster cell in the window");
        assert_eq!(snap.clusters.cluster_str(ids[0]), Some(first));

        // Nothing changed: the clean path reuses the chars and still resolves.
        let idle = emu.build_snapshot();
        assert!(Arc::ptr_eq(&snap.visible_chars, &idle.visible_chars));
        assert_eq!(idle.clusters.cluster_str(ids[0]), Some(first));

        // A later cluster is not visible through the older snapshot's view.
        emu.handle_incoming_data(format!("\r\n{second}").as_bytes());
        let later = emu.build_snapshot();
        let new_id = later
            .visible_chars
            .iter()
            .find_map(|c| match c {
                TChar::Cluster(id) if *id != ids[0] => Some(*id),
                _ => None,
            })
            .expect("the second cluster is in the window");
        assert_eq!(later.clusters.cluster_str(new_id), Some(second));
        assert_eq!(later.clusters.cluster_str(ids[0]), Some(first));
        assert_eq!(snap.clusters.cluster_str(new_id), None);
    }

    /// RIS clears the screen but not the cluster table: a cluster written
    /// afterwards gets a new id, so no id from before the reset can alias it,
    /// and a snapshot taken before the reset keeps resolving its own cells.
    #[test]
    fn ris_does_not_let_a_new_cluster_alias_an_old_id() {
        use freminal_common::buffer_states::{cluster_table::ClusterLookup, tchar::TChar};

        let before = "a\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}";
        let after = "o\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}";
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(before.as_bytes());
        let old = emu.build_snapshot();
        let old_id = old
            .visible_chars
            .iter()
            .find_map(|c| match c {
                TChar::Cluster(id) => Some(*id),
                _ => None,
            })
            .expect("a Cluster cell before RIS");

        emu.handle_incoming_data(b"\x1bc");
        emu.handle_incoming_data(after.as_bytes());
        let new = emu.build_snapshot();
        let new_id = new
            .visible_chars
            .iter()
            .find_map(|c| match c {
                TChar::Cluster(id) => Some(*id),
                _ => None,
            })
            .expect("a Cluster cell after RIS");

        assert_ne!(old_id, new_id);
        assert_eq!(new.clusters.cluster_str(new_id), Some(after));
        assert_eq!(new.clusters.cluster_str(old_id), Some(before));
        assert_eq!(old.clusters.cluster_str(old_id), Some(before));
    }

    /// A snapshot taken before a reclaim keeps resolving its cell to the
    /// text it showed, even though the entry was freed and its slot reused;
    /// the snapshot taken after resolves the new text, under a different id.
    #[test]
    fn a_snapshot_held_across_a_reclaim_keeps_its_text() {
        use freminal_common::buffer_states::{cluster_table::ClusterLookup, tchar::TChar};

        let first = "a\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}";
        let second = "o\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}";
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let cluster_id = |snap: &TerminalSnapshot| {
            snap.visible_chars
                .iter()
                .find_map(|c| match c {
                    TChar::Cluster(id) => Some(*id),
                    _ => None,
                })
                .expect("a Cluster cell in the window")
        };

        emu.handle_incoming_data(first.as_bytes());
        let held = emu.build_snapshot();
        let held_id = cluster_id(&held);

        // Erase the cell and draw an ASCII character, so neither the grid nor
        // REP's character holds the cluster, then sweep.
        emu.handle_incoming_data(b"\x1b[H\x1b[2Kx");
        let outcome = emu.internal.handler.reclaim_clusters();
        assert_eq!(outcome.freed, 1);

        emu.handle_incoming_data(format!("\x1b[H{second}").as_bytes());
        let later = emu.build_snapshot();
        let later_id = cluster_id(&later);

        assert_eq!(held_id.index(), later_id.index(), "the slot is reused");
        assert_ne!(held_id.raw(), later_id.raw(), "the id is not reissued");
        assert_eq!(held.clusters.cluster_str(held_id), Some(first));
        assert_eq!(later.clusters.cluster_str(later_id), Some(second));
        assert_eq!(later.clusters.cluster_str(held_id), None);
    }

    // ── Unicode placeholder runs ─────────────────────────────────────────────

    /// A headless emulator with image 42 transmitted (not displayed), and a
    /// virtual placement of it 2 columns by 1 row registered.
    fn emulator_with_virtual_placement() -> (
        TerminalEmulator,
        crossbeam_channel::Receiver<freminal_common::pty_write::PtyWrite>,
    ) {
        let (mut emu, rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(20, 5, 8, 16);
        emu.handle_incoming_data(b"\x1b_Ga=t,f=24,s=1,v=1,i=42,q=2;AAAA\x1b\\");
        let _ = emu
            .internal
            .handler
            .buffer_mut()
            .register_virtual_placement(
                freminal_buffer::placement_store::PlacementKey {
                    image_id: 42,
                    placement_id: 0,
                },
                freminal_buffer::placement_store::PlacementSize {
                    cols: 2,
                    rows: 1,
                    mode: freminal_buffer::image_store::ImageSizeMode::ExplicitCells,
                },
                0,
            );
        (emu, rx)
    }

    /// Write one placeholder cell of image 42 at `(row, col)`, with `marks`
    /// after the placeholder character, straight into the buffer as text.
    fn put_placeholder(emu: &mut TerminalEmulator, (row, col): (usize, usize), marks: &str) {
        use freminal_common::buffer_states::{
            cell_width::CellWidth, unicode_cells::Cluster as TextCluster,
        };
        let buffer = emu.internal.handler.buffer_mut();
        buffer.set_cursor_pos(Some(col), Some(row));
        let mut tag = FormatTag::default();
        tag.colors.color = freminal_common::colors::TerminalColor::PaletteIndex(42);
        buffer.set_format(tag);
        let text = format!("\u{10EEEE}{marks}");
        let text = TChar::from_cluster(&text, buffer.clusters_mut());
        buffer.insert_clusters(&[TextCluster {
            text,
            width: CellWidth::Single,
        }]);
    }

    #[test]
    fn snapshot_carries_placeholder_runs_and_their_image() {
        let (mut emu, _rx) = emulator_with_virtual_placement();
        put_placeholder(&mut emu, (1, 3), "\u{0305}");
        put_placeholder(&mut emu, (1, 4), "");

        let snap = emu.build_snapshot();

        assert_eq!(snap.image_placeholder_runs().len(), 1);
        let run = snap.image_placeholder_runs()[0];
        assert_eq!(
            (
                run.image_id,
                run.origin_col,
                run.len,
                run.tile_row,
                run.tile_col
            ),
            (42, 3, 2, 0, 0)
        );
        assert_eq!(run.virtual_size, (2, 1));
        assert!(
            snap.images().contains_key(&42),
            "the image a run names is in the snapshot's image map"
        );
    }

    #[test]
    fn snapshot_placeholder_runs_are_shared_until_the_text_changes() {
        let (mut emu, _rx) = emulator_with_virtual_placement();
        put_placeholder(&mut emu, (1, 3), "\u{0305}");
        put_placeholder(&mut emu, (1, 4), "");
        let first = emu.build_snapshot();
        let second = emu.build_snapshot();
        assert!(
            Arc::ptr_eq(
                first.image_placeholder_runs.as_ref().expect("has runs"),
                second.image_placeholder_runs.as_ref().expect("has runs"),
            ),
            "an idle terminal hands out the same runs"
        );

        // Only the text changes: the placement store does not move.
        let generation = emu.internal.handler.buffer().placements().generation();
        emu.handle_incoming_data(b"\x1b[2;5Hx");
        assert_eq!(
            emu.internal.handler.buffer().placements().generation(),
            generation,
            "plain text leaves the placement store alone"
        );
        let third = emu.build_snapshot();

        assert_eq!(
            third
                .image_placeholder_runs()
                .iter()
                .map(|r| r.len)
                .collect::<Vec<_>>(),
            vec![1],
            "the run shrank with the text, so the cache did not serve a stale list"
        );
        assert!(!Arc::ptr_eq(
            second.image_placeholder_runs.as_ref().expect("has runs"),
            third.image_placeholder_runs.as_ref().expect("has runs"),
        ));
    }

    #[test]
    fn snapshot_without_virtual_placements_has_no_runs() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"plain");
        assert!(emu.build_snapshot().image_placeholder_runs.is_none());
    }

    // ── Extra cursors ──────────────────────────────────────────────────────────

    /// One block extra cursor on screen row 2, column 3 (1-based).
    const EXTRA_BLOCK_AT_2_3: &[u8] = b"\x1b[>1;2:2:3 q";

    fn extra_runs(snap: &TerminalSnapshot) -> Vec<(usize, usize, usize)> {
        snap.extra_cursors
            .runs
            .iter()
            .map(|r| (r.row, r.left, r.right))
            .collect()
    }

    #[test]
    fn extra_cursors_arc_is_reused_until_they_change() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(EXTRA_BLOCK_AT_2_3);
        let first = emu.build_snapshot();
        let second = emu.build_snapshot();
        assert_eq!(extra_runs(&first), vec![(1, 2, 2)]);
        assert!(Arc::ptr_eq(&first.extra_cursors, &second.extra_cursors));

        // Plain text does not touch the extras.
        emu.handle_incoming_data(b"hello");
        let after_text = emu.build_snapshot();
        assert!(Arc::ptr_eq(&first.extra_cursors, &after_text.extra_cursors));

        emu.handle_incoming_data(b"\x1b[>1;2:3:4 q");
        let third = emu.build_snapshot();
        assert!(!Arc::ptr_eq(&second.extra_cursors, &third.extra_cursors));
        assert_eq!(extra_runs(&third), vec![(1, 2, 2), (2, 3, 3)]);
    }

    #[test]
    fn dectcem_off_hides_the_main_cursor_but_not_the_extras() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(EXTRA_BLOCK_AT_2_3);
        emu.handle_incoming_data(b"\x1b[?25l");
        let snap = emu.build_snapshot();
        assert!(!snap.show_cursor);
        assert_eq!(extra_runs(&snap), vec![(1, 2, 2)]);
    }

    #[test]
    fn scrolled_back_snapshot_carries_no_extras_and_they_return_at_the_bottom() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(20, 5, 8, 16);
        for _ in 0..30 {
            emu.handle_incoming_data(b"filler\r\n");
        }
        emu.handle_incoming_data(EXTRA_BLOCK_AT_2_3);
        let live = emu.build_snapshot();
        assert_eq!(extra_runs(&live), vec![(1, 2, 2)]);

        emu.set_requested_scroll_offset(3);
        let back = emu.build_snapshot();
        assert_eq!(back.scroll_offset, 3, "setup: the view is scrolled back");
        assert!(back.extra_cursors.is_empty());
        assert!(!Arc::ptr_eq(&live.extra_cursors, &back.extra_cursors));

        emu.reset_scroll_offset();
        let again = emu.build_snapshot();
        assert_eq!(again.scroll_offset, 0);
        assert_eq!(extra_runs(&again), vec![(1, 2, 2)]);
    }

    #[test]
    fn indexed_extra_cursor_colour_follows_an_osc_4_change() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(EXTRA_BLOCK_AT_2_3);
        emu.handle_incoming_data(b"\x1b[>40;5:1 q");
        let before = emu.build_snapshot();
        let (r, g, b) = before.resolved_colors.palette[1];
        assert_eq!(
            before.extra_cursors.cursor,
            ResolvedExtraCursorColor::Rgb(r, g, b)
        );

        emu.handle_incoming_data(b"\x1b]4;1;rgb:12/34/56\x07");
        let after = emu.build_snapshot();
        assert_eq!(
            after.extra_cursors.cursor,
            ResolvedExtraCursorColor::Rgb(0x12, 0x34, 0x56)
        );
        assert!(!Arc::ptr_eq(&before.extra_cursors, &after.extra_cursors));
        assert_eq!(extra_runs(&before), extra_runs(&after));
    }

    #[test]
    fn extra_cursor_colour_kinds_resolve_to_their_variants() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(EXTRA_BLOCK_AT_2_3);
        let unset = emu.build_snapshot();
        assert_eq!(unset.extra_cursors.cursor, ResolvedExtraCursorColor::Unset);
        assert_eq!(unset.extra_cursors.text, ResolvedExtraCursorColor::Unset);

        emu.handle_incoming_data(b"\x1b[>40;1 q");
        assert_eq!(
            emu.build_snapshot().extra_cursors.cursor,
            ResolvedExtraCursorColor::Special
        );

        emu.handle_incoming_data(b"\x1b[>40;2:0:0:1 q");
        assert_eq!(
            emu.build_snapshot().extra_cursors.cursor,
            ResolvedExtraCursorColor::Rgb(0, 0, 1)
        );
    }
}
