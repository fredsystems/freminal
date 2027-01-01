// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `ViewState` — GUI-local terminal view state.
//!
//! This struct holds all state that is owned exclusively by the GUI render
//! loop and has no business being inside the `TerminalEmulator` or `Buffer`.
//! It is never shared with the PTY thread.
//!
//! See the `freminal-architecture` skill for the lock-free architecture
//! invariants this struct exists to satisfy.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use conv2::ConvUtil;
use egui;
use freminal_common::buffer_states::{
    buffer_type::BufferType, command_block::CommandBlockId, row_number::RowNumber, tchar::TChar,
};
use freminal_terminal_emulator::{
    AnimationControl, AnimationRunMode, InlineImage, ReflowEntry, ReflowGeneration, ReflowRemap,
    UnitText,
    io::{SearchCorpus, SelectionShape, SelectionUnitKind, UnitRequestId},
    snapshot::{BufferExtent, ImageKey, OutputGeneration, TerminalSnapshot, WindowRows},
};
use freminal_windowing::{RepaintProxy, WindowId};
use tracing::{debug, warn};

use super::mouse::ImmediateMouseReportState;
use super::panes::PaneId;
use super::panes::copy_request::CopyTracker;
use super::panes::reflow_anchors::merged_within_budget;
use super::search_engine::{
    CaseMatching, MatchSpan, MatchTotal, QueryError, QuerySyntax, SearchResults, SearchedRows,
};
use super::search_worker::{
    SearchAnswer, SearchWorker, SpliceHistory, WindowWake, WorkerMessage, WorkerSlot, carry_span,
};
use super::select_list::ListState;
use super::window_overlay::PaneSurface;

/// Duration of one text-blink tick (~167 ms).
///
/// At this rate the 6-tick cycle completes in ~1 000 ms:
///   - Slow blink: visible on ticks 0-2 (501 ms), hidden on ticks 3-5 (501 ms) ≈ 1 Hz.
///   - Fast blink: visible on even ticks (0,2,4), hidden on odd ticks (1,3,5) ≈ 3 Hz.
pub const TEXT_BLINK_TICK_DURATION: Duration = Duration::from_millis(167);

/// Maximum elapsed time between two primary clicks to count as a multi-click.
///
/// If the second click arrives within this window AND within
/// [`DOUBLE_CLICK_MAX_CELL_DISTANCE`] of the first, the `click_count` is
/// incremented rather than reset to 1.
pub(crate) const DOUBLE_CLICK_TIMEOUT: Duration = Duration::from_millis(400);

/// Maximum per-axis distance (in terminal cells) between consecutive clicks
/// for them to be considered part of the same multi-click sequence.
pub(crate) const DOUBLE_CLICK_MAX_CELL_DISTANCE: usize = 1;

/// A terminal cell coordinate (column, row), both 0-indexed.
///
/// `row` is a **retained buffer index** of one particular snapshot: row `0`
/// is that snapshot's oldest retained row, so the same text has a different
/// `row` after the buffer evicts rows from the front. That makes it the right
/// space for per-frame row math (hit-testing, rendering, window offsets) and
/// the wrong one to *store*. Anything that must outlive a frame holds a
/// [`LogicalCell`] instead and converts at the seam with [`LogicalCell::at`]
/// and [`LogicalCell::resolve`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellCoord {
    pub col: usize,
    pub row: usize,
}

/// A terminal cell addressed by a stable logical [`RowNumber`].
///
/// A row's number never changes while the row lives, so a stored
/// `LogicalCell` -- a selection endpoint, the last click, the context-menu
/// cell -- stays attached to its text when scrollback rows are evicted from
/// the front. Unlike a [`CellCoord`] it needs no rewriting on eviction and
/// cannot silently drift onto different text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogicalCell {
    pub col: usize,
    pub row: RowNumber,
}

/// Where a [`LogicalCell`]'s row stands relative to a snapshot's buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowResidency {
    /// The row is retained: it has a buffer index in the snapshot.
    Retained,
    /// The row has been evicted from the front of the same screen's buffer.
    Evicted,
    /// The row is in the same screen's namespace but lies past the last row
    /// the buffer has created so far.
    ///
    /// This is a normal state, not an error: a young terminal has fewer rows
    /// than its window is tall, so the cell grid reaches below the last
    /// retained row. A cell there (Select All's last cell, a drag below the
    /// text) stays attached to its row *number*, resolves clamped to the last
    /// retained row, and becomes exact if the buffer later grows to include it.
    PastEnd,
    /// The row cannot exist in this snapshot's buffer: it is numbered in the
    /// other screen's namespace.
    Foreign,
}

impl LogicalCell {
    /// The logical cell at retained-index coordinate `cell` of `snap`.
    #[must_use]
    pub fn at(snap: &TerminalSnapshot, cell: CellCoord) -> Self {
        Self {
            col: cell.col,
            row: snap.row_number_at(cell.row),
        }
    }

    /// This cell's retained-index coordinate in `snap`.
    ///
    /// A [`RowResidency::PastEnd`] row resolves **clamped** to the last
    /// retained row (keeping its column); the buffer has no row there yet, but
    /// the cell is not wrong, merely ahead of the buffer. `None` if the row is
    /// evicted, in the other screen's namespace, or the buffer has no rows.
    #[must_use]
    pub fn resolve(self, snap: &TerminalSnapshot) -> Option<CellCoord> {
        match self.residency(snap) {
            RowResidency::Retained => snap
                .retained_index_of(self.row)
                .map(|row| CellCoord { col: self.col, row }),
            RowResidency::PastEnd => snap
                .total_rows
                .checked_sub(1)
                .map(|row| CellCoord { col: self.col, row }),
            RowResidency::Evicted | RowResidency::Foreign => None,
        }
    }

    /// Classify this cell's row against `snap`'s buffer.
    #[must_use]
    pub fn residency(self, snap: &TerminalSnapshot) -> RowResidency {
        if snap.retained_index_of(self.row).is_some() {
            RowResidency::Retained
        } else if self.row.is_alternate() != snap.row_base.is_alternate() {
            RowResidency::Foreign
        } else if self.row < snap.row_base {
            RowResidency::Evicted
        } else {
            RowResidency::PastEnd
        }
    }

    /// How many rows apart `self` and `other` are, or `None` if they are in
    /// different row namespaces (no meaningful distance).
    #[must_use]
    pub fn row_distance(self, other: Self) -> Option<usize> {
        self.row
            .rows_after(other.row)
            .or_else(|| other.row.rows_after(self.row))
    }
}

/// Ephemeral, GUI-side wall-clock playback cursor for one animated image.
///
/// This is NOT in the snapshot and NOT shared with the PTY thread — it is the
/// GUI's view of "which frame of this animation is showing right now", advanced
/// by elapsed wall-clock time against the frames' gaps. The frame DATA and the
/// declared `AnimationControl` come from the snapshot; this tracks only the
/// live playback position.
#[derive(Debug, Clone, Copy)]
struct ImageAnimationClock {
    /// Currently-displayed frame, 1-based (1 = root).
    current_frame: u32,
    /// When the current frame started displaying.
    frame_started: Instant,
    /// Completed loops so far (for finite `loop_count`).
    loops_done: u32,
    /// The seek generation last applied (see `AnimationControl::seek`).
    seen_seek: u32,
    /// The loop-reset generation last applied.
    seen_loop_reset: u32,
    /// The frame-deletion generation last applied.
    seen_deletion: u32,
}

/// The frame playback moves to next, and whether it got there by passing the
/// end of the animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameStep {
    /// A later frame, in the same pass through the animation.
    Forward(u32),
    /// An earlier (or the same) frame, after wrapping past the last one: a
    /// completed loop.
    Wrapped(u32),
}

/// What one playback step did to a running animation's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaybackOutcome {
    /// The current frame's gap has not elapsed yet; this much of it is left.
    Waiting(Duration),
    /// The clock moved to another frame.
    Advanced,
    /// The animation is at its end (loading, loops spent) or has no frame
    /// with a gap to move to; it stays where it is and schedules nothing.
    Holding,
}

impl ImageAnimationClock {
    /// A clock for an animation seen for the first time: on the root frame,
    /// having applied none of the control's one-shot events yet.
    const fn new(now: Instant) -> Self {
        Self {
            current_frame: 1,
            frame_started: now,
            loops_done: 0,
            seen_seek: 0,
            seen_loop_reset: 0,
            seen_deletion: 0,
        }
    }

    /// Apply the control's one-shot events this clock has not seen yet, then
    /// keep the clock inside the frame count. Returns whether the displayed
    /// frame number changed.
    ///
    /// Every deletion the clock has not seen is applied, oldest first, each
    /// renumbering the frame the way the stored frames were renumbered; the
    /// result is the same as if the clock had been told of them one at a
    /// time. A seek that arrives with them is applied at its place among
    /// them (each deletion records the seek generation it followed), because
    /// the seek names a frame in the numbering of its own time. A clock too
    /// far behind to replay the deletions starts over from the root frame.
    fn apply_control_events(
        &mut self,
        control: &AnimationControl,
        frame_count: u32,
        now: Instant,
    ) -> bool {
        // The common tick has nothing new to apply: skip the event replay
        // (and the deletion history it would assemble) entirely.
        if !self.has_unseen_events(control) {
            return self.clamp_to_frames(frame_count, now);
        }

        let mut moved = false;

        if control.loop_reset_generation != self.seen_loop_reset {
            self.seen_loop_reset = control.loop_reset_generation;
            self.loops_done = 0;
        }

        let seek_new = control.seek.generation != self.seen_seek;

        if let Some(pending) = control.pending_deletions(self.seen_deletion) {
            let deletions = pending.as_slice();
            // The deletions issued before the seek come first; the ones
            // after it (which recorded its generation) come after.
            let before_seek = if seek_new {
                deletions
                    .iter()
                    .take_while(|deletion| deletion.seek_generation != control.seek.generation)
                    .count()
            } else {
                deletions.len()
            };
            // The frame count at each step: `frame_count` once all of them
            // are applied, one more for each that is still to come.
            let mut count_now =
                frame_count.saturating_add(deletions.len().value_as::<u32>().unwrap_or(u32::MAX));
            for step in 0..=deletions.len() {
                if seek_new && step == before_seek {
                    moved |= self.apply_seek(control, count_now, now);
                }
                if let Some(deletion) = deletions.get(step) {
                    count_now = count_now.saturating_sub(1);
                    let renumbered = deletion.renumber(self.current_frame, count_now);
                    moved |= self.apply_deletion(deletion.frame, renumbered, now);
                }
            }
        } else {
            // Too many deletions to replay: back to the root frame. A seek
            // issued after the newest deletion is still in the current
            // numbering and is honoured; an earlier one cannot be placed.
            moved |= self.restart_from_root(now);
            if seek_new && control.deletion.seek_generation != control.seek.generation {
                moved |= self.apply_seek(control, frame_count, now);
            } else {
                self.seen_seek = control.seek.generation;
            }
        }
        self.seen_deletion = control.deletion.generation;

        moved | self.clamp_to_frames(frame_count, now)
    }

    /// Whether any of the control's one-shot generations differs from the
    /// one this clock last applied. Three integer comparisons, so the tick can
    /// decide the common "nothing happened" case without touching the
    /// deletion history.
    const fn has_unseen_events(&self, control: &AnimationControl) -> bool {
        control.loop_reset_generation != self.seen_loop_reset
            || control.seek.generation != self.seen_seek
            || control.deletion.generation != self.seen_deletion
    }

    /// Whatever the events did, the clock never names a frame that does not
    /// exist (a stopped animation would otherwise select it). Returns whether
    /// the displayed frame changed.
    fn clamp_to_frames(&mut self, frame_count: u32, now: Instant) -> bool {
        let clamped = self.current_frame.clamp(1, frame_count.max(1));
        if clamped == self.current_frame {
            false
        } else {
            self.current_frame = clamped;
            self.frame_started = now;
            true
        }
    }

    /// Take at most one playback step if the current frame's gap has elapsed.
    ///
    /// A gapless current frame (a seek onto one, or the root of a fresh clock)
    /// is due at once. The step goes to the next frame with a gap; passing the
    /// last frame is a completed loop, which `RunLoading` and a spent finite
    /// `loop_count` refuse. The timer then carries the old frame's gap
    /// forward, so the cadence does not drift, unless the clock is already a
    /// whole gap behind: there is no catch-up, so it starts over from `now`.
    ///
    /// `gap` is the gap of the clock's current frame, which the caller has
    /// already looked up; nothing is scanned unless that gap has elapsed.
    fn advance(
        &mut self,
        img: &InlineImage,
        control: &AnimationControl,
        frame_count: u32,
        gap: Duration,
        now: Instant,
    ) -> PlaybackOutcome {
        let elapsed = now.saturating_duration_since(self.frame_started);
        if elapsed < gap {
            return PlaybackOutcome::Waiting(gap.saturating_sub(elapsed));
        }

        let target = match next_gapful_frame(img, self.current_frame, frame_count) {
            Some(FrameStep::Forward(frame)) => frame,
            Some(FrameStep::Wrapped(frame)) => {
                let loops_spent =
                    control.loop_count >= 2 && self.loops_done >= control.loop_count - 1;
                if matches!(control.run_mode, AnimationRunMode::RunLoading) || loops_spent {
                    return PlaybackOutcome::Holding;
                }
                self.loops_done = self.loops_done.saturating_add(1);
                frame
            }
            None => return PlaybackOutcome::Holding,
        };

        let carried = self.frame_started.checked_add(gap).unwrap_or(now);
        let behind = now.saturating_duration_since(carried) >= frame_gap(img, target);
        self.frame_started = if gap.is_zero() || behind {
            now
        } else {
            carried
        };
        self.current_frame = target;
        PlaybackOutcome::Advanced
    }

    /// Show the sought frame, once, if it exists and is not already showing.
    const fn apply_seek(&mut self, control: &AnimationControl, limit: u32, now: Instant) -> bool {
        self.seen_seek = control.seek.generation;
        let target = control.seek.frame;
        if target >= 1 && target <= limit && target != self.current_frame {
            self.current_frame = target;
            self.frame_started = now;
            true
        } else {
            false
        }
    }

    /// Move the displayed frame to `renumbered`, its number after frame
    /// `deleted` was removed, the way the stored frames were renumbered. The
    /// timer restarts only if the frame on screen is the one that went (a
    /// different picture takes its place); a frame that merely moved down
    /// keeps its place in its gap.
    const fn apply_deletion(&mut self, deleted: u32, renumbered: u32, now: Instant) -> bool {
        let was = self.current_frame;
        let replaced = was == deleted;
        if replaced {
            self.frame_started = now;
        }
        self.current_frame = renumbered;
        replaced || renumbered != was
    }

    /// Show the root frame with a fresh gap, for a clock that lost track of
    /// the deletions it missed. Returns whether the displayed frame changed.
    const fn restart_from_root(&mut self, now: Instant) -> bool {
        let moved = self.current_frame != 1;
        self.current_frame = 1;
        self.frame_started = now;
        moved
    }
}

/// Result of one [`ViewState::tick_image_animations`] call.
pub struct ImageAnimationTick {
    /// Ids (on the screen the tick ran for) of the images whose displayed
    /// frame changed this tick.
    pub changed: Vec<u64>,
    /// Shortest time until some running animation is due to advance again,
    /// if any animation is currently running. `None` = nothing to schedule.
    pub next_due: Option<Duration>,
}

/// The unit (a word or a line) a double or triple click selected, in reading
/// order (`start` is not after `end`).
///
/// A drag that follows the click keeps this unit whole and extends the
/// selection from whichever edge is on the far side of the pointer, so
/// dragging back across it restores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionUnit {
    /// The unit's first cell.
    pub start: LogicalCell,
    /// The unit's last cell.
    pub end: LogicalCell,
    /// Whether the unit holds text. A unit that does stays selected on
    /// release even when it is one cell; one that does not collapses, as an
    /// empty click does.
    pub text: UnitText,
}

/// Which side of the clicked unit a drag's moving edge is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitSide {
    /// The pointer is above (before) the unit.
    Before,
    /// The pointer is below (after) the unit.
    After,
}

/// A request for the whole unit (a word or a line) a double or triple click
/// selected, sent because the unit reaches past the snapshot window, and not
/// yet answered.
///
/// It lives on the [`SelectionState`] it would widen, so every path that
/// drops or replaces the selection drops the request, and an answer to a
/// request that is no longer pending is ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingUnit {
    /// The id the answer in a snapshot must carry.
    pub request: UnitRequestId,
}

/// Where the widening of a drag's moving edge stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeState {
    /// Asked for; the answer must carry this id.
    Pending(UnitRequestId),
    /// Answered: the edge's cell, in the reflow generation of the
    /// [`EdgeWidening`] that holds it.
    Resolved(LogicalCell),
    /// Answered that nothing is there (the unit's rows are gone), or with
    /// cells a reflow dropped. The edge keeps what the window shows, and a
    /// move over the same unit does not ask again.
    Failed,
}

/// The widening of a drag's moving edge over a unit (a line or a word) that
/// reaches past the snapshot window, kept for the unit it was asked for.
///
/// It is independent of [`PendingUnit`]: the clicked unit and the unit under
/// the pointer are different questions, each with its own answer. A move that
/// stays on the same unit and side asks nothing new and keeps a resolved edge,
/// so the edge neither floods the PTY thread with requests nor snaps back to
/// the part of the unit inside the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EdgeWidening {
    /// The cell that names the unit the edge was asked for: the first cell
    /// of the unit's part inside the window for [`UnitSide::Before`], its last
    /// cell for [`UnitSide::After`]. Every row of one unit has the same key.
    pub key: LogicalCell,
    /// Whether a line or a word was asked for.
    pub kind: SelectionUnitKind,
    /// Which side of the clicked unit the edge is on.
    pub side: UnitSide,
    /// The reflow generation `key` and a resolved edge are numbered in. After
    /// a reflow the row names other text, so a new request is made.
    pub reflow: ReflowGeneration,
    /// Whether the answer is still awaited.
    pub state: EdgeState,
}

/// Tracks an in-progress or completed text selection.
///
/// Selection is defined by an *anchor* (where the mouse was pressed) and an
/// *end* (where the mouse currently is or was released).  The anchor stays
/// fixed; the end moves with the pointer.
///
/// The selection is "active" when a drag is in progress (`is_selecting`), and
/// "present" ([`Self::has_selection`]) when anchor != end, or when anchor ==
/// end on a double or triple click's unit that holds text (a one-letter word,
/// a lone delimiter, a line of one character). A plain click on one cell, or a
/// unit of blanks, is not a selection.
///
/// Endpoints are [`LogicalCell`]s (stable row numbers), so a selection stays
/// attached to its text while scrollback rows are evicted. Use
/// [`Self::reconcile`] to apply the eviction rules each frame and
/// [`Self::resolved`] to read the endpoints back as retained buffer indices.
///
/// With [`SelectionShape::Block`] the selection is a rectangular block: every row
/// from `anchor.row` to `end.row` is highlighted from
/// `min(anchor.col, end.col)` to `max(anchor.col, end.col)`.  Block mode is
/// activated by holding Alt while starting a drag (Alt+drag).
#[derive(Debug, Clone, Default)]
pub struct SelectionState {
    /// The cell where the mouse button was pressed (fixed during drag).
    pub anchor: Option<LogicalCell>,
    /// The cell where the pointer currently is (updated during drag).
    pub end: Option<LogicalCell>,
    /// `true` while the primary button is held down and dragging.
    pub is_selecting: bool,
    /// The geometry of the selection.
    ///
    /// [`SelectionShape::Linear`] is a linear span (normal left-to-right,
    /// wrapping across rows).  [`SelectionShape::Block`] (Alt+drag) highlights
    /// every row in the range between the same two column boundaries.
    pub shape: SelectionShape,
    /// The unit a double or triple click selected, kept whole while
    /// the selection is dragged. `None` for a single-click selection, Select
    /// All, and anything not made by a multi-click.
    pub unit: Option<SelectionUnit>,
    /// The request for the rest of the clicked unit, if the unit reaches past
    /// the snapshot window and the answer has not come.
    pub pending_unit: Option<PendingUnit>,
    /// The widening of the edge a drag is moving over a unit that reaches past
    /// the snapshot window.
    pub edge_widening: Option<EdgeWidening>,

    /// Whether an answer widened this selection after it was offered to
    /// PRIMARY, so it is owed another offer. It belongs to the selection:
    /// clearing or replacing the selection drops it.
    pub primary_offer: PrimaryOffer,
}

impl SelectionState {
    /// Returns the normalised selection range as `(start, end)` where `start`
    /// is always before or equal to `end` in reading order.
    ///
    /// For both linear and block selections `start.row <= end.row`.
    /// For block selections the column ordering is not normalised here —
    /// renderers use `min`/`max` of the two column values directly.
    ///
    /// Returns `None` if there is no selection.
    #[must_use]
    pub fn normalised(&self) -> Option<(LogicalCell, LogicalCell)> {
        let (a, e) = (self.anchor?, self.end?);
        if self.shape == SelectionShape::Block {
            // Block mode: normalise rows only.  Keep the original column
            // values so renderers use `min`/`max` of the two directly.
            if a.row <= e.row {
                Some((a, e))
            } else {
                Some((
                    LogicalCell {
                        row: e.row,
                        col: a.col,
                    },
                    LogicalCell {
                        row: a.row,
                        col: e.col,
                    },
                ))
            }
        } else if a.row < e.row || (a.row == e.row && a.col <= e.col) {
            Some((a, e))
        } else {
            Some((e, a))
        }
    }

    /// The normalised selection as retained buffer indices of `snap`, or
    /// `None` if there is no selection or an endpoint's row is gone (evicted
    /// or in the other screen's namespace).
    ///
    /// An endpoint past the last retained row (see [`RowResidency::PastEnd`])
    /// is clamped to the last retained row. A linear selection runs to that
    /// row's last column -- the selection reaches beyond the text, so it
    /// covers all of the last row -- while a block keeps its own column.
    ///
    /// Call [`Self::reconcile`] first: it clamps an evicted endpoint to the
    /// oldest retained row, which this does not.
    #[must_use]
    pub fn resolved(&self, snap: &TerminalSnapshot) -> Option<(CellCoord, CellCoord)> {
        let (start, end) = self.normalised()?;
        let place = |cell: LogicalCell| {
            let at = cell.resolve(snap)?;
            if self.shape == SelectionShape::Linear && cell.residency(snap) == RowResidency::PastEnd
            {
                Some(CellCoord {
                    col: snap.term_width.saturating_sub(1),
                    row: at.row,
                })
            } else {
                Some(at)
            }
        };
        Some((place(start)?, place(end)?))
    }

    /// Select the whole visible window of `snap` (Select All).
    ///
    /// Runs from the first column of the window's first row to the last
    /// occupied column of its last row, which lies past the screen's edge when
    /// a column switch has left that row wider. In a young terminal (fewer rows
    /// than the window is tall) the last cell lies past the last created row;
    /// that is kept ([`RowResidency::PastEnd`]), not dropped.
    pub fn select_all(&mut self, snap: &TerminalSnapshot) {
        // Mirrors `Buffer::visible_window_start`; fold-support rows above the
        // window are deliberately not part of the visible window.
        let window_start = snap
            .total_rows
            .saturating_sub(snap.term_height)
            .saturating_sub(snap.scroll_offset);
        let last_row = window_start + snap.height.saturating_sub(1);
        let (_, shown_end) = line_boundaries(
            &snap.visible_chars,
            &snap.visible_widths,
            snap.height.saturating_sub(1),
        );
        // The whole of the last row, which may run past the screen's edge.
        let last_col = match snap.window_rows {
            WindowRows::Whole => shown_end,
            WindowRows::MayBeCut { last_row_end } => shown_end.max(last_row_end),
        };
        self.anchor = Some(LogicalCell::at(
            snap,
            CellCoord {
                col: 0,
                row: window_start,
            },
        ));
        self.end = Some(LogicalCell::at(
            snap,
            CellCoord {
                col: last_col,
                row: last_row,
            },
        ));
        self.is_selecting = false;
        self.unit = None;
        self.pending_unit = None;
        self.edge_widening = None;
    }

    /// Apply the eviction rules against `snap`'s buffer.
    ///
    /// Endpoints are stable row numbers, so eviction never moves a selection
    /// off its text. What eviction *can* do is remove that text:
    ///
    /// - an endpoint whose row has been evicted clamps to the oldest retained
    ///   row -- to its first column for a linear selection, keeping its column
    ///   for a block (a rectangle's columns belong to no particular row);
    /// - if both endpoints have been evicted nothing of the selection remains
    ///   and it is cleared;
    /// - an endpoint past the last retained row of the same screen is kept as
    ///   is ([`RowResidency::PastEnd`]): a young terminal's window is taller
    ///   than its text, so Select All and a drag below the last line end
    ///   there legitimately, and [`Self::resolved`] clamps them for display;
    /// - an endpoint that cannot exist in this buffer at all (the other
    ///   screen's row namespace, e.g. after entering the alternate screen) can
    ///   be neither shown nor copied, so the selection is cleared rather than
    ///   left as an invisible phantom that would swallow the next click.
    ///
    /// This only applies eviction. The "text content changed" auto-clear is a
    /// separate rule in `frame_dirty` and is unaffected.
    pub fn reconcile(&mut self, snap: &TerminalSnapshot) {
        let anchor = self.anchor.map(|c| c.residency(snap));
        let end = self.end.map(|c| c.residency(snap));
        if anchor == Some(RowResidency::Foreign) || end == Some(RowResidency::Foreign) {
            self.clear();
            return;
        }
        if anchor == Some(RowResidency::Evicted) && end == Some(RowResidency::Evicted) {
            self.clear();
            return;
        }
        let shape = self.shape;
        let clamp = |cell: &mut Option<LogicalCell>| {
            if let Some(cell) = cell {
                cell.row = snap.row_base;
                if shape == SelectionShape::Linear {
                    cell.col = 0;
                }
            }
        };
        if anchor == Some(RowResidency::Evicted) {
            clamp(&mut self.anchor);
        }
        if end == Some(RowResidency::Evicted) {
            clamp(&mut self.end);
        }
    }

    /// Clear the selection entirely, including block mode.
    ///
    /// Every path that drops a selection funnels through here -- the
    /// content-changed auto-clear, the click-to-dismiss press, an interrupted
    /// drag, a fold/unfold, a completed copy. When a selection vanishes
    /// unexpectedly, the question is always *which* of those fired, and the
    /// call sites are spread across three modules.
    ///
    /// So this logs the caller's source location whenever it actually discards
    /// something. `#[track_caller]` makes that the real call site rather than
    /// this line. Off by default; enable with:
    ///
    /// ```text
    /// RUST_LOG=none,freminal::selection=debug freminal
    /// ```
    #[track_caller]
    pub fn clear(&mut self) {
        if self.anchor.is_some() || self.end.is_some() {
            tracing::debug!(
                target: "freminal::selection",
                caller = %std::panic::Location::caller(),
                anchor = ?self.anchor,
                end = ?self.end,
                is_selecting = self.is_selecting,
                "selection cleared"
            );
        }
        self.anchor = None;
        self.end = None;
        self.is_selecting = false;
        self.shape = SelectionShape::Linear;
        self.unit = None;
        self.pending_unit = None;
        self.edge_widening = None;
        self.primary_offer = PrimaryOffer::Settled;
    }

    /// Returns `true` if there is a visible selection: the anchor and end
    /// differ, or they are one cell that a double or triple click selected as
    /// a unit holding text (a one-letter word, a lone delimiter).
    #[must_use]
    pub fn has_selection(&self) -> bool {
        match (self.anchor, self.end) {
            (Some(a), Some(e)) => {
                a != e || self.unit.is_some_and(|unit| unit.text == UnitText::Present)
            }
            _ => false,
        }
    }

    /// Deterministically finalize an in-progress drag that is being
    /// terminated WITHOUT a normal mouse-release event reaching the input
    /// handler.
    ///
    /// This mirrors the collapse-or-keep decision a normal
    /// `PointerButton` release makes: a drag that produced a real range
    /// (`anchor != end`) is kept as a completed selection so the user can
    /// still copy it, or clear it with the next click; a drag that never
    /// moved past its starting cell (`anchor == end`, or either endpoint is
    /// still unset) is fully cleared so nothing is left stranded. A unit
    /// whose answer is still awaited is kept, as a normal release keeps it:
    /// the text it holds is not yet known.
    ///
    /// Without this, force-clearing only `is_selecting` (e.g. when a modal
    /// opens mid-drag, the scrollbar starts being dragged, or a drag's
    /// release lands outside the originating pane's rect) leaves `anchor`
    /// and `end` populated while `is_selecting` is `false`. The next
    /// primary press then sees a stale `has_selection() == true` and takes
    /// the "clear existing selection, don't start a new drag" branch,
    /// which feels like the selection state machine is stuck.
    pub fn finalize_interrupted_drag(&mut self) {
        if self.has_selection() || self.pending_unit.is_some() {
            self.is_selecting = false;
        } else {
            self.clear();
        }
    }
}

/// Tracks whether a `RequestSearchBuffer` message is in-flight.
///
/// Used instead of a bare `bool` to satisfy `clippy::struct_excessive_bools`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum BufferRequestState {
    /// No request is pending — the GUI can send a new one.
    #[default]
    Idle,
    /// A request has been sent; waiting for the PTY thread to respond.
    Pending,
}

/// How long [`SearchState::step_corpus`] holds a request back after the last.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum RequestThrottle {
    /// For [`SearchState::request_interval`].
    #[default]
    Full,
    /// Only for [`SearchState::cost_spacing`]: the matches are gone, because
    /// the rows were renumbered or search was closed with every request
    /// answered, and are worth asking for sooner. The cost still counts, or
    /// re-wrapping or reopening on every frame would cut on every frame.
    CostOnly,
}

/// Whether the last corpus request has had a reply.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LastRequest {
    /// It has, or none has been sent.
    #[default]
    Answered,
    /// It has not. Unlike [`BufferRequestState`] this outlives closing search
    /// and renumbering, which forget the request but do not stop the cut.
    Unanswered,
}

/// What [`SearchState::step_corpus`] wants the caller to do this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorpusRequest {
    /// Nothing to send, and nothing owed later.
    NotNeeded,
    /// The corpus is stale but the last request is inside the throttle, so
    /// nothing is sent this frame. The caller must arrange a frame after the
    /// contained duration: with no further input or output the search would
    /// otherwise never get the trailing request that catches it up.
    RetryAfter(std::time::Duration),
    /// Send an `InputEvent::RequestSearchBuffer` to the PTY thread. The state
    /// already records the request as in flight; report a failed send with
    /// [`SearchState::corpus_request_failed`].
    Send,
}

/// How the last search ended.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum SearchStatus {
    /// No search has run since search was opened.
    #[default]
    Idle,
    /// The query is being searched for. [`SearchState::matches`] still holds
    /// what the last finished search found.
    Searching {
        /// Why the query before this one was rejected, if it was. It is still
        /// reported, so that the label does not blink while a pattern is
        /// typed.
        previous_error: Option<QueryError>,
    },
    /// The query was searched for, and [`SearchState::matches`] holds what was
    /// found.
    Complete,
    /// The query could not be searched for.
    Rejected(QueryError),
    /// There is no search thread to search with.
    Unavailable,
}

/// The most splice stages a searching pane keeps for what is outstanding; past
/// it the search is dropped and run again.
///
/// Consecutive scrolls merge into one stage however many rows they move, so an
/// ordinary stream keeps one. A stage is added by alternating scrolls and
/// unscrolls, and by each frame that splices while a corpus is being
/// requested. A stage is under 100 bytes, so this is under 200 KiB of stages,
/// and at most about 200 KiB more when each is in a link of its own. It is also
/// what a pane can follow of the reflow log at once.
pub const SEARCH_CHAIN_STAGE_LIMIT: usize = 2048;

/// Whether the search field is tinted to say the query finds nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum BarTint {
    #[default]
    Plain,
    /// The query found nothing, or was rejected.
    NoMatch,
}

/// What the search bar says about the search.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BarReport {
    /// The text of the match counter.
    pub counter: String,
    /// Which rows the counter speaks for.
    pub searched: SearchedRows,
    pub tint: BarTint,
}

/// What the search bar keeps saying for a moment after an edit, so that it
/// does not change on every key.
#[derive(Debug, Default)]
pub struct BarHold {
    /// What the bar last said.
    pub shown: BarReport,
    /// The frame time of the first edit not yet answered, `None` when none
    /// waits.
    pub unanswered_since: Option<f64>,
}

/// Whether carrying matches left the list different.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MatchesChange {
    Changed,
    Unchanged,
}

/// What [`carry_matches`] did.
#[derive(Debug, Clone, Copy)]
struct CarriedMatches {
    /// Matches handed to the translation.
    visited: usize,
    /// Where the focus is now.
    focused: usize,
    change: MatchesChange,
}

/// The index of the first of `matches`, which are in row order, on or after
/// the row `first`: where the matches a remap affecting `first` onwards has to
/// carry begin.
#[must_use]
pub fn first_affected_match(matches: &[MatchSpan], first: RowNumber) -> usize {
    matches.partition_point(|span| span.row < first)
}

/// Carry through `translate` the matches on or after the row `first`, in place,
/// dropping those it has no position for. Those before are not touched.
///
/// `matches` must be in row order, as a search returns them and as splices keep
/// them. `focused` is the index of the focused match; it follows that match,
/// or the next survivor, or the last one.
fn carry_matches(
    matches: &mut Vec<MatchSpan>,
    focused: usize,
    first: RowNumber,
    mut translate: impl FnMut(MatchSpan) -> Option<MatchSpan>,
) -> CarriedMatches {
    let len = matches.len();
    let start = first_affected_match(matches, first);
    // With the match before the cut, which is as far as this may look.
    debug_assert!(
        matches
            .iter()
            .skip(start.saturating_sub(1))
            .is_sorted_by_key(|span| span.row),
        "search matches are in row order"
    );
    let mut index = start;
    let mut dropped_before_focus = 0;
    let mut change = MatchesChange::Unchanged;
    matches
        .extract_if(start.., |span| {
            let moved = translate(*span);
            let dropped = moved.is_none();
            if moved != Some(*span) {
                change = MatchesChange::Changed;
            }
            if let Some(moved) = moved {
                *span = moved;
            } else if index < focused {
                dropped_before_focus += 1;
            }
            index += 1;
            dropped
        })
        .for_each(drop);
    let focused = if focused < len {
        focused - dropped_before_focus
    } else {
        0
    };
    CarriedMatches {
        visited: index - start,
        focused: focused.min(matches.len().saturating_sub(1)),
        change,
    }
}

/// State owned by the GUI for the search-in-scrollback overlay.
///
/// All fields are private-to-GUI — the PTY thread never reads them.
/// Searching is done against the full buffer (scrollback + visible), which
/// is fetched on-demand from the PTY thread via `InputEvent::RequestSearchBuffer`.
///
/// The bool fields here are independent, orthogonal UI flags (open-state,
/// two live toggles the user can flip at any time, and two cached-copies
/// used to detect when the compiled-search is stale). Modelling them as a
/// state machine would couple unrelated concerns.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Default)]
pub struct SearchState {
    /// Whether the search overlay is currently visible.
    pub is_open: bool,
    /// The current query string (UTF-8).
    pub query: String,
    /// All matches found for the current query in the full buffer.
    ///
    /// Match rows are stable logical row numbers.
    /// Empty when `query` is empty or no matches were found.
    pub matches: Vec<MatchSpan>,
    /// Whether [`Self::matches`] is every match, or as many as a search keeps.
    pub match_total: MatchTotal,
    /// Whether the search behind [`Self::matches`] read every row.
    pub searched_rows: SearchedRows,
    /// Index into `matches` indicating the "current" (focused) match.
    ///
    /// Wraps around: navigating forward from the last match returns to 0.
    pub current_match: usize,
    /// When `true`, the query is compiled as a regular expression.
    pub regex_mode: bool,
    /// When `true`, the query matches case-sensitively. When `false`
    /// (the default), case is ignored in both literal and regex searches;
    /// see [`CaseMatching::Insensitive`].
    pub case_sensitive: bool,
    /// The query string that was used to produce the current `matches` list.
    ///
    /// Used to detect when the query changed and a re-search is needed.
    pub last_searched_query: String,
    /// Whether `regex_mode` was active when `matches` was last computed.
    pub last_searched_regex: bool,
    /// Whether `case_sensitive` was active when `matches` was last computed.
    pub last_searched_case_sensitive: bool,
    /// How the search for [`Self::last_searched_query`] ended.
    pub status: SearchStatus,
    /// Advances whenever [`Self::matches`] changes. It stands for the matches
    /// in [`Self::render_epoch`], which cannot afford to hash them.
    pub matches_generation: u64,
    /// The thread that holds the corpus text and searches it.
    pub worker: WorkerSlot,
    /// How the thread asks for a frame when it has finished.
    pub wake: WindowWake,
    /// What a test does to the thread it starts.
    #[cfg(test)]
    pub probe: super::search_worker::tests::WorkerProbe,
    /// The buffer extent the newest accepted corpus was cut from; `None` until
    /// one has been accepted.
    ///
    /// Whether that corpus is stale is decided by the output generation, with
    /// this extent as a safety net at equal generations: see
    /// [`Self::corpus_is_stale`]. A corpus newer than the snapshot being drawn
    /// is not stale, though its extent differs.
    ///
    /// The extent is the pair `(row_base, total_rows)` rather than
    /// `total_rows` alone: at scrollback capacity `total_rows` freezes while
    /// `row_base` advances with every evicted row, so `total_rows` alone left
    /// the corpus (and every match) frozen on the rows that had been current
    /// when capacity was reached.
    pub last_known_extent: Option<BufferExtent>,
    /// Whether a `RequestSearchBuffer` has been sent and the response is
    /// still pending.  Prevents sending duplicate requests.
    pub buffer_request_state: BufferRequestState,
    /// The corpus extent [`Self::matches`] was last computed from; `None`
    /// until a search has run. It differs from [`Self::last_known_extent`]
    /// while a newer corpus is waiting to be searched.
    pub searched_extent: Option<BufferExtent>,
    /// The output generation of the newest accepted corpus, and of the one
    /// [`Self::matches`] was computed from. Each says nothing while its extent
    /// is `None`.
    pub corpus_output: OutputGeneration,
    pub searched_output: OutputGeneration,
    /// How long the PTY thread took to cut the last corpus it sent, which
    /// spaces the requests: see [`Self::request_interval`].
    pub last_cut_cost: Duration,
    /// How long the next request waits after [`Self::last_corpus_request_at`].
    pub throttle: RequestThrottle,
    /// Frame time (egui seconds) of the last `RequestSearchBuffer`; `None`
    /// until one has been sent. Rate-limits refreshes, see
    /// [`Self::CORPUS_REFRESH_INTERVAL_SECONDS`].
    pub last_corpus_request_at: Option<f64>,
    /// Whether that request has had a reply.
    pub last_request: LastRequest,
    /// The reflow generation the pane had followed at that request. Its reply
    /// is cut at this one or a later one.
    pub requested_reflow: ReflowGeneration,
    /// The reflow generation the newest accepted corpus was cut at. Rows
    /// spliced since then make it stale even when the extent is unchanged.
    pub corpus_reflow: ReflowGeneration,
    /// The splices followed that something outstanding still needs.
    pub splices: SpliceHistory,
    /// An answer numbered in a generation the pane has not followed yet. It is
    /// used once it has, so that no match is translated twice.
    pub waiting_answer: Option<SearchAnswer>,
    /// What the bar keeps saying while an edit is being searched for.
    pub bar: BarHold,
}

impl SearchState {
    /// Shortest time between two corpus requests once one has been accepted.
    ///
    /// A corpus is the whole buffer (up to the scrollback limit of rows), so
    /// fetching one is far too expensive to repeat every frame, and under
    /// continuous output the buffer advances every frame anyway. Matches are
    /// addressed by stable row numbers, so a corpus that is a few frames old is
    /// still correct for every row it contains; rows evicted since simply stop
    /// resolving.
    pub const CORPUS_REFRESH_INTERVAL_SECONDS: f64 = 0.25;

    /// How many times as long as the last cut took the next request waits, so
    /// that cutting corpora takes at most about a tenth of the PTY thread.
    const CUT_COST_SPACING: u32 = 10;

    /// The shortest time from one corpus request to the next, when the last
    /// corpus took `cut_cost` to cut.
    #[must_use]
    pub fn request_interval(cut_cost: Duration) -> Duration {
        Duration::from_secs_f64(Self::CORPUS_REFRESH_INTERVAL_SECONDS)
            .max(Self::cost_spacing(cut_cost))
    }

    /// The part of [`Self::request_interval`] that nothing waives.
    #[must_use]
    pub const fn cost_spacing(cut_cost: Duration) -> Duration {
        cut_cost.saturating_mul(Self::CUT_COST_SPACING)
    }

    /// Returns `true` if a search is still owed (query or mode changed since
    /// the last finished one, a different corpus has been accepted since, or
    /// no corpus has been accepted yet).
    #[must_use]
    pub fn needs_refresh(&self) -> bool {
        self.last_known_extent.is_none()
            || !self.matches_are_for_this_query()
            || self.searched_extent != self.last_known_extent
            || self.searched_output != self.corpus_output
    }

    /// Whether the cached corpus no longer describes the live buffer, i.e. a
    /// fresh [`InputEvent::RequestSearchBuffer`] would find something new.
    ///
    /// `live` and `output` are the current snapshot's
    /// [`TerminalSnapshot::extent`] and
    /// [`TerminalSnapshot::output_generation`]. True when no corpus has been
    /// accepted yet, or when output has changed the buffer since it was cut.
    /// A corpus cut *after* the snapshot being drawn is not stale, whatever
    /// its extent: it holds everything that snapshot does. One of the same
    /// generation is stale if its extent differs, which catches a change that
    /// failed to advance the generation. See [`Self::last_known_extent`] for
    /// why the extent compares `row_base` as well as `total_rows`.
    ///
    /// [`InputEvent::RequestSearchBuffer`]: freminal_terminal_emulator::io::InputEvent::RequestSearchBuffer
    #[must_use]
    pub fn corpus_is_stale(&self, live: BufferExtent, output: OutputGeneration) -> bool {
        let Some(cut) = self.last_known_extent else {
            return true;
        };
        match self.corpus_output.cmp(&output) {
            std::cmp::Ordering::Less => true,
            std::cmp::Ordering::Equal => cut != live,
            std::cmp::Ordering::Greater => false,
        }
    }

    /// Advance the corpus exchange by one frame.
    ///
    /// `reply` is the newest corpus the PTY thread has sent since the last
    /// frame, `live` and `output` the current snapshot's extent and output
    /// generation, `applied` the newest reflow generation the pane has
    /// followed and `now` the frame time in seconds.
    /// A reply cut at an older generation than `applied` is accepted when the
    /// splices followed since lead on from it, and dropped otherwise. Either
    /// way the corpus is then stale, so a fresh one is asked for (held by the
    /// throttle as [`CorpusRequest::RetryAfter`] when one was just made).
    ///
    /// A reply is **accepted whatever extent it carries**: matches are
    /// stable row numbers, so a corpus cut from a slightly older buffer is
    /// correct for every row it contains. (Discarding replies that no longer
    /// match the live extent, as this once did, starved the search at
    /// scrollback capacity: the live extent advances with every evicted row, so
    /// no reply ever matched.) A new request is made only when the accepted
    /// corpus is stale (see [`Self::corpus_is_stale`]) *and* the last request
    /// is at least [`Self::request_interval`] old; the very first request is
    /// not delayed. A request that is due but held back by the throttle is
    /// reported as [`CorpusRequest::RetryAfter`] with the time still to run.
    ///
    /// No request is made while the search thread has yet to take the last
    /// corpus, which the next one would only replace. The thread then asks for
    /// a frame when it takes it.
    #[must_use]
    pub fn step_corpus(
        &mut self,
        reply: Option<SearchCorpus>,
        live: BufferExtent,
        output: OutputGeneration,
        applied: ReflowGeneration,
        now: f64,
    ) -> CorpusRequest {
        if let Some(reply) = reply {
            self.note_reply(&reply);
            if reply.reflow >= applied || self.splices.since(reply.reflow, applied).is_some() {
                self.last_known_extent = Some(reply.extent);
                self.corpus_reflow = reply.reflow;
                self.corpus_output = reply.output_generation;
                self.buffer_request_state = BufferRequestState::Idle;
                self.start_worker();
                if let WorkerSlot::Running(worker) = &mut self.worker {
                    let cut_at = self.splices.boundary(reply.reflow);
                    worker.post_corpus(reply, cut_at);
                }
            } else if reply.reflow >= self.requested_reflow {
                // It answers the request in flight, but its rows cannot be
                // translated, so another is needed. An older reply leaves the
                // request alone: a newer one may be pending.
                self.buffer_request_state = BufferRequestState::Idle;
            }
        }
        // A corpus is of no use to a search that cannot run.
        if matches!(self.worker, WorkerSlot::Failed) {
            return CorpusRequest::NotNeeded;
        }
        let stale = self.corpus_is_stale(live, output) || self.corpus_reflow < applied;
        if self.buffer_request_state != BufferRequestState::Idle || !stale {
            return CorpusRequest::NotNeeded;
        }
        if let WorkerSlot::Running(worker) = &self.worker
            && worker.hold_for_waiting_corpus()
        {
            return CorpusRequest::NotNeeded;
        }
        let remaining = self.last_corpus_request_at.map_or(Duration::ZERO, |at| {
            let elapsed = Duration::try_from_secs_f64(now - at).unwrap_or(Duration::ZERO);
            let interval = match self.throttle {
                RequestThrottle::Full => Self::request_interval(self.last_cut_cost),
                RequestThrottle::CostOnly => Self::cost_spacing(self.last_cut_cost),
            };
            interval.saturating_sub(elapsed)
        });
        if !remaining.is_zero() {
            return CorpusRequest::RetryAfter(remaining);
        }
        self.buffer_request_state = BufferRequestState::Pending;
        self.last_corpus_request_at = Some(now);
        self.last_request = LastRequest::Unanswered;
        self.throttle = RequestThrottle::Full;
        self.requested_reflow = applied;
        CorpusRequest::Send
    }

    /// The PTY thread could not be reached: the request promised by
    /// [`Self::step_corpus`] is not in flight after all.
    pub const fn corpus_request_failed(&mut self) {
        self.buffer_request_state = BufferRequestState::Idle;
        self.last_request = LastRequest::Answered;
    }

    /// Note what a reply says about the requests, whether or not its corpus
    /// is used: what the cut cost, and that nothing is unanswered.
    pub const fn note_reply(&mut self, reply: &SearchCorpus) {
        self.last_cut_cost = reply.cut_cost;
        self.last_request = LastRequest::Answered;
    }

    /// [`Self::note_reply`] for a reply that arrives while search is closed.
    /// It also waives the minimum interval, as closing with nothing unanswered
    /// does.
    pub const fn note_reply_after_close(&mut self, reply: &SearchCorpus) {
        self.note_reply(reply);
        self.throttle = RequestThrottle::CostOnly;
    }

    /// Replace [`Self::matches`] with the result of a search and mark them
    /// up to date.
    ///
    /// When only the corpus changed (same query and modes) the focused match
    /// stays focused if it is still found -- a corpus refresh under live output
    /// must not snap the user's navigation back to the first match. A changed
    /// query focuses the first match.
    pub fn replace_matches(&mut self, found: Vec<MatchSpan>) {
        let same_search = self.matches_are_for_this_query();
        let focused = if same_search { self.current() } else { None };
        self.set_matches(found);
        self.match_total = MatchTotal::Exact;
        self.searched_rows = SearchedRows::All;
        self.current_match = focused
            .and_then(|f| self.matches.iter().position(|m| *m == f))
            .unwrap_or(0);
        self.status = SearchStatus::Complete;
        self.mark_fresh();
    }

    /// [`Self::replace_matches`] with what a scan returned.
    pub fn accept_results(&mut self, results: SearchResults) {
        self.replace_matches(results.matches);
        self.match_total = results.total;
        self.searched_rows = results.searched;
    }

    /// Ask for a frame through `repaint_handle` when a search finishes.
    pub fn set_repaint_handle(&mut self, repaint_handle: &Arc<OnceLock<(RepaintProxy, WindowId)>>) {
        if self.wake.0.is_none() {
            let handle = Arc::clone(repaint_handle);
            self.wake = WindowWake(Some(Arc::new(move || {
                super::shell_history::repaint_wake(Arc::clone(&handle))();
            })));
        }
    }

    /// Advance the search by one frame: take in what the search thread has
    /// finished and tell it what to search for now. Never waits for it.
    ///
    /// `applied` is the newest reflow generation the pane has followed. An
    /// answer for another query is ignored, one numbered after `applied`
    /// waits, and one numbered before it is brought up to it.
    pub fn advance_search(&mut self, applied: ReflowGeneration) {
        if !self.is_open {
            return;
        }
        let message = match &self.worker {
            WorkerSlot::Running(worker) => worker.take_message(),
            WorkerSlot::NotStarted | WorkerSlot::Failed => None,
        };
        match message {
            Some(WorkerMessage::Answered(answer)) => self.waiting_answer = Some(answer),
            Some(WorkerMessage::Died) => {
                warn!("The search thread ended unexpectedly");
                self.fail_search();
            }
            None => {}
        }
        self.submit_query();
        self.use_waiting_answer(applied);
        // There is nothing to look for, so the answer is known without asking.
        if self.query.is_empty()
            && !matches!(self.worker, WorkerSlot::Failed)
            && self.needs_refresh()
        {
            self.replace_matches(Vec::new());
        }
    }

    /// Tell the search thread what to search for, if that has changed. An
    /// empty query only stops whatever it was searching for.
    pub fn submit_query(&mut self) {
        if !self.is_open || matches!(self.worker, WorkerSlot::Failed) {
            return;
        }
        let (syntax, case) = self.query_modes();
        if !self.query.is_empty() {
            self.start_worker();
        }
        let WorkerSlot::Running(worker) = &mut self.worker else {
            return;
        };
        worker.submit(&self.query, syntax, case);
        if !self.query.is_empty()
            && !self.matches_are_for_this_query()
            && !matches!(self.status, SearchStatus::Searching { .. })
        {
            self.status = SearchStatus::Searching {
                previous_error: self.query_error().cloned(),
            };
        }
    }

    const fn query_modes(&self) -> (QuerySyntax, CaseMatching) {
        let syntax = if self.regex_mode {
            QuerySyntax::Regex
        } else {
            QuerySyntax::Literal
        };
        let case = if self.case_sensitive {
            CaseMatching::Sensitive
        } else {
            CaseMatching::Insensitive
        };
        (syntax, case)
    }

    /// Start the search thread unless it has been started, or has failed.
    fn start_worker(&mut self) {
        if !matches!(self.worker, WorkerSlot::NotStarted) {
            return;
        }
        match SearchWorker::spawn(
            self.wake.clone(),
            #[cfg(test)]
            self.probe.clone(),
        ) {
            Ok(mut worker) => {
                worker.follow(self.splices.chain());
                self.worker = WorkerSlot::Running(worker);
            }
            Err(e) => {
                warn!("Could not start the search thread: {e}");
                self.fail_search();
            }
        }
    }

    fn fail_search(&mut self) {
        self.worker = WorkerSlot::Failed;
        // Even one for this query: using it would say that search works, and
        // nothing would answer the next edit.
        self.waiting_answer = None;
        self.set_matches(Vec::new());
        self.match_total = MatchTotal::Exact;
        self.searched_rows = SearchedRows::All;
        self.current_match = 0;
        self.status = SearchStatus::Unavailable;
    }

    fn is_for_this_query(&self, answer: &SearchAnswer) -> bool {
        let (syntax, case) = self.query_modes();
        answer.query.text == self.query
            && answer.query.syntax == syntax
            && answer.query.case == case
    }

    /// Use the waiting answer, once the pane has followed as far as it is
    /// numbered.
    fn use_waiting_answer(&mut self, applied: ReflowGeneration) {
        // Checked here, where the answer becomes the matches of the query as it
        // is now, and not left to whoever changed the query.
        if self
            .waiting_answer
            .as_ref()
            .is_some_and(|answer| !self.is_for_this_query(answer))
        {
            self.waiting_answer = None;
        }
        let Some(answer) = self
            .waiting_answer
            .take_if(|answer| *answer.reflow <= applied)
        else {
            return;
        };
        match answer.outcome {
            Err(error) => self.reject_query(error),
            Ok(mut results) => {
                if *answer.reflow < applied {
                    // Splices followed since the thread finished. What cannot
                    // be translated here is dropped; the corpus is stale, so
                    // another is on its way.
                    let Some(stages) = self.splices.since(*answer.reflow, applied) else {
                        return;
                    };
                    let Some(merged) = merged_within_budget(&results.matches, stages) else {
                        return;
                    };
                    if let Some(first) = merged.first_affected_row() {
                        carry_matches(&mut results.matches, 0, first, |span| {
                            carry_span([&merged], span)
                        });
                    }
                }
                self.accept_results(results);
            }
        }
        // Not the newest corpus's extent: one may be waiting to be searched.
        self.searched_extent = Some(answer.extent);
        self.searched_output = answer.output_generation;
    }

    /// Advance until no search is owed, waiting for the thread.
    #[cfg(test)]
    pub fn settle(&mut self, applied: ReflowGeneration) {
        loop {
            self.advance_search(applied);
            let owed = matches!(self.status, SearchStatus::Searching { .. })
                || (!self.query.is_empty()
                    && self.last_known_extent.is_some()
                    && self.needs_refresh());
            match &self.worker {
                // A waiting answer needs the pane to follow, not the thread.
                WorkerSlot::Running(worker) if owed && self.waiting_answer.is_none() => {
                    worker.wait_for_answer();
                }
                _ => return,
            }
        }
    }

    /// Wait for the search thread to have taken the corpus last posted to it,
    /// which holds further requests back until then.
    ///
    /// # Panics
    ///
    /// When it is not taken in time.
    #[cfg(test)]
    pub fn wait_until_corpus_taken(&self) {
        let deadline = Instant::now() + super::search_worker::tests::GUARD;
        while let WorkerSlot::Running(worker) = &self.worker
            && worker.corpus_is_waiting()
        {
            assert!(Instant::now() < deadline, "the corpus was never taken");
            std::thread::yield_now();
        }
    }

    /// Record that the query could not be searched for. There are no matches,
    /// and [`Self::query_error`] reports `error` until another search has run.
    pub fn reject_query(&mut self, error: QueryError) {
        self.replace_matches(Vec::new());
        self.status = SearchStatus::Rejected(error);
    }

    /// Why the last query was rejected, if it was.
    ///
    /// An edited query keeps the old error until its own search has finished.
    /// Clearing the error at the edit would make the label blink on every key
    /// typed into a pattern that is not finished yet.
    #[must_use]
    pub const fn query_error(&self) -> Option<&QueryError> {
        match &self.status {
            SearchStatus::Rejected(error) => Some(error),
            SearchStatus::Searching { previous_error } => previous_error.as_ref(),
            SearchStatus::Idle | SearchStatus::Complete | SearchStatus::Unavailable => None,
        }
    }

    /// Whether the query as it is now is still to be answered by a search.
    ///
    /// Not so for an empty query, which has nothing to search for, or without
    /// a search thread, which answers nothing.
    #[must_use]
    pub fn awaits_answer(&self) -> bool {
        !self.query.is_empty()
            && self.status != SearchStatus::Unavailable
            && (matches!(self.status, SearchStatus::Searching { .. })
                || !self.matches_are_for_this_query())
    }

    /// Whether the last search was for the query and toggles as they are now.
    fn matches_are_for_this_query(&self) -> bool {
        self.query == self.last_searched_query
            && self.regex_mode == self.last_searched_regex
            && self.case_sensitive == self.last_searched_case_sensitive
    }

    /// Whether the last search ran and found nothing.
    ///
    /// `false` when nothing has been searched for: search has just been opened,
    /// the query was empty, or it was rejected.
    #[must_use]
    pub fn found_nothing(&self) -> bool {
        self.status == SearchStatus::Complete
            && !self.last_searched_query.is_empty()
            && self.matches.is_empty()
    }

    /// Put `matches` in place of the current ones.
    ///
    /// Equal matches do not advance the generation, so a corpus refresh or a
    /// splice that changes nothing does not redraw the highlights.
    fn set_matches(&mut self, matches: Vec<MatchSpan>) {
        if self.matches != matches {
            self.matches = matches;
            self.matches_generation = self.matches_generation.wrapping_add(1);
        }
    }

    /// Mark the current matches as up-to-date.
    pub fn mark_fresh(&mut self) {
        self.last_searched_query.clone_from(&self.query);
        self.last_searched_regex = self.regex_mode;
        self.last_searched_case_sensitive = self.case_sensitive;
        self.searched_extent = self.last_known_extent;
        self.searched_output = self.corpus_output;
    }

    /// A cheap fingerprint of everything that determines how the search
    /// highlights should be drawn.
    ///
    /// The per-frame dirty check compares this against the previous frame's
    /// value to decide whether the highlight geometry must be rebuilt. It
    /// previously compared only `matches.len()` and `current_match`, which
    /// misses any edit that changes *where* a match starts or ends without
    /// changing how many there are — narrowing "day" to "days" over the same
    /// single hit being the obvious case. The highlight quads then kept
    /// drawing the old, shorter box until something unrelated (a scroll, new
    /// output, a pane switch) forced a full rebuild.
    ///
    /// The inputs are the `last_searched_*` fields rather than the live
    /// `query`/`regex_mode`/`case_sensitive`, because those record what
    /// actually produced the current `matches` — which is what gets rendered.
    /// A query edit that has not been searched yet correctly does not move
    /// this value; the frame that re-runs the search does.
    ///
    /// The `matches` themselves are represented by a generation counter, since
    /// a broad search can produce hundreds of thousands of spans that would
    /// then be re-hashed on every single frame. Their number is not enough: a
    /// corpus arrives on a later frame than the output it was cut from, so by
    /// the time the same number of matches is found on other rows, the
    /// snapshot's own `row_epochs` have already been drawn and nothing else
    /// asks for a rebuild.
    #[must_use]
    pub fn render_epoch(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = rustc_hash::FxHasher::default();
        self.is_open.hash(&mut h);
        self.last_searched_query.hash(&mut h);
        self.last_searched_regex.hash(&mut h);
        self.last_searched_case_sensitive.hash(&mut h);
        self.matches_generation.hash(&mut h);
        self.current_match.hash(&mut h);
        h.finish()
    }

    /// The buffer was reflowed: nothing this search holds names the right rows
    /// any more.
    ///
    /// Drops the matches, which are single-row spans and cannot be translated
    /// when a match re-wraps, and the search thread's text, whose rows are
    /// numbered from before the reflow, stopping any scan of it. Forgets any
    /// request in flight (it may have been cut from the buffer before the
    /// reflow) and waives the minimum interval between requests, so the next
    /// [`Self::step_corpus`] that the last cut's cost allows sends a fresh
    /// request and the search re-runs from the reply. The query and the toggles are kept. The focused match cannot
    /// be kept: it is recognised by its row number, which the reflow changed.
    ///
    /// Does nothing while the overlay is closed, which holds none of this.
    pub fn invalidate_for_reflow(&mut self) {
        if !self.is_open {
            return;
        }
        self.drop_matches();
        if let WorkerSlot::Running(worker) = &mut self.worker {
            worker.renumbered();
        }
        self.splices = SpliceHistory::default();
        self.waiting_answer = None;
        self.last_known_extent = None;
        self.searched_extent = None;
        self.throttle = RequestThrottle::CostOnly;
        self.buffer_request_state = BufferRequestState::Idle;
    }

    /// Show no matches until another search has finished.
    ///
    /// A query that had been answered is being searched for again from here
    /// on, so that the bar says so instead of saying nothing.
    pub fn drop_matches(&mut self) {
        if !self.is_open {
            return;
        }
        self.set_matches(Vec::new());
        // Nothing has been found or missed in the buffer as it is now. A
        // rejected pattern is still rejected.
        if self.status == SearchStatus::Complete {
            self.status = if self.query.is_empty() {
                SearchStatus::Idle
            } else {
                SearchStatus::Searching {
                    previous_error: None,
                }
            };
        }
        self.match_total = MatchTotal::Exact;
        self.searched_rows = SearchedRows::All;
        self.current_match = 0;
    }

    /// Rows were renumbered or removed without any text being re-wrapped (a
    /// scroll region at the top of the screen scrolled, or an unscroll):
    /// follow each match to where `splices`, which must hold nothing else, took
    /// its text. A match whose text is gone is dropped. The focused match stays
    /// focused; when it was dropped, focus moves to the nearest surviving match
    /// after it (the last one if none follows).
    ///
    /// Matches before the first row the splices can affect are not visited, so
    /// a scroll above a pinned line costs what is on and after that line.
    /// Returns how many matches were carried.
    ///
    /// Does nothing while the overlay is closed.
    pub fn translate_matches(&mut self, splices: &ReflowRemap) -> usize {
        splices.first_affected_row().map_or(0, |first| {
            self.translate_matches_from(first, |span| carry_span([splices], span))
        })
    }

    /// [`Self::translate_matches`] for a translation that leaves every match
    /// before the row `first` as it is.
    fn translate_matches_from(
        &mut self,
        first: RowNumber,
        translate: impl FnMut(MatchSpan) -> Option<MatchSpan>,
    ) -> usize {
        if !self.is_open {
            return 0;
        }
        let carried = carry_matches(&mut self.matches, self.current_match, first, translate);
        self.current_match = carried.focused;
        if carried.change == MatchesChange::Changed {
            self.matches_generation = self.matches_generation.wrapping_add(1);
        }
        carried.visited
    }

    /// [`Self::translate_matches`] by carrying every match and comparing the
    /// whole list: what carrying only the affected ones is checked against.
    #[cfg(test)]
    fn translate_matches_by_walking(&mut self, splices: &ReflowRemap) {
        if !self.is_open {
            return;
        }
        let focused = self.current_match;
        let mut kept = Vec::with_capacity(self.matches.len());
        let mut new_current = 0;
        for (index, span) in self.matches.iter().enumerate() {
            if index == focused {
                new_current = kept.len();
            }
            if let Some(moved) = carry_span([splices], *span) {
                kept.push(moved);
            }
        }
        self.current_match = new_current.min(kept.len().saturating_sub(1));
        self.set_matches(kept);
    }

    /// Keep the splices the pane has just followed, up to `applied`, for the
    /// corpora and answers still on their way, and hand them to the search
    /// thread.
    ///
    /// Nothing is stopped: this happens on every frame of output that scrolls
    /// above pinned lines. Past [`SEARCH_CHAIN_STAGE_LIMIT`] the search is
    /// dropped as after a re-wrap.
    pub fn follow_splices<'a>(
        &mut self,
        entries: impl IntoIterator<Item = &'a ReflowEntry>,
        applied: ReflowGeneration,
    ) {
        if !self.is_open {
            return;
        }
        self.splices.extend(entries, applied);
        // Handed over before pruning, so that the chain it replaces no longer
        // holds its generation.
        self.hand_over_splices();
        let requested = (self.buffer_request_state == BufferRequestState::Pending)
            .then_some(self.requested_reflow);
        if self.splices.prune(requested) {
            self.hand_over_splices();
        }
        if self.splices.stage_count() > SEARCH_CHAIN_STAGE_LIMIT {
            self.invalidate_for_reflow();
        }
    }

    fn hand_over_splices(&mut self) {
        if let WorkerSlot::Running(worker) = &mut self.worker {
            worker.follow(self.splices.chain());
        }
    }

    /// Move to the next match, wrapping around.
    ///
    /// Does nothing when there are no matches.
    #[allow(clippy::missing_const_for_fn)] // Vec::is_empty() / Vec::len() are not const
    pub fn next_match(&mut self) {
        if self.matches.is_empty() {
            return;
        }
        self.current_match = (self.current_match + 1) % self.matches.len();
    }

    /// Move to the previous match, wrapping around.
    ///
    /// Does nothing when there are no matches.
    #[allow(clippy::missing_const_for_fn)] // Vec::is_empty() / Vec::len() are not const
    pub fn prev_match(&mut self) {
        if self.matches.is_empty() {
            return;
        }
        if self.current_match == 0 {
            self.current_match = self.matches.len() - 1;
        } else {
            self.current_match -= 1;
        }
    }

    /// Returns the currently focused match, if any.
    #[must_use]
    pub fn current(&self) -> Option<MatchSpan> {
        self.matches.get(self.current_match).copied()
    }

    /// Reset matches and navigation when the search overlay closes.
    ///
    /// User-facing preferences (`query`, `regex_mode`, `case_sensitive`)
    /// are preserved across open/close so the user does not have to
    /// re-configure the search bar every time.
    ///
    /// The request in flight is forgotten, but what spaces requests is kept:
    /// the time of the last one and the cost of the last cut. With every
    /// request answered the minimum interval is waived, so an open after a
    /// quiet moment asks at once. With one unanswered it is not, so closing
    /// and opening asks at most four times a second.
    ///
    /// Until the first reply arrives the cost is unknown, so cuts that take
    /// longer than that quarter second can still queue up on the PTY thread.
    pub fn close(&mut self) {
        self.is_open = false;
        self.set_matches(Vec::new());
        self.current_match = 0;
        self.status = SearchStatus::Idle;
        self.last_searched_query.clear();
        self.last_searched_regex = false;
        self.last_searched_case_sensitive = false;
        self.match_total = MatchTotal::Exact;
        self.searched_rows = SearchedRows::All;
        self.splices = SpliceHistory::default();
        self.waiting_answer = None;
        self.corpus_reflow = ReflowGeneration::ZERO;
        self.bar = BarHold::default();
        // Ends the thread, without waiting for it.
        self.worker = WorkerSlot::NotStarted;
        self.last_known_extent = None;
        self.searched_extent = None;
        self.throttle = match self.last_request {
            LastRequest::Answered => RequestThrottle::CostOnly,
            LastRequest::Unanswered => RequestThrottle::Full,
        };
        self.buffer_request_state = BufferRequestState::Idle;
    }
}

/// GUI-local view state for the Quick Command History palette.
///
/// All fields are private-to-GUI -- the PTY thread never reads them.  The
/// palette is rendered as a modal overlay anchored inside the focused pane,
/// drawing from the pane's `history_seed` (shell-history file, loaded at
/// pane spawn time) and live `recent_commands` (OSC 133 captures).
///
/// The filter is deliberately reset on close so the palette re-opens with an
/// empty one -- a different UX from `SearchState` which preserves the last
/// query.  Command history is much larger than search results and a stale
/// filter is far more likely to hide what the user wants the next time they
/// open it.
#[derive(Debug, Default)]
pub struct CommandHistoryState {
    /// Whether the palette overlay is currently visible.
    pub is_open: bool,
    /// The filter and the highlighted entry of the list.
    pub(super) list: ListState,
}

impl CommandHistoryState {
    /// Open the palette, clearing any prior query and highlight.
    pub fn open(&mut self) {
        self.is_open = true;
        self.list = ListState::default();
    }

    /// Close the palette and reset transient state.
    pub fn close(&mut self) {
        self.is_open = false;
        self.list = ListState::default();
    }
}

/// Whole-notch accumulator for Ctrl + wheel zoom.
///
/// A wheel notch is one `Line` unit of `1.0`. Smooth wheels and trackpads
/// report many small pixel deltas instead, so each delta is converted to a
/// fractional notch count and added to `pending`; only whole notches leave
/// the accumulator, and the fractional remainder stays for the next event.
/// Without it a trackpad would zoom once per reported pixel.
///
/// The accumulator is dropped ([`Self::reset`]) when the gesture that fed it
/// ends: when Ctrl is released or any other modifier joins it, and when the
/// wheel reverses direction, so a leftover fraction of an upward scroll can
/// never cancel or complete the first notch of a downward one.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ZoomWheelAccumulator {
    /// Fractional notches not yet reported; positive is wheel up.
    pending: f32,
}

impl ZoomWheelAccumulator {
    /// Add `notches` (positive = wheel up) and return the whole notches now
    /// due, with the same sign. The sub-notch remainder is kept.
    ///
    /// A non-finite input is ignored: it would otherwise poison `pending`
    /// permanently.
    pub fn push(&mut self, notches: f32) -> i32 {
        if !notches.is_finite() {
            return 0;
        }
        if self.pending * notches < 0.0 {
            // Direction reversed: the remainder belonged to the old gesture.
            self.pending = 0.0;
        }
        self.pending += notches;
        // `trunc` rounds toward zero so the remainder keeps its sign.
        let whole = self.pending.trunc();
        self.pending -= whole;
        whole.approx_as::<i32>().unwrap_or(0)
    }

    /// Drop any pending fraction.
    pub const fn reset(&mut self) {
        self.pending = 0.0;
    }
}

/// Whether the smart paste guard runs on a paste.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PasteGuardMode {
    /// The guard analyses the payload and may ask for confirmation.
    #[default]
    Enforced,
    /// The payload is sent as is: the user invoked the unguarded paste
    /// (`KeyAction::PasteUnsafe`, or Cmd+Alt+V on macOS).
    Bypassed,
}

impl PasteGuardMode {
    /// The mode a paste event implies by itself, for a paste that was not
    /// requested through the binding map (which records its own mode): the
    /// windowing layer injects one for a shortcut it takes whole (the Paste key,
    /// macOS Cmd+V, Shift+Insert on Windows). Read from the modifiers held in
    /// the frame.
    ///
    /// Only Cmd+Alt+V (macOS) bypasses: `mac_cmd` is never set elsewhere, so
    /// Alt held with the Paste key on another platform is still guarded.
    #[must_use]
    pub const fn for_unrecorded_paste(modifiers: egui::Modifiers) -> Self {
        if modifiers.mac_cmd && modifiers.alt {
            Self::Bypassed
        } else {
            Self::Enforced
        }
    }
}

/// Where a queued paste's text came from, which decides whether a pane that
/// has paste events (`?5522`) on is told of the paste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteOrigin {
    /// A clipboard read the GUI asked for. What each pane is to receive was
    /// decided when it asked (a paste event was requested for the panes that
    /// have the mode on), so this text is for the others.
    Requested,
    /// The windowing layer read the clipboard and injected the text (the
    /// Paste key, the context menu, macOS Cmd+V). No paste event has been
    /// requested for it yet.
    Injected,
}

/// Which panes a paste's text is not sent to because their program was told of
/// the paste instead (see `paste_events`).
///
/// Decided once, when the paste is planned, and carried with the text to
/// whichever pane receives it. A pane's mode can change between the plan and
/// the delivery (a paste prompt can sit open, a clipboard read takes time):
/// the plan is what was promised to each program, so a pane planned for text
/// still gets the text and a pane already told of the paste does not get it
/// twice.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PasteAudience {
    /// The panes told of the paste as an event.
    told: Vec<PaneId>,
}

impl PasteAudience {
    /// An audience in which every pane takes the text.
    #[must_use]
    pub const fn everyone() -> Self {
        Self { told: Vec::new() }
    }

    /// An audience in which the panes `told` get no text.
    #[must_use]
    pub const fn except_told(told: Vec<PaneId>) -> Self {
        Self { told }
    }

    /// Whether the pane `id` takes the text.
    #[must_use]
    pub fn takes_text(&self, id: PaneId) -> bool {
        !self.told.contains(&id)
    }
}

/// A paste payload awaiting handling by the GUI layer.
///
/// Queued by `write_input_to_terminal` when an `Event::Paste` arrives (the
/// windowing layer reads the clipboard and injects the event), or by the
/// completion of a clipboard read the GUI requested for a bound paste, and
/// drained in `update()`.
#[derive(Debug, Clone)]
pub struct PendingPaste {
    /// The clipboard text to paste (already read by the windowing layer).
    pub text: String,
    /// Whether the smart paste guard runs on this paste. A paste requested
    /// through the binding map carries the mode it was requested under; one the
    /// windowing layer injected carries the mode its event implies
    /// ([`PasteGuardMode::for_unrecorded_paste`]).
    pub guard_mode: PasteGuardMode,
    /// Where the text came from.
    pub origin: PasteOrigin,
    /// The panes the text is for. An injected paste has not been planned yet
    /// and carries [`PasteAudience::everyone`] until the drain plans it.
    pub audience: PasteAudience,
}

/// What [`PendingPastes::push`] did with a paste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteQueued {
    /// The paste is at the back of the queue.
    Queued,
    /// The queue already held [`MAX_QUEUED_PASTES`], so this paste was dropped
    /// and the queue is as it was.
    DroppedQueueFull,
}

/// The most pastes one pane holds before the next is dropped.
///
/// A paste is only ever queued by a user action (the Paste key, a bound paste,
/// a middle click), and the windowing layer already caps how many clipboard
/// reads are in flight, so a queue only grows when several finish in the same
/// delivery batch: a held-down Paste key autorepeating, or a double middle
/// click. Eight covers those bursts. The bound exists because each entry can
/// hold a whole clipboard, so an unbounded queue is unbounded memory.
pub const MAX_QUEUED_PASTES: usize = 8;

/// The pastes a pane has received and the GUI has not yet handled, oldest
/// first.
///
/// A queue rather than a single slot: two pastes for one pane can arrive in
/// the same batch before a frame drains either, and neither may replace the
/// other. Each entry keeps its own [`PasteGuardMode`].
#[derive(Debug, Clone, Default)]
pub struct PendingPastes {
    queue: VecDeque<PendingPaste>,
}

impl PendingPastes {
    /// Append `paste`, unless the queue already holds [`MAX_QUEUED_PASTES`].
    ///
    /// At the bound the *new* paste is dropped, so the pastes the user made
    /// first keep their place and order. The drop is logged with the text's
    /// length only, never the text.
    pub fn push(&mut self, paste: PendingPaste) -> PasteQueued {
        if self.queue.len() >= MAX_QUEUED_PASTES {
            debug!(
                "paste queue is full ({MAX_QUEUED_PASTES}), dropped a paste of {} bytes",
                paste.text.len()
            );
            return PasteQueued::DroppedQueueFull;
        }
        self.queue.push_back(paste);
        PasteQueued::Queued
    }

    /// Remove and return the oldest paste.
    pub fn pop_front(&mut self) -> Option<PendingPaste> {
        self.queue.pop_front()
    }

    /// Whether no paste is waiting.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// How many pastes are waiting.
    #[must_use]
    pub fn len(&self) -> usize {
        self.queue.len()
    }
}

/// What a pane's current size has changed to, compared with the size last sent
/// to its PTY thread ([`ViewState::pane_size_change`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneSizeChange {
    /// Neither the character grid nor the cell pixel size differs: nothing to
    /// send.
    Unchanged,
    /// The cell pixel size differs and the grid does not (a font or display
    /// scale change that left the column and row counts alone). The PTY thread
    /// still has to learn it: what a placement covers depends on it.
    CellSizeOnly,
    /// The character grid differs (whatever the cell pixel size did).
    Grid,
}

/// Everything here belongs to the render thread only.  The PTY thread never
/// reads or writes any of these fields.
///
/// All fields that were previously on `TerminalEmulator` / `TerminalState` have
/// been migrated here as part of the lock-free architecture refactor
/// (see the `freminal-architecture` skill).
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)] // GUI-local per-feature state flags (window focus, per-blink visibility, per-frame selection-commit edge flag) — each is independent and short-lived; a state machine would couple unrelated concerns and obscure intent.
pub struct ViewState {
    /// How many lines the user has scrolled back from the live bottom.
    ///
    /// `0` = live bottom view (normal terminal mode).
    /// `> 0` = user is viewing older scrollback history.
    ///
    /// This field is the single source of truth for the scroll position.
    /// `Buffer` no longer stores or mutates it.  All `Buffer` methods that
    /// operate on visible rows accept this value as a parameter.
    pub scroll_offset: usize,

    /// The last mouse position reported to the terminal, if any.
    pub mouse_position: Option<egui::Pos2>,

    /// The last `(width, height)` in character cells that was sent to the PTY
    /// as a resize.  Used to debounce resize events so we only send a new
    /// `InputEvent::Resize` when the size actually changes.
    pub last_sent_size: (usize, usize),

    /// The last cell pixel size `(width, height)` that was sent to the PTY with
    /// a resize. A change of font size or display scale changes it without
    /// necessarily changing [`Self::last_sent_size`], so the resize debounce
    /// compares both ([`Self::pane_size_change`]).
    pub last_sent_cell_px: (usize, usize),

    /// The most-recently pressed key, used to suppress auto-repeat on the
    /// first frame a key is held down.
    pub previous_key: Option<egui::Key>,

    /// Accumulated scroll delta (in fractional lines) carried over between
    /// frames so sub-line scroll events are not lost.
    pub previous_scroll_amount: f32,

    /// Whole-notch accumulator for Ctrl + wheel zoom. Kept apart from
    /// `previous_scroll_amount`: that one counts scrollback pixels and is
    /// carried through `InputCarryState`, while a zoom gesture never scrolls
    /// and has its own reset rule (see [`ZoomWheelAccumulator`]).
    pub zoom_wheel: ZoomWheelAccumulator,

    /// GUI-owned, per-pane state for the out-of-frame immediate PTY
    /// motion-report path. Read and written by
    /// `FreminalGui::on_pointer_moved` (`terminal::pty_mouse_report`),
    /// which runs outside any frame. Carries only the last-reported
    /// POSITION — the held pointer BUTTON is window-owned instead
    /// (`PerWindowState::held_pointer_button`, orchestrator review
    /// correction #1), since a button press and its matching release are
    /// events on the same OS pointer device independent of which pane is
    /// active at either moment; see that field's doc for the bug this
    /// avoids.
    ///
    /// Replaces this field's former `Option<PreviousMouseState>` shape
    /// (which was unused): `PreviousMouseState`'s
    /// `FreminalMousePosition` alone is the frame-local carry
    /// `write_input_to_terminal` threads through `InputCarryState`, a
    /// distinct control path from this out-of-frame one — see
    /// [`ImmediateMouseReportState`]'s own doc for why it is a separate
    /// type rather than a reuse. Distinct from
    /// `PaneRenderCache::previous_mouse_state`, which is frame-scoped
    /// render-cache state and must not gain out-of-frame readers.
    pub immediate_mouse_report: ImmediateMouseReportState,

    /// The latest drag motion the out-of-frame hook dropped only because the
    /// frame had not yet recorded whether this pane reported the held press.
    ///
    /// The frame that reports the press delivers it once the press is
    /// `Reported` (`terminal::pty_mouse_report::replay_pending_drag_motion`),
    /// so a pointer that stops right after the first motion still has that
    /// drag position reported. Dropped, undelivered, when the press turns out
    /// unreported, the gesture ends, or the pane's press records are cleared.
    /// Not in [`ImmediateMouseReportState`]: that type is `Eq` and an event
    /// carries `f32` coordinates.
    pub pending_drag_motion: Option<freminal_windowing::PointerMotionEvent>,

    /// The presses the Shift override took while mouse reporting was on, until
    /// their buttons are released.
    ///
    /// While any is held, the press, the drag after it and its release are the
    /// terminal's own and nothing is reported to the application, including the
    /// out-of-frame motion reports. See `terminal::shift_override`.
    pub override_presses: crate::gui::terminal::shift_override::OverridePresses,

    /// The button presses this pane reported to its child and has not yet seen
    /// released. A release is reported only for a press recorded here.
    ///
    /// Per pane because each pane's child has its own report stream: a press
    /// reported to one pane's child says nothing about another's, and a release
    /// that lands in a different pane than its press must not reach it. See
    /// `terminal::reported_presses`.
    pub(in crate::gui) reported_presses: crate::gui::terminal::reported_presses::ReportedPresses,

    /// Current text selection state (anchor, end, `is_selecting`).
    ///
    /// Populated when the user clicks and drags with the primary mouse button
    /// while mouse tracking is off (no mouse-aware TUI application running).
    pub selection: SelectionState,

    /// Pastes awaiting handling by the GUI layer, oldest first.
    ///
    /// Either the windowing layer intercepted a paste shortcut, read the
    /// clipboard, and injected `Event::Paste(text)` (queued here by
    /// `write_input_to_terminal`), or a read the GUI requested for a bound
    /// paste finished (queued here by the clipboard read's completion). Both
    /// append: several can arrive before a frame runs, and none replaces
    /// another. They are drained in `update()`, in order and only while this
    /// pane is the active one, where (unless the guard is bypassed) the smart
    /// paste guard runs with access to the config and the confirm dialog. The
    /// text is already read; nothing reads the clipboard again.
    pub pending_pastes: PendingPastes,

    /// Set of OSC 133 command blocks the user has folded in this pane.
    ///
    /// Folding is a pure view-layer concept — the underlying buffer is
    /// unchanged. The render loop consults this set every frame to skip
    /// the rows in each folded block's range and synthesise a single
    /// placeholder row in their place.
    ///
    /// Only completed blocks (those with an end row recorded by OSC 133 D)
    /// can be folded. The set is keyed by stable `CommandBlockId`, so IDs
    /// for blocks that have since scrolled out of scrollback remain in the
    /// set harmlessly until a fold/unfold action prunes them.
    pub folded_blocks: HashSet<CommandBlockId>,

    // ── Text blink state ─────────────────────────────────────────────
    /// Current position in the 6-tick blink cycle (0–5).
    ///
    /// The cycle advances by one tick every ~167 ms when `has_blinking_text`
    /// is true in the snapshot.  At tick 6 it wraps back to 0.
    ///
    /// Slow blink visibility: `cycle < 3` → visible, `cycle >= 3` → hidden.
    /// Fast blink visibility: `cycle % 2 == 0` → visible, `cycle % 2 == 1` → hidden.
    pub text_blink_cycle: u8,

    /// Timestamp of the last blink-cycle tick.
    ///
    /// When the snapshot's `has_blinking_text` transitions from false to true,
    /// this is set to `Instant::now()` so the first visible phase starts
    /// immediately.
    pub text_blink_last_tick: Instant,

    /// Whether slow-blink text should currently be drawn (derived from cycle).
    pub text_blink_slow_visible: bool,

    /// Whether fast-blink text should currently be drawn (derived from cycle).
    pub text_blink_fast_visible: bool,

    // ── Multi-click tracking ─────────────────────────────────────────
    /// Timestamp of the most-recent primary button press, used to detect
    /// double- and triple-clicks.  `None` until the first click arrives.
    pub last_click_time: Option<Instant>,

    /// Logical cell of the most-recent primary button press, used for
    /// proximity checking in multi-click detection.
    pub last_click_pos: Option<LogicalCell>,

    /// Click multiplicity for the current multi-click sequence.
    ///
    /// - `0` — no sequence: no primary click has been recorded yet, or a
    ///   single click dismissing a selection ended the sequence.
    /// - `1` — single click (normal press-drag-release selection).
    /// - `2` — double click (expand to word boundaries).
    /// - `3` — triple click (expand to line boundaries). The count cycles:
    ///   a click after a triple click is counted as `1` again.
    pub click_count: u8,

    /// Whether the latest primary press could begin a click that moves the
    /// shell's cursor. Decided at the press, read at the release.
    pub prompt_click_press: PromptClickPress,

    /// When this pane last saw its window gain focus. A press soon after it is
    /// the click that focused the window, not one meant for the prompt.
    pub window_focused_at: Option<Instant>,

    // ── Context menu ─────────────────────────────────────────────────
    /// Logical cell of the most-recent right-click that should open the
    /// context menu.
    ///
    /// Set to `Some(coord)` when:
    /// - Mouse tracking is OFF and `PointerButton::Secondary` is pressed, or
    /// - Mouse tracking is ON but Shift is held (escape hatch).
    ///
    /// The widget's `show()` method reads this to decide whether to render
    /// the context menu and to look up the URL under the clicked cell.
    /// Cleared when the context menu closes.
    pub context_menu_cell: Option<LogicalCell>,

    /// Pixel position (in egui window coordinates) where the context menu
    /// should appear.  Captured at the moment of the right-click.
    ///
    /// `Some(pos)` means the menu is open; `None` means it is closed.
    /// Cleared when the user picks a menu item or clicks outside the popup.
    pub context_menu_pos: Option<egui::Pos2>,

    // ── Font zoom ────────────────────────────────────────────────────
    /// Session-only font size delta applied on top of the base font size
    /// from the config.
    ///
    /// The effective font size is `config.font.size + zoom_delta`, clamped
    /// to `[4.0, 96.0]`.  Each tab maintains its own zoom delta so that
    /// zooming in one tab does not affect others.
    ///
    /// `ZoomReset` (Ctrl+0) sets this back to `0.0` (i.e. back to the
    /// config's base font size).  This value is never persisted.
    pub zoom_delta: f32,

    // ── Visual bell ──────────────────────────────────────────────────
    /// Timestamp of the most-recent bell event, used to drive a brief
    /// visual flash overlay.
    ///
    /// `Some(instant)` = bell is active and the flash should be rendered
    /// (fading out over `BELL_FLASH_DURATION`).
    /// `None` = no active bell flash.
    ///
    /// Automatically cleared once the flash duration has elapsed.
    pub bell_since: Option<Instant>,

    // ── Program status ───────────────────────────────────────────────
    /// How much of the pane's program status the user has seen. A `done` or
    /// `error` record at or below it is not badged on the tab. It lives here
    /// because typing into the pane advances it from the input path, which
    /// holds this struct and the snapshot but not the pane.
    pub program_status_ack: crate::gui::program_status_badge::ProgramStatusAck,
    /// Decides when a change in the pane's program status is worth a
    /// notification. Per pane, so its rate limit is per pane.
    pub program_status_watch: crate::gui::program_status_watch::ProgramStatusWatch,

    // ── Cursor trail animation ───────────────────────────────────────
    /// Current visual cursor position (fractional cell coordinates).
    ///
    /// When cursor trail is enabled, this is the interpolated position
    /// between the previous snapshot cursor position and the current one.
    /// Updated each frame by [`Self::update_cursor_animation`].
    pub cursor_visual_col: f32,

    /// Current visual cursor row (fractional cell coordinates).
    pub cursor_visual_row: f32,

    /// The target cursor column (from the latest snapshot).
    ///
    /// When the snapshot's `cursor_pos` differs from this, a new
    /// animation is started.
    pub cursor_target_col: f32,

    /// The target cursor row (from the latest snapshot).
    pub cursor_target_row: f32,

    /// Timestamp of the last animation frame, used to compute delta time
    /// for exponential decay interpolation.
    ///
    /// `Some(instant)` = cursor was animating on the previous frame.
    /// `None` = cursor is at rest or trail was just enabled (first frame
    /// will record the timestamp without moving the cursor).
    pub cursor_last_frame: Option<Instant>,

    /// egui-input-clock anchor for the cursor blink phase.
    ///
    /// The blink phase is normally derived from the global wall clock
    /// (`ui.input().time`), shared by all panes. When a pane *becomes* the
    /// active/visible pane, its cursor must appear immediately rather than
    /// inheriting whatever half of the global blink cycle happens to be
    /// current (which could leave a freshly-focused or freshly-revealed pane's
    /// cursor invisible for up to one blink interval). Re-basing the phase to
    /// the activation time makes the cursor start in the visible half. `None`
    /// uses the global phase (steady state — once the first full cycle has
    /// elapsed the anchored and global phases are indistinguishable).
    pub cursor_blink_anchor: Option<f64>,

    /// Set by the GUI when this pane becomes the active pane of the active tab
    /// (a pane switch or a tab switch). Consumed on the next render, where the
    /// egui input clock is available: [`Self::cursor_blink_anchor`] is set to
    /// the current time so the cursor is immediately visible. Decoupling the
    /// *request* (activation, GUI event time) from the *capture* (next render,
    /// when `ui.input().time` exists) avoids needing the clock at activation
    /// time and works uniformly for panes that were not being rendered (an
    /// inactive tab's pane).
    pub cursor_blink_reset_pending: bool,

    // ── Search overlay ───────────────────────────────────────────────
    /// Search overlay state: open/closed, query, matches, navigation.
    ///
    /// All search interaction is GUI-local and never touches the PTY thread.
    pub search_state: SearchState,

    // ── Quick Command History palette ──────────────────
    /// Quick Command History palette state: open/closed, query, selection.
    ///
    /// All palette interaction is GUI-local. The palette draws from the
    /// owning pane's `history_seed` (shell-history seed file) and
    /// `recent_commands` (live OSC 133 captures) at render time.
    pub command_history: CommandHistoryState,

    /// Which of the pane's search bar and command-history list was opened
    /// last, or clicked since while the pane was unfocused. When both are
    /// open, that one has the keyboard.
    pub(super) last_opened_surface: PaneSurface,

    // ── Kitty animated image playback ──────────────────
    /// Per-image animation playback clocks (GUI-side, ephemeral), keyed by
    /// screen and image id: the two screens of a pane may hold the same id, and
    /// each image plays from its own clock. Absent for still images / images
    /// not yet seen animating.
    image_anim_clocks: HashMap<ImageKey, ImageAnimationClock>,

    // ── Selection commit edge flag ───────────────────────
    /// Per-frame edge flag: set when a mouse-release finalizes a
    /// non-empty selection, consumed (and reset) by the content-changed
    /// auto-clear in `show()` to prevent that auto-clear from wiping a
    /// just-committed selection on a frame where PTY output also arrived.
    /// This is distinct from `selection.is_selecting`,
    /// which is already `false` by the time the release branch runs.
    pub selection_committed_this_frame: bool,

    /// The clipboard copy waiting for the PTY thread's reply, if any.
    ///
    /// Registered where an `ExtractSelection` request is sent and completed by
    /// a later frame's non-blocking receive, so the GUI thread never waits for
    /// the reply.
    pub copy_request: CopyTracker,

    /// The newest reflow generation this pane's held row anchors are numbered
    /// in: the selection, the last click, the context-menu cell and the
    /// selection held by an in-flight copy.
    ///
    /// A width-changing resize renumbers the buffer's rows. The frame
    /// translates the anchors through every reflow it has not yet applied
    /// (`panes::reflow_anchors::follow_reflow`) and records the generation it
    /// reached here. Copy requests are tagged with it so the PTY thread
    /// translates the rows through anything newer.
    pub applied_reflow: ReflowGeneration,

    /// The id the next [`InputEvent::ResolveSelectionUnit`] request takes.
    ///
    /// One counter per pane that only moves forward, so a selection that is
    /// cleared and remade never reuses the id of a request still in flight.
    ///
    /// [`InputEvent::ResolveSelectionUnit`]: freminal_terminal_emulator::io::InputEvent::ResolveSelectionUnit
    next_unit_request: UnitRequestId,
}

/// Whether a settled selection that grew still has to be offered to PRIMARY.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PrimaryOffer {
    /// Nothing is owed.
    #[default]
    Settled,
    /// The selection changed after it settled and should be offered again.
    Owed,
}

/// How long after its window gains focus a press is still the click that
/// focused it: one and a half double-click intervals.
fn focus_click_grace() -> Duration {
    DOUBLE_CLICK_TIMEOUT + DOUBLE_CLICK_TIMEOUT / 2
}

/// Whether a moment is within the grace after the window gained focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusGrace {
    /// The window gained focus too recently for a click to be told apart from
    /// the click that focused it.
    Within,
    /// The window has had focus long enough, or has not been seen gaining it.
    Elapsed,
}

/// Whether a primary press could begin a click that moves the shell's cursor.
///
/// A press that held a modifier, or that landed right after the window gained
/// focus, never does; the release still has the rest of the click to check.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PromptClickPress {
    /// The press may begin a prompt click.
    Eligible,
    /// The press may not.
    #[default]
    Ineligible,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            scroll_offset: 0,
            mouse_position: None,
            last_sent_size: (0, 0),
            last_sent_cell_px: (0, 0),
            previous_key: None,
            previous_scroll_amount: 0.0,
            zoom_wheel: ZoomWheelAccumulator::default(),
            immediate_mouse_report: ImmediateMouseReportState::default(),
            pending_drag_motion: None,
            override_presses: crate::gui::terminal::shift_override::OverridePresses::default(),
            reported_presses: crate::gui::terminal::reported_presses::ReportedPresses::default(),
            selection: SelectionState::default(),
            pending_pastes: PendingPastes::default(),
            folded_blocks: HashSet::new(),
            text_blink_cycle: 0,
            text_blink_last_tick: Instant::now(),
            text_blink_slow_visible: true,
            text_blink_fast_visible: true,
            last_click_time: None,
            last_click_pos: None,
            click_count: 0,
            prompt_click_press: PromptClickPress::Ineligible,
            window_focused_at: None,
            context_menu_cell: None,
            context_menu_pos: None,
            zoom_delta: 0.0,
            bell_since: None,
            program_status_ack: crate::gui::program_status_badge::ProgramStatusAck::default(),
            program_status_watch: crate::gui::program_status_watch::ProgramStatusWatch::default(),
            cursor_visual_col: 0.0,
            cursor_visual_row: 0.0,
            cursor_target_col: 0.0,
            cursor_target_row: 0.0,
            cursor_last_frame: None,
            cursor_blink_anchor: None,
            cursor_blink_reset_pending: true,
            search_state: SearchState::default(),
            command_history: CommandHistoryState::default(),
            last_opened_surface: PaneSurface::default(),
            image_anim_clocks: HashMap::new(),
            selection_committed_this_frame: false,
            copy_request: CopyTracker::default(),
            applied_reflow: ReflowGeneration::ZERO,
            next_unit_request: UnitRequestId::FIRST,
        }
    }
}

impl ViewState {
    /// Create a new `ViewState` with all fields at their default (live-bottom)
    /// values.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The id for a new unit request: never one this pane handed out before.
    pub const fn issue_unit_request(&mut self) -> UnitRequestId {
        let id = self.next_unit_request;
        self.next_unit_request = id.next();
        id
    }

    // ── Resize debounce ───────────────────────────────────────────────

    /// How the pane's size, a `grid` of character cells on cells of `cell_px`
    /// pixels, differs from what was last sent to its PTY thread.
    #[must_use]
    pub fn pane_size_change(
        &self,
        grid: (usize, usize),
        cell_px: (usize, usize),
    ) -> PaneSizeChange {
        if grid != self.last_sent_size {
            PaneSizeChange::Grid
        } else if cell_px != self.last_sent_cell_px {
            PaneSizeChange::CellSizeOnly
        } else {
            PaneSizeChange::Unchanged
        }
    }

    /// Record that a resize to `grid` on cells of `cell_px` pixels was sent.
    pub const fn record_sent_size(&mut self, grid: (usize, usize), cell_px: (usize, usize)) {
        self.last_sent_size = grid;
        self.last_sent_cell_px = cell_px;
    }

    /// Forget what was sent, so the next frame sends the pane's size again
    /// whatever it is (a layout change that moves every pane).
    pub const fn forget_sent_size(&mut self) {
        self.last_sent_size = (0, 0);
        self.last_sent_cell_px = (0, 0);
    }

    /// Forget every press this pane reported, and the drag motion held for
    /// the press the frame had not yet recorded: for a gesture whose release
    /// can no longer be paired (a suppressed frame, focus loss, a pane that is
    /// not shown). A held motion belongs to a press that is no longer
    /// recorded, so it goes with the records.
    ///
    /// Returns the releases the program is still owed for those presses; the
    /// caller sends them (`pty_mouse_report::release_forgotten_presses`),
    /// since the real releases will no longer be paired.
    #[must_use]
    pub(in crate::gui) const fn forget_reported_presses(
        &mut self,
    ) -> crate::gui::terminal::reported_presses::OwedReleases {
        self.pending_drag_motion = None;
        self.reported_presses.take_owed()
    }

    // ── Command-block folding (OSC 133) ───────────────────────────────

    /// Returns `true` if `id` is currently folded.
    #[must_use]
    pub fn is_folded(&self, id: CommandBlockId) -> bool {
        self.folded_blocks.contains(&id)
    }

    /// Fold a single block. Clears any active selection because the row
    /// indices the selection refers to may no longer be visible after the
    /// fold collapses rows.
    ///
    /// The caller is responsible for ensuring `id` refers to a completed
    /// block; this method does not validate against the snapshot.
    pub fn fold(&mut self, id: CommandBlockId) {
        if self.folded_blocks.insert(id) {
            self.selection.clear();
        }
    }

    /// Unfold a single block. Clears the active selection on a state change
    /// for the same reason as [`fold`](Self::fold).
    pub fn unfold(&mut self, id: CommandBlockId) {
        if self.folded_blocks.remove(&id) {
            self.selection.clear();
        }
    }

    /// Toggle a block's fold state. Returns the new state (`true` = folded).
    pub fn toggle_fold(&mut self, id: CommandBlockId) -> bool {
        if self.folded_blocks.remove(&id) {
            self.selection.clear();
            false
        } else {
            self.folded_blocks.insert(id);
            self.selection.clear();
            true
        }
    }

    /// Fold every completed block in `blocks`. Blocks with no end row
    /// (running ones, and ones finished on the alternate screen) are skipped.
    pub fn fold_all<'a, I>(&mut self, blocks: I)
    where
        I: IntoIterator<Item = &'a freminal_common::buffer_states::command_block::CommandBlock>,
    {
        let before = self.folded_blocks.len();
        for block in blocks {
            if block.end_row.is_some() {
                self.folded_blocks.insert(block.id);
            }
        }
        if self.folded_blocks.len() != before {
            self.selection.clear();
        }
    }

    /// Unfold every currently folded block.
    pub fn unfold_all(&mut self) {
        if !self.folded_blocks.is_empty() {
            self.folded_blocks.clear();
            self.selection.clear();
        }
    }

    // ── Font zoom helpers ────────────────────────────────────────────

    /// Minimum allowed effective font size (points).
    const MIN_FONT_SIZE: f32 = 4.0;

    /// Maximum allowed effective font size (points).
    const MAX_FONT_SIZE: f32 = 96.0;

    /// Compute the effective font size for this tab.
    ///
    /// The effective size is `base_size + zoom_delta`, clamped to
    /// `[4.0, 96.0]`.  `base_size` is the config's `font.size`.
    #[must_use]
    pub fn effective_font_size(&self, base_size: f32) -> f32 {
        (base_size + self.zoom_delta).clamp(Self::MIN_FONT_SIZE, Self::MAX_FONT_SIZE)
    }

    /// Adjust the zoom delta by `step` points, clamping the effective size.
    ///
    /// After clamping, the zoom delta is back-derived so that
    /// `base + zoom_delta` equals the clamped effective size exactly.
    pub fn adjust_zoom(&mut self, base_size: f32, step: f32) {
        let effective =
            (base_size + self.zoom_delta + step).clamp(Self::MIN_FONT_SIZE, Self::MAX_FONT_SIZE);
        self.zoom_delta = effective - base_size;
    }

    /// Reset the zoom delta to zero (back to the config's base font size).
    pub const fn reset_zoom(&mut self) {
        self.zoom_delta = 0.0;
    }

    // ── Cursor trail animation ───────────────────────────────────────

    /// Update the cursor animation state for this frame.
    ///
    /// `target_col` and `target_row` come from the snapshot's `cursor_pos`.
    /// `trail_enabled` is the config flag; when `false`, the visual position
    /// snaps instantly to the target.  `duration` controls the speed of the
    /// exponential decay: approximately 95% of the remaining distance is
    /// covered in `duration` (tau = duration / 3).  Every cursor movement
    /// — including single-column typing — produces a visible glide.
    ///
    /// Returns `true` if the animation is still in progress (i.e. the caller
    /// should `request_repaint()` to continue driving it).
    pub fn update_cursor_animation(
        &mut self,
        target_col: f32,
        target_row: f32,
        trail_enabled: bool,
        duration: Duration,
    ) -> bool {
        /// Distance (in cells) below which the visual position snaps to the
        /// target rather than continuing to interpolate.
        const SNAP_THRESHOLD: f32 = 0.01;

        self.cursor_target_col = target_col;
        self.cursor_target_row = target_row;

        if !trail_enabled {
            // Snap instantly — no animation.
            self.cursor_visual_col = target_col;
            self.cursor_visual_row = target_row;
            self.cursor_last_frame = None;
            return false;
        }

        // First observation: snap visual to target so we don't glide
        // from (0,0) on startup.  Record the timestamp so subsequent
        // target changes will animate normally.
        if self.cursor_last_frame.is_none() {
            self.cursor_visual_col = target_col;
            self.cursor_visual_row = target_row;
            self.cursor_last_frame = Some(Instant::now());
            return false;
        }

        let dx = self.cursor_target_col - self.cursor_visual_col;
        let dy = self.cursor_target_row - self.cursor_visual_row;

        // Close enough — snap to target and stop animating.
        if dx.abs() < SNAP_THRESHOLD && dy.abs() < SNAP_THRESHOLD {
            self.cursor_visual_col = self.cursor_target_col;
            self.cursor_visual_row = self.cursor_target_row;
            return false;
        }

        let now = Instant::now();
        // `cursor_last_frame` is always `Some` here — the `None` case
        // was handled by the first-observation snap above.  The
        // `unwrap_or` is a defensive fallback that can never fire.
        let dt = now.duration_since(self.cursor_last_frame.unwrap_or(now));
        self.cursor_last_frame = Some(now);

        // Exponential decay: ~95% of distance covered in `duration`.
        // tau = duration / 3  →  e^(-3) ≈ 0.05  →  95% convergence.
        let tau = duration.as_secs_f32() / 3.0;
        if tau < f32::EPSILON {
            // Zero duration — snap immediately.
            self.cursor_visual_col = self.cursor_target_col;
            self.cursor_visual_row = self.cursor_target_row;
            self.cursor_last_frame = None;
            return false;
        }

        let factor = 1.0_f32 - (-dt.as_secs_f32() / tau).exp();
        self.cursor_visual_col = dx.mul_add(factor, self.cursor_visual_col);
        self.cursor_visual_row = dy.mul_add(factor, self.cursor_visual_row);

        true
    }

    /// Place the cursor at its target with no animation.
    ///
    /// The counterpart of [`Self::update_cursor_animation`] for a cursor that
    /// is not focused: an inactive pane or an unfocused window draws a steady
    /// cursor, so a trail gliding toward it would only keep waking the
    /// repaint scheduler. The visual position is set equal to the target and
    /// the last-frame timestamp is cleared, so the first focused observation
    /// afterwards snaps to its target rather than gliding from a stale spot.
    ///
    /// Always returns `false` (never animating), matching the return type of
    /// [`Self::update_cursor_animation`].
    pub const fn snap_cursor_animation(&mut self, target_col: f32, target_row: f32) -> bool {
        self.cursor_target_col = target_col;
        self.cursor_target_row = target_row;
        self.cursor_visual_col = target_col;
        self.cursor_visual_row = target_row;
        self.cursor_last_frame = None;
        false
    }

    /// Advance the text blink cycle if enough time has elapsed.
    ///
    /// Called from `update()` every frame when `has_blinking_text` is true.
    /// Returns `true` if the visibility flags changed (i.e. the caller should
    /// repaint).
    pub fn tick_text_blink(&mut self) -> bool {
        let now = Instant::now();
        let elapsed = now.duration_since(self.text_blink_last_tick);

        if elapsed < TEXT_BLINK_TICK_DURATION {
            return false;
        }

        // Advance by the number of ticks elapsed (normally 1, but could be
        // more if the frame rate dropped below the tick rate).
        // `as_millis()` returns `u128`; conv2 has no `ValueFrom<u128>`, so we
        // first narrow to `u64` via `try_from` (infallible for any realistic
        // duration), then use `approx_as` for the final `u64 → u8` step.
        let raw_u128 = elapsed.as_millis() / TEXT_BLINK_TICK_DURATION.as_millis() % 6;
        let ticks = u64::try_from(raw_u128)
            .unwrap_or(0)
            .approx_as::<u8>()
            .unwrap_or(0);
        self.text_blink_cycle = (self.text_blink_cycle + ticks) % 6;
        self.text_blink_last_tick = now;

        let old_slow = self.text_blink_slow_visible;
        let old_fast = self.text_blink_fast_visible;

        self.text_blink_slow_visible = self.text_blink_cycle < 3;
        self.text_blink_fast_visible = self.text_blink_cycle.is_multiple_of(2);

        old_slow != self.text_blink_slow_visible || old_fast != self.text_blink_fast_visible
    }

    /// Reset the text blink cycle to the beginning (both slow and fast
    /// visible).  Called when `has_blinking_text` transitions from false
    /// to true.
    pub fn reset_text_blink(&mut self) {
        self.text_blink_cycle = 0;
        self.text_blink_last_tick = Instant::now();
        self.text_blink_slow_visible = true;
        self.text_blink_fast_visible = true;
    }

    /// Compute the visibility for a given blink cycle value.
    ///
    /// Returns `(slow_visible, fast_visible)`.
    /// Useful for testing the mapping without an `Instant` dependency.
    #[must_use]
    pub const fn blink_visibility_for_cycle(cycle: u8) -> (bool, bool) {
        (cycle < 3, cycle.is_multiple_of(2))
    }

    /// Record a primary button press at `coord` occurring at `now`, updating
    /// the multi-click sequence counter.
    ///
    /// Rules:
    /// - If there is a previous click within `DOUBLE_CLICK_TIMEOUT` **and**
    ///   within `DOUBLE_CLICK_MAX_CELL_DISTANCE` cells on each axis, the
    ///   count is incremented, and a click after a triple click cycles back
    ///   to 1 (xterm maps the count through its `on2Clicks`..`on5Clicks`
    ///   table modulo the number configured, `EvalSelectUnit`; kitty empties
    ///   its click queue after a third press, `add_press` in mouse.c).
    /// - Otherwise the count resets to 1.
    ///
    /// The press handler adds one rule on top: a single click over an
    /// existing selection only dismisses it and ends the sequence. So a
    /// fourth quick click over a line selection is a single click that
    /// dismisses it, the fifth is a single click again, and the sixth is a
    /// double click. xterm and kitty go character, word, line, character,
    /// word, line; the dismiss-only single click shifts freminal's cycle by
    /// one.
    ///
    /// Returns the new `click_count` so the caller can branch on single /
    /// double / triple click behaviour.
    pub fn register_click(&mut self, coord: LogicalCell, now: Instant) -> u8 {
        let is_multi = match (self.last_click_time, self.last_click_pos) {
            (Some(prev_time), Some(prev_pos)) => {
                let elapsed = now.duration_since(prev_time);
                let col_dist = coord.col.abs_diff(prev_pos.col);
                // Clicks in different row namespaces have no distance, so
                // they cannot be part of one multi-click sequence.
                let row_dist = coord.row_distance(prev_pos);
                elapsed <= DOUBLE_CLICK_TIMEOUT
                    && col_dist <= DOUBLE_CLICK_MAX_CELL_DISTANCE
                    && row_dist.is_some_and(|d| d <= DOUBLE_CLICK_MAX_CELL_DISTANCE)
            }
            _ => false,
        };

        if is_multi {
            self.click_count = if self.click_count >= 3 {
                1
            } else {
                self.click_count + 1
            };
        } else {
            self.click_count = 1;
        }

        self.last_click_time = Some(now);
        self.last_click_pos = Some(coord);
        self.click_count
    }

    /// Record the window gaining focus at `now`.
    pub const fn note_window_focus_gained(&mut self, now: Instant) {
        self.window_focused_at = Some(now);
    }

    /// Whether `now` is within one and a half double-click intervals of the
    /// window gaining focus, which is how long the click that focused it may
    /// still be arriving.
    #[must_use]
    pub fn focus_grace_at(&self, now: Instant) -> FocusGrace {
        match self.window_focused_at {
            Some(at) if now.saturating_duration_since(at) < focus_click_grace() => {
                FocusGrace::Within
            }
            _ => FocusGrace::Elapsed,
        }
    }

    /// Decide at `now` whether a primary press made with `modifiers` could
    /// begin a click that moves the shell's cursor.
    ///
    /// Not when a modifier is held, and not within one and a half
    /// double-click intervals of the window gaining focus, which is how long
    /// the click that focused it may still be arriving.
    pub fn note_primary_press(&mut self, modifiers: egui::Modifiers, now: Instant) {
        self.prompt_click_press =
            if modifiers.is_none() && self.focus_grace_at(now) == FocusGrace::Elapsed {
                PromptClickPress::Eligible
            } else {
                PromptClickPress::Ineligible
            };
    }

    // ── Kitty animated image playback ──────────────────

    /// The 1-based frame currently selected for image `id` on `screen`, or `1`
    /// if there is no playback clock for it (still image, or not seen
    /// animating yet).
    #[must_use]
    pub fn selected_frame(&self, screen: BufferType, id: u64) -> u32 {
        self.image_anim_clocks
            .get(&ImageKey::new(screen, id))
            .map_or(1, |clock| clock.current_frame)
    }

    /// Advance the wall-clock animation cursor for every currently-visible
    /// animated image, and return the set of image ids whose displayed frame
    /// changed this tick (so the caller can refresh their pixels + repaint)
    /// plus the shortest duration until the next frame is due (for repaint
    /// scheduling).
    ///
    /// `images` is the snapshot's image map for this frame and `screen` is
    /// the snapshot's active screen, which the map belongs to. Still images
    /// and stopped animations are left alone. Clocks for images no longer
    /// present (or no longer animated) are pruned, and so are the clocks of
    /// the other screen: after a screen switch the other screen's image of the
    /// same id starts from a fresh clock, never from the previous screen's
    /// frame or loop count, and a switch back starts fresh again.
    ///
    /// A running animation advances **at most one frame per tick**, however
    /// long ago the frame started: after a suspend there is no catch-up burst.
    /// The step skips gapless frames (a stored gap of `0`, which includes the
    /// root frame until a gap is set for it), so one tick lands on the next
    /// frame that has a gap. An animation whose frames are all gapless has
    /// nowhere to go and holds. The scan is bounded by the frame count.
    pub fn tick_image_animations(
        &mut self,
        screen: BufferType,
        images: &HashMap<u64, Arc<InlineImage>>,
    ) -> ImageAnimationTick {
        let now = Instant::now();

        // Prune clocks for images that vanished, are no longer animated, or
        // belong to the screen that is not showing.
        self.image_anim_clocks.retain(|key, _| {
            key.screen == screen && images.get(&key.id).is_some_and(|img| img.is_animated())
        });

        // Else the map grows from empty on the first tick of a view or screen; bounded by the visible images.
        self.image_anim_clocks.reserve(images.len());

        let mut changed = Vec::new();
        let mut next_due: Option<Duration> = None;

        for (id, img) in images {
            if !img.is_animated() {
                continue;
            }
            // Borrowed, not copied: the control carries the deletion history
            // and is far larger than the few fields a tick reads.
            let control = &img.animation;
            // `frame_count()` is always >= 2 here (is_animated() is true).
            let frame_count = img.frame_count().value_as::<u32>().unwrap_or(u32::MAX);

            let clock = self
                .image_anim_clocks
                .entry(ImageKey::new(screen, *id))
                .or_insert_with(|| ImageAnimationClock::new(now));

            let mut moved = clock.apply_control_events(control, frame_count, now);

            if !matches!(control.run_mode, AnimationRunMode::Stopped) {
                let gap = frame_gap(img, clock.current_frame);
                let outcome = clock.advance(img, control, frame_count, gap, now);
                moved |= outcome == PlaybackOutcome::Advanced;
                let remaining = match outcome {
                    // The frame did not change, so the time left is already known.
                    PlaybackOutcome::Waiting(left) => Some(left),
                    PlaybackOutcome::Advanced => Some(
                        frame_gap(img, clock.current_frame)
                            .saturating_sub(now.saturating_duration_since(clock.frame_started)),
                    ),
                    PlaybackOutcome::Holding => None,
                };
                if let Some(left) = remaining {
                    let left = left.max(Duration::from_millis(1));
                    next_due = Some(next_due.map_or(left, |d| d.min(left)));
                }
            }

            if moved {
                changed.push(*id);
            }
        }

        ImageAnimationTick { changed, next_due }
    }

    /// Test-only helper: seed a primary-screen playback clock directly with a
    /// back-dated `frame_started`, so tests can deterministically exercise wall-clock
    /// advancement without real `sleep`s (see `flaky-tests-are-bugs`).
    #[cfg(test)]
    pub(crate) fn seed_anim_clock_for_test(
        &mut self,
        id: u64,
        current_frame: u32,
        started_ago: Duration,
        loops_done: u32,
    ) {
        self.image_anim_clocks.insert(
            ImageKey::new(BufferType::Primary, id),
            ImageAnimationClock {
                current_frame,
                frame_started: Instant::now()
                    .checked_sub(started_ago)
                    .unwrap_or_else(Instant::now),
                loops_done,
                seen_seek: 0,
                seen_loop_reset: 0,
                seen_deletion: 0,
            },
        );
    }
}

/// The gap after `frame_1based` of `img`, exactly as stored. A frame whose
/// stored gap is `0` is gapless: playback skips it, so it has no duration
/// here either. The 40 ms default for a new frame is applied where the frame
/// is created, not here.
fn frame_gap(img: &InlineImage, frame_1based: u32) -> Duration {
    let raw = if frame_1based <= 1 {
        img.root_gap_ms
    } else {
        usize::try_from(frame_1based - 2)
            .ok()
            .and_then(|idx| img.frames.get(idx))
            .map_or(0, |frame| frame.gap_ms)
    };
    Duration::from_millis(u64::from(raw))
}

/// The first frame after `from` that has a gap, searching forward to the last
/// frame and then wrapping around to the start (including `from` itself).
/// `None` if no frame has a gap. At most `frame_count` frames are examined.
fn next_gapful_frame(img: &InlineImage, from: u32, frame_count: u32) -> Option<FrameStep> {
    let has_gap = |frame: &u32| !frame_gap(img, *frame).is_zero();
    (from.saturating_add(1)..=frame_count)
        .find(has_gap)
        .map(FrameStep::Forward)
        .or_else(|| {
            (1..=from.min(frame_count))
                .find(has_gap)
                .map(FrameStep::Wrapped)
        })
}

/// Walk `visible_chars` and collect all displayable cells for `screen_row`.
///
/// Returns a `Vec<(start_display_col, column_span, TChar)>` for each
/// character in the row.  `TChar::NewLine` entries are skipped (they act as
/// row delimiters, not content).
///
/// `visible_widths` is the snapshot's per-entry column span, parallel to
/// `visible_chars`.  A stored span of 0 on a content entry is treated as 1 so
/// every cell keeps a column of its own; an entry missing from a short slice
/// also counts as 1 (a caller bug, caught by a debug assertion).
///
/// Returns an empty `Vec` if `screen_row` is beyond the available data.
fn collect_row_cells(
    visible_chars: &[TChar],
    visible_widths: &[u8],
    screen_row: usize,
) -> Vec<(usize, usize, TChar)> {
    collect_row_cells_at(visible_chars, visible_widths, &[], screen_row)
}

/// [`collect_row_cells`] with the row found through `row_offsets`, the
/// snapshot's flat index of each row's first entry, instead of a scan from the
/// start of `visible_chars`.
///
/// The cost is the row's own length, whichever row it is. An empty
/// `row_offsets` (a snapshot built without them) falls back to the scan; a row
/// the table does not name yields no cells.
pub(crate) fn collect_row_cells_at(
    visible_chars: &[TChar],
    visible_widths: &[u8],
    row_offsets: &[usize],
    screen_row: usize,
) -> Vec<(usize, usize, TChar)> {
    debug_assert_eq!(
        visible_chars.len(),
        visible_widths.len(),
        "visible_widths must be parallel to visible_chars"
    );
    let mut idx: usize = 0;
    if row_offsets.is_empty() {
        // Advance past all preceding rows.
        let mut current_row: usize = 0;
        while current_row < screen_row {
            if idx >= visible_chars.len() {
                return Vec::new();
            }
            if matches!(visible_chars[idx], TChar::NewLine) {
                current_row += 1;
            }
            idx += 1;
        }
    } else {
        match row_offsets.get(screen_row) {
            Some(&start) if start <= visible_chars.len() => idx = start,
            _ => return Vec::new(),
        }
    }

    // Collect cells for this row until the next NewLine or end of slice.
    let mut cells = Vec::new();
    let mut display_col: usize = 0;
    while idx < visible_chars.len() {
        if matches!(visible_chars[idx], TChar::NewLine) {
            break;
        }
        // Treat a zero span as one column to avoid degenerate column offsets.
        let w = visible_widths
            .get(idx)
            .copied()
            .map_or(1, usize::from)
            .max(1);
        cells.push((display_col, w, visible_chars[idx]));
        display_col += w;
        idx += 1;
    }
    cells
}

/// Find the display-column boundaries of the entire visual line at
/// `screen_row` in `visible_chars`.
///
/// `visible_chars` is the flat terminal character buffer (from
/// `TerminalSnapshot::visible_chars`), using `TChar::NewLine` as a row
/// separator, and `visible_widths` its parallel column spans (from
/// `TerminalSnapshot::visible_widths`).  `screen_row` is **screen-relative**
/// (0 = first visible row).
///
/// Returns `(0, last_col)` where `last_col` is the last occupied display
/// column in the row (inclusive).  Returns `(0, 0)` for an empty row.
pub(crate) fn line_boundaries(
    visible_chars: &[TChar],
    visible_widths: &[u8],
    screen_row: usize,
) -> (usize, usize) {
    let cells = collect_row_cells(visible_chars, visible_widths, screen_row);
    if cells.is_empty() {
        return (0, 0);
    }
    let last = cells.len() - 1;
    (0, cells[last].0 + cells[last].1 - 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::test_support::natural_widths;
    use freminal_common::buffer_states::cluster_table::ClusterTableView;
    use freminal_common::buffer_states::command_block::{CommandBlock, CommandBlockId};
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_common::buffer_states::row_number::RowNumber;
    use proptest::prelude::*;
    use proptest::test_runner::{RngAlgorithm, TestRng, TestRunner};

    fn paste(text: &str, guard_mode: PasteGuardMode) -> PendingPaste {
        PendingPaste {
            text: text.to_owned(),
            guard_mode,
            origin: PasteOrigin::Requested,
            audience: PasteAudience::everyone(),
        }
    }

    #[test]
    fn pushed_pastes_come_out_oldest_first_each_with_its_own_mode() {
        let mut queue = PendingPastes::default();
        assert!(queue.is_empty());
        assert_eq!(
            queue.push(paste("a", PasteGuardMode::Bypassed)),
            PasteQueued::Queued
        );
        assert_eq!(
            queue.push(paste("b", PasteGuardMode::Enforced)),
            PasteQueued::Queued
        );
        assert_eq!(queue.len(), 2);

        let first = queue.pop_front().expect("first");
        assert_eq!(
            (first.text.as_str(), first.guard_mode),
            ("a", PasteGuardMode::Bypassed)
        );
        let second = queue.pop_front().expect("second");
        assert_eq!(
            (second.text.as_str(), second.guard_mode),
            ("b", PasteGuardMode::Enforced)
        );
        assert!(queue.pop_front().is_none());
    }

    #[test]
    fn a_paste_past_the_bound_is_dropped_and_the_first_ones_are_kept() {
        let mut queue = PendingPastes::default();
        for n in 0..MAX_QUEUED_PASTES {
            assert_eq!(
                queue.push(paste(&n.to_string(), PasteGuardMode::Enforced)),
                PasteQueued::Queued
            );
        }

        assert_eq!(
            queue.push(paste("one too many", PasteGuardMode::Enforced)),
            PasteQueued::DroppedQueueFull
        );
        assert_eq!(queue.len(), MAX_QUEUED_PASTES);
        for n in 0..MAX_QUEUED_PASTES {
            assert_eq!(queue.pop_front().expect("kept").text, n.to_string());
        }
        assert!(queue.is_empty());

        // Draining makes room again.
        assert_eq!(
            queue.push(paste("later", PasteGuardMode::Enforced)),
            PasteQueued::Queued
        );
    }

    // ── Resize debounce ────────────────────────────────────────────────

    #[test]
    fn a_new_pane_has_sent_nothing_so_any_size_is_a_grid_change() {
        let view = ViewState::new();
        assert_eq!(
            view.pane_size_change((80, 24), (8, 16)),
            PaneSizeChange::Grid
        );
    }

    #[test]
    fn the_size_last_sent_is_unchanged() {
        let mut view = ViewState::new();
        view.record_sent_size((80, 24), (8, 16));
        assert_eq!(
            view.pane_size_change((80, 24), (8, 16)),
            PaneSizeChange::Unchanged
        );
    }

    #[test]
    fn a_new_cell_size_on_the_same_grid_is_a_cell_size_change_only() {
        let mut view = ViewState::new();
        view.record_sent_size((80, 24), (8, 16));
        assert_eq!(
            view.pane_size_change((80, 24), (9, 18)),
            PaneSizeChange::CellSizeOnly
        );
        assert_eq!(
            view.pane_size_change((80, 24), (8, 17)),
            PaneSizeChange::CellSizeOnly
        );
    }

    #[test]
    fn a_new_grid_is_a_grid_change_whatever_the_cell_size_did() {
        let mut view = ViewState::new();
        view.record_sent_size((80, 24), (8, 16));
        assert_eq!(
            view.pane_size_change((81, 24), (8, 16)),
            PaneSizeChange::Grid
        );
        assert_eq!(
            view.pane_size_change((81, 25), (9, 18)),
            PaneSizeChange::Grid
        );
    }

    #[test]
    fn forgetting_the_sent_size_resets_the_grid_and_the_cell_size_together() {
        let mut view = ViewState::new();
        view.record_sent_size((80, 24), (8, 16));
        view.forget_sent_size();
        assert_eq!(view.last_sent_size, (0, 0));
        assert_eq!(view.last_sent_cell_px, (0, 0));
        assert_eq!(
            view.pane_size_change((80, 24), (8, 16)),
            PaneSizeChange::Grid,
            "the next frame sends again"
        );
    }

    #[test]
    fn zoom_wheel_returns_whole_notches_and_keeps_the_remainder() {
        let mut acc = ZoomWheelAccumulator::default();
        assert_eq!(acc.push(0.5), 0);
        assert_eq!(acc.push(0.75), 1, "1.25 notches: one now, 0.25 kept");
        assert_eq!(acc.push(0.75), 1, "1.0 notches exactly");
        assert_eq!(acc.push(-2.5), -2, "downward: sign preserved");
        assert_eq!(
            acc.push(-0.5),
            -1,
            "the downward remainder of -0.5 is kept and completes a notch"
        );
    }

    #[test]
    fn zoom_wheel_reversal_and_reset_drop_the_remainder() {
        let mut acc = ZoomWheelAccumulator::default();
        assert_eq!(acc.push(0.75), 0);
        assert_eq!(acc.push(-0.5), 0, "reversed: starts again at -0.5");
        assert_eq!(acc.push(-0.5), -1);

        assert_eq!(acc.push(0.75), 0);
        acc.reset();
        assert_eq!(acc.push(0.25), 0, "reset: 0.25, not 1.0");
    }

    #[test]
    fn zoom_wheel_ignores_non_finite_input() {
        let mut acc = ZoomWheelAccumulator::default();
        assert_eq!(acc.push(f32::NAN), 0);
        assert_eq!(acc.push(f32::INFINITY), 0);
        assert_eq!(acc.push(1.0), 1, "the accumulator is not poisoned");
    }

    // ── Command-block folding ──────────────────────────────────────────

    /// A row number for an index-valued test fixture (base 0, so number ==
    /// index).
    fn rn(n: usize) -> RowNumber {
        RowNumber::new(u64::try_from(n).unwrap())
    }

    fn make_block(
        id: u64,
        prompt: usize,
        cmd_start: Option<usize>,
        end: Option<usize>,
    ) -> CommandBlock {
        let mut b = CommandBlock::new_running(rn(prompt), None, MarkerKey::freminal(""));
        b.id = CommandBlockId(id);
        b.command_start_row = cmd_start.map(rn);
        b.end_row = end.map(rn);
        b
    }

    #[test]
    fn fold_unfold_roundtrip() {
        let mut vs = ViewState::new();
        let id = CommandBlockId(1);
        assert!(!vs.is_folded(id));
        vs.fold(id);
        assert!(vs.is_folded(id));
        vs.unfold(id);
        assert!(!vs.is_folded(id));
    }

    #[test]
    fn toggle_fold_returns_new_state() {
        let mut vs = ViewState::new();
        let id = CommandBlockId(7);
        assert!(vs.toggle_fold(id));
        assert!(vs.is_folded(id));
        assert!(!vs.toggle_fold(id));
        assert!(!vs.is_folded(id));
    }

    #[test]
    fn fold_all_skips_running_blocks() {
        let mut vs = ViewState::new();
        let blocks = [
            make_block(1, 0, Some(1), Some(5)),    // completed
            make_block(2, 6, Some(7), None),       // running — must not fold
            make_block(3, 10, Some(11), Some(15)), // completed
        ];
        vs.fold_all(blocks.iter());
        assert!(vs.is_folded(CommandBlockId(1)));
        assert!(!vs.is_folded(CommandBlockId(2)));
        assert!(vs.is_folded(CommandBlockId(3)));
    }

    #[test]
    fn unfold_all_clears_set() {
        let mut vs = ViewState::new();
        vs.fold(CommandBlockId(1));
        vs.fold(CommandBlockId(2));
        vs.unfold_all();
        assert!(vs.folded_blocks.is_empty());
    }

    #[test]
    fn fold_clears_selection() {
        let mut vs = ViewState::new();
        vs.selection.anchor = Some(LogicalCell {
            col: 0,
            row: RowNumber::new(0),
        });
        vs.selection.end = Some(LogicalCell {
            col: 5,
            row: RowNumber::new(2),
        });
        vs.fold(CommandBlockId(1));
        assert!(
            vs.selection.anchor.is_none(),
            "fold must clear selection anchor"
        );
        assert!(vs.selection.end.is_none(), "fold must clear selection end");
    }

    #[test]
    fn unfold_noop_does_not_clear_selection() {
        let mut vs = ViewState::new();
        vs.selection.anchor = Some(LogicalCell {
            col: 0,
            row: RowNumber::new(0),
        });
        vs.selection.end = Some(LogicalCell {
            col: 5,
            row: RowNumber::new(2),
        });
        // Unfolding a block that was never folded is a no-op and must not
        // disturb the user's selection.
        vs.unfold(CommandBlockId(99));
        assert!(vs.selection.anchor.is_some());
        assert!(vs.selection.end.is_some());
    }

    #[test]
    fn blink_cycle_slow_visibility() {
        // Cycles 0, 1, 2 → slow visible; 3, 4, 5 → slow hidden.
        let expected_slow = [true, true, true, false, false, false];
        for (cycle, &expected) in expected_slow.iter().enumerate() {
            #[allow(clippy::cast_possible_truncation)]
            let (slow, _) = ViewState::blink_visibility_for_cycle(cycle as u8);
            assert_eq!(slow, expected, "slow visibility at cycle {cycle}");
        }
    }

    #[test]
    fn blink_cycle_fast_visibility() {
        // Cycles 0, 2, 4 → fast visible; 1, 3, 5 → fast hidden.
        let expected_fast = [true, false, true, false, true, false];
        for (cycle, &expected) in expected_fast.iter().enumerate() {
            #[allow(clippy::cast_possible_truncation)]
            let (_, fast) = ViewState::blink_visibility_for_cycle(cycle as u8);
            assert_eq!(fast, expected, "fast visibility at cycle {cycle}");
        }
    }

    #[test]
    fn blink_cycle_combined_visibility() {
        // Verify combined (slow, fast) pairs for the full cycle.
        let expected = [
            (true, true),   // cycle 0: both visible
            (true, false),  // cycle 1: slow visible, fast hidden
            (true, true),   // cycle 2: both visible
            (false, false), // cycle 3: both hidden
            (false, true),  // cycle 4: slow hidden, fast visible
            (false, false), // cycle 5: both hidden
        ];
        for (cycle, &(slow, fast)) in expected.iter().enumerate() {
            #[allow(clippy::cast_possible_truncation)]
            let result = ViewState::blink_visibility_for_cycle(cycle as u8);
            assert_eq!(result, (slow, fast), "visibility at cycle {cycle}");
        }
    }

    #[test]
    fn reset_text_blink_restores_defaults() {
        let mut vs = ViewState::new();
        vs.text_blink_cycle = 4;
        vs.text_blink_slow_visible = false;
        vs.text_blink_fast_visible = false;

        vs.reset_text_blink();

        assert_eq!(vs.text_blink_cycle, 0);
        assert!(vs.text_blink_slow_visible);
        assert!(vs.text_blink_fast_visible);
    }

    #[test]
    fn tick_does_not_advance_when_insufficient_time() {
        let mut vs = ViewState::new();
        // Just created — last_tick is now(), so elapsed < 167ms.
        let changed = vs.tick_text_blink();
        assert!(!changed, "should not advance within the first tick window");
        assert_eq!(vs.text_blink_cycle, 0);
        assert!(vs.text_blink_slow_visible);
        assert!(vs.text_blink_fast_visible);
    }

    #[test]
    fn tick_advances_after_elapsed_time() {
        let mut vs = ViewState::new();
        // Artificially set last_tick to the past so the next tick will fire.
        vs.text_blink_last_tick = Instant::now()
            .checked_sub(TEXT_BLINK_TICK_DURATION)
            .unwrap();

        let changed = vs.tick_text_blink();
        // cycle goes from 0 → 1.  slow stays true, fast changes true → false.
        assert!(changed, "visibility should change at cycle 0 → 1");
        assert_eq!(vs.text_blink_cycle, 1);
        assert!(vs.text_blink_slow_visible); // cycle 1 < 3
        assert!(!vs.text_blink_fast_visible); // cycle 1 % 2 != 0
    }

    #[test]
    fn new_view_state_starts_both_visible() {
        let vs = ViewState::new();
        assert!(vs.text_blink_slow_visible);
        assert!(vs.text_blink_fast_visible);
        assert_eq!(vs.text_blink_cycle, 0);
    }

    // ── register_click tests ──────────────────────────────────────────────

    fn coord(col: usize, row: u64) -> LogicalCell {
        LogicalCell {
            col,
            row: RowNumber::new(row),
        }
    }

    #[test]
    fn first_click_is_single() {
        let mut vs = ViewState::new();
        let t = Instant::now();
        let count = vs.register_click(coord(5, 3), t);
        assert_eq!(count, 1, "first click should be single (count=1)");
        assert_eq!(vs.click_count, 1);
    }

    #[test]
    fn rapid_same_position_clicks_increment_count() {
        let mut vs = ViewState::new();
        let t0 = Instant::now();
        vs.register_click(coord(2, 1), t0);

        // Second click within timeout, same position → double click.
        let t1 = t0;
        let count = vs.register_click(coord(2, 1), t1);
        assert_eq!(count, 2, "quick second click should be double (count=2)");

        // Third click → triple click.
        let count = vs.register_click(coord(2, 1), t1);
        assert_eq!(count, 3, "quick third click should be triple (count=3)");

        // A fourth click starts the cycle again (xterm's click-unit map
        // wraps; kitty empties its click queue after a triple press).
        let count = vs.register_click(coord(2, 1), t1);
        assert_eq!(count, 1, "the fourth rapid click cycles back to single");
    }

    #[test]
    fn the_click_cycle_keeps_going_past_the_fourth_click() {
        // `register_click` alone cycles 1, 2, 3, 1, 2, 3, 1. The press handler
        // ends the sequence when a single click dismisses a selection, which
        // is tested through the handler.
        let mut vs = ViewState::new();
        let t = Instant::now();
        let counts: Vec<u8> = (0..7).map(|_| vs.register_click(coord(2, 1), t)).collect();
        assert_eq!(counts, [1, 2, 3, 1, 2, 3, 1]);
        assert_eq!(vs.click_count, 1);
    }

    #[test]
    fn a_click_after_the_timeout_restarts_the_cycle_at_single() {
        let mut vs = ViewState::new();
        let t0 = Instant::now();
        for _ in 0..3 {
            vs.register_click(coord(2, 1), t0);
        }
        assert_eq!(vs.click_count, 3, "fixture: a triple click");

        let late = t0 + DOUBLE_CLICK_TIMEOUT + Duration::from_millis(1);
        assert_eq!(vs.register_click(coord(2, 1), late), 1);
        assert_eq!(vs.register_click(coord(2, 1), late), 2);
    }

    #[test]
    fn a_press_is_not_a_prompt_click_until_it_is_judged() {
        assert_eq!(
            ViewState::new().prompt_click_press,
            PromptClickPress::Ineligible
        );
    }

    #[test]
    fn a_bare_press_with_no_recent_focus_may_begin_a_prompt_click() {
        let mut vs = ViewState::new();
        vs.note_primary_press(egui::Modifiers::NONE, Instant::now());
        assert_eq!(vs.prompt_click_press, PromptClickPress::Eligible);
    }

    #[test]
    fn a_press_with_a_modifier_may_not_begin_a_prompt_click() {
        for modifiers in [
            egui::Modifiers::CTRL,
            egui::Modifiers::ALT,
            egui::Modifiers::SHIFT,
            egui::Modifiers::MAC_CMD,
        ] {
            let mut vs = ViewState::new();
            vs.note_primary_press(modifiers, Instant::now());
            assert_eq!(
                vs.prompt_click_press,
                PromptClickPress::Ineligible,
                "{modifiers:?}"
            );
        }
    }

    #[test]
    fn a_later_bare_press_is_judged_afresh() {
        let mut vs = ViewState::new();
        let now = Instant::now();
        vs.note_primary_press(egui::Modifiers::CTRL, now);
        vs.note_primary_press(egui::Modifiers::NONE, now);
        assert_eq!(vs.prompt_click_press, PromptClickPress::Eligible);
        vs.note_primary_press(egui::Modifiers::SHIFT, now);
        assert_eq!(vs.prompt_click_press, PromptClickPress::Ineligible);
    }

    #[test]
    fn a_press_within_one_and_a_half_double_click_intervals_of_focus_is_the_focusing_click() {
        let mut vs = ViewState::new();
        let focused = Instant::now();
        vs.note_window_focus_gained(focused);
        // 1.5 x 400 ms = 600 ms: a press up to the last millisecond before it
        // is still the click that focused the window.
        let inside = focused + Duration::from_millis(599);
        vs.note_primary_press(egui::Modifiers::NONE, inside);
        assert_eq!(vs.prompt_click_press, PromptClickPress::Ineligible);

        let at = focused + Duration::from_millis(600);
        vs.note_primary_press(egui::Modifiers::NONE, at);
        assert_eq!(vs.prompt_click_press, PromptClickPress::Eligible);
    }

    #[test]
    fn the_focus_grace_is_within_until_one_and_a_half_intervals_have_passed() {
        let mut vs = ViewState::new();
        let now = Instant::now();
        assert_eq!(vs.focus_grace_at(now), FocusGrace::Elapsed, "never focused");
        vs.note_window_focus_gained(now);
        assert_eq!(vs.focus_grace_at(now), FocusGrace::Within);
        assert_eq!(
            vs.focus_grace_at(now + Duration::from_millis(599)),
            FocusGrace::Within
        );
        assert_eq!(
            vs.focus_grace_at(now + Duration::from_millis(600)),
            FocusGrace::Elapsed
        );
    }

    #[test]
    fn the_latest_focus_gain_is_the_one_that_counts() {
        let mut vs = ViewState::new();
        let first = Instant::now();
        vs.note_window_focus_gained(first);
        let second = first + Duration::from_secs(30);
        vs.note_window_focus_gained(second);
        vs.note_primary_press(egui::Modifiers::NONE, second + Duration::from_millis(10));
        assert_eq!(vs.prompt_click_press, PromptClickPress::Ineligible);
    }

    #[test]
    fn slow_click_resets_count() {
        let mut vs = ViewState::new();
        let t0 = Instant::now();
        vs.register_click(coord(0, 0), t0);
        vs.click_count = 2; // manually set to double

        // Click well past the timeout.
        let t1 = t0 + DOUBLE_CLICK_TIMEOUT + Duration::from_millis(1);
        let count = vs.register_click(coord(0, 0), t1);
        assert_eq!(count, 1, "click after timeout should reset to single");
    }

    #[test]
    fn distant_click_resets_count() {
        let mut vs = ViewState::new();
        let t = Instant::now();
        vs.register_click(coord(0, 0), t);
        vs.click_count = 2;

        // Click far away (beyond threshold) within the timeout.
        let count = vs.register_click(coord(10, 0), t);
        assert_eq!(count, 1, "click far from previous should reset to single");
    }

    #[test]
    fn click_within_proximity_threshold_increments() {
        let mut vs = ViewState::new();
        let t = Instant::now();
        vs.register_click(coord(5, 5), t);

        // Adjacent cell (distance = 1 on each axis) is within threshold.
        let count = vs.register_click(coord(6, 6), t);
        assert_eq!(count, 2, "click within 1-cell distance should double-click");
    }

    #[test]
    fn click_just_outside_proximity_resets() {
        let mut vs = ViewState::new();
        let t = Instant::now();
        vs.register_click(coord(5, 5), t);

        // Distance of 2 on col axis is outside the threshold (max is 1).
        let count = vs.register_click(coord(7, 5), t);
        assert_eq!(count, 1, "click 2 cells away should reset count");
    }

    // ── Row cells ─────────────────────────────────────────────────────────

    fn make_visible(rows: &[&str]) -> Vec<TChar> {
        let mut chars = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            for b in row.bytes() {
                chars.push(TChar::new_from_single_char(b));
            }
            if i + 1 < rows.len() {
                chars.push(TChar::NewLine);
            }
        }
        chars
    }

    #[test]
    fn row_cells_follow_stored_widths() {
        // Narrow ASCII entries whose stored spans are 2 and 1: the columns
        // come from the widths, not from the characters.
        let chars = make_visible(&["xy"]);
        let widths: Vec<u8> = vec![2, 1];
        let cells = collect_row_cells(&chars, &widths, 0);
        assert_eq!(
            cells.iter().map(|c| (c.0, c.1)).collect::<Vec<_>>(),
            vec![(0, 2), (2, 1)]
        );
        assert_eq!(line_boundaries(&chars, &widths, 0), (0, 2));
    }

    #[test]
    fn row_cells_at_reads_the_row_the_offsets_name() {
        // Offsets that do not follow the newline layout show which one is used:
        // row 1 starts at index 1, not after the first newline.
        let chars = make_visible(&["ab", "cd"]);
        let widths: Vec<u8> = vec![1; chars.len()];
        let cells = collect_row_cells_at(&chars, &widths, &[0, 1], 1);
        assert_eq!(
            cells.iter().map(|c| c.0).collect::<Vec<_>>(),
            vec![0],
            "the row is `b`, up to the newline"
        );
        // A row the offsets do not name, or name past the data, has no cells.
        assert_eq!(
            collect_row_cells_at(&chars, &widths, &[0, 3], 2),
            Vec::new()
        );
        assert_eq!(
            collect_row_cells_at(&chars, &widths, &[0, 99], 1),
            Vec::new()
        );
        // No offsets: the same rows as the scan.
        assert_eq!(
            collect_row_cells_at(&chars, &widths, &[], 1),
            collect_row_cells(&chars, &widths, 1)
        );
    }

    #[test]
    fn row_cells_widths_apply_on_later_rows() {
        let chars = make_visible(&["ab", "xy"]);
        let widths: Vec<u8> = vec![1, 1, 0, 2, 1];
        let cells = collect_row_cells(&chars, &widths, 1);
        assert_eq!(
            cells.iter().map(|c| (c.0, c.1)).collect::<Vec<_>>(),
            vec![(0, 2), (2, 1)]
        );
    }

    #[test]
    fn row_cells_zero_stored_width_counts_as_one() {
        let chars = make_visible(&["xy"]);
        let widths: Vec<u8> = vec![0, 1];
        let cells = collect_row_cells(&chars, &widths, 0);
        assert_eq!(
            cells.iter().map(|c| (c.0, c.1)).collect::<Vec<_>>(),
            vec![(0, 1), (1, 1)]
        );
    }

    // ── line_boundaries tests ─────────────────────────────────────────────

    #[test]
    fn line_boundaries_simple_row() {
        let chars = make_visible(&["hello"]);
        assert_eq!(line_boundaries(&chars, &natural_widths(&chars), 0), (0, 4));
    }

    #[test]
    fn line_boundaries_second_row() {
        let chars = make_visible(&["abc", "xyz"]);
        assert_eq!(line_boundaries(&chars, &natural_widths(&chars), 0), (0, 2));
        assert_eq!(line_boundaries(&chars, &natural_widths(&chars), 1), (0, 2));
    }

    #[test]
    fn line_boundaries_empty_row() {
        let chars = make_visible(&["", "x"]);
        assert_eq!(line_boundaries(&chars, &natural_widths(&chars), 0), (0, 0));
    }

    #[test]
    fn line_boundaries_single_char() {
        let chars = make_visible(&["a"]);
        assert_eq!(line_boundaries(&chars, &natural_widths(&chars), 0), (0, 0));
    }

    // ── font zoom tests ─────────────────────────────────────────────

    #[test]
    fn zoom_delta_default_is_zero() {
        let vs = ViewState::new();
        assert!(
            vs.zoom_delta.abs() < f32::EPSILON,
            "new ViewState should have zoom_delta == 0.0"
        );
    }

    #[test]
    fn effective_font_size_no_zoom() {
        let vs = ViewState::new();
        let effective = vs.effective_font_size(14.0);
        assert!(
            (effective - 14.0).abs() < f32::EPSILON,
            "effective should equal base when zoom_delta == 0"
        );
    }

    #[test]
    fn effective_font_size_with_positive_delta() {
        let mut vs = ViewState::new();
        vs.zoom_delta = 4.0;
        let effective = vs.effective_font_size(14.0);
        assert!(
            (effective - 18.0).abs() < f32::EPSILON,
            "expected 14 + 4 = 18, got {effective}"
        );
    }

    #[test]
    fn effective_font_size_with_negative_delta() {
        let mut vs = ViewState::new();
        vs.zoom_delta = -6.0;
        let effective = vs.effective_font_size(14.0);
        assert!(
            (effective - 8.0).abs() < f32::EPSILON,
            "expected 14 - 6 = 8, got {effective}"
        );
    }

    #[test]
    fn effective_font_size_clamps_to_minimum() {
        let mut vs = ViewState::new();
        vs.zoom_delta = -100.0;
        let effective = vs.effective_font_size(14.0);
        assert!(
            (effective - 4.0).abs() < f32::EPSILON,
            "effective should clamp to 4.0, got {effective}"
        );
    }

    #[test]
    fn effective_font_size_clamps_to_maximum() {
        let mut vs = ViewState::new();
        vs.zoom_delta = 200.0;
        let effective = vs.effective_font_size(14.0);
        assert!(
            (effective - 96.0).abs() < f32::EPSILON,
            "effective should clamp to 96.0, got {effective}"
        );
    }

    #[test]
    fn adjust_zoom_applies_step() {
        let mut vs = ViewState::new();
        vs.adjust_zoom(14.0, 2.0);
        assert!(
            (vs.zoom_delta - 2.0).abs() < f32::EPSILON,
            "after +2 step from 0, zoom_delta should be 2.0, got {}",
            vs.zoom_delta
        );
        assert!(
            (vs.effective_font_size(14.0) - 16.0).abs() < f32::EPSILON,
            "effective should be 16.0"
        );
    }

    #[test]
    fn adjust_zoom_accumulates() {
        let mut vs = ViewState::new();
        vs.adjust_zoom(14.0, 1.0);
        vs.adjust_zoom(14.0, 1.0);
        vs.adjust_zoom(14.0, 1.0);
        assert!(
            (vs.zoom_delta - 3.0).abs() < f32::EPSILON,
            "three +1 steps should give delta 3.0, got {}",
            vs.zoom_delta
        );
    }

    #[test]
    fn adjust_zoom_negative_step() {
        let mut vs = ViewState::new();
        vs.adjust_zoom(14.0, -3.0);
        assert!(
            (vs.zoom_delta - -3.0).abs() < f32::EPSILON,
            "after -3 step from 0, zoom_delta should be -3.0, got {}",
            vs.zoom_delta
        );
        assert!(
            (vs.effective_font_size(14.0) - 11.0).abs() < f32::EPSILON,
            "effective should be 11.0"
        );
    }

    #[test]
    fn adjust_zoom_clamps_at_minimum() {
        let mut vs = ViewState::new();
        // base=6, step=-10 → effective would be -4, clamps to 4.0
        vs.adjust_zoom(6.0, -10.0);
        assert!(
            (vs.effective_font_size(6.0) - 4.0).abs() < f32::EPSILON,
            "effective should clamp to 4.0"
        );
        // zoom_delta should be back-derived: 4.0 - 6.0 = -2.0
        assert!(
            (vs.zoom_delta - -2.0).abs() < f32::EPSILON,
            "zoom_delta should be -2.0 after clamping, got {}",
            vs.zoom_delta
        );
    }

    #[test]
    fn adjust_zoom_clamps_at_maximum() {
        let mut vs = ViewState::new();
        // base=90, step=100 → effective would be 190, clamps to 96.0
        vs.adjust_zoom(90.0, 100.0);
        assert!(
            (vs.effective_font_size(90.0) - 96.0).abs() < f32::EPSILON,
            "effective should clamp to 96.0"
        );
        // zoom_delta should be back-derived: 96.0 - 90.0 = 6.0
        assert!(
            (vs.zoom_delta - 6.0).abs() < f32::EPSILON,
            "zoom_delta should be 6.0 after clamping, got {}",
            vs.zoom_delta
        );
    }

    #[test]
    fn reset_zoom_sets_delta_to_zero() {
        let mut vs = ViewState::new();
        vs.zoom_delta = 5.0;
        vs.reset_zoom();
        assert!(
            vs.zoom_delta.abs() < f32::EPSILON,
            "after reset, zoom_delta should be 0.0"
        );
    }

    #[test]
    fn zoom_delta_preserved_across_base_change() {
        // Simulate: user zooms +4 on base 14, then settings change base to 16.
        // Effective should be 16 + 4 = 20.
        let mut vs = ViewState::new();
        vs.adjust_zoom(14.0, 4.0);
        assert!(
            (vs.effective_font_size(14.0) - 18.0).abs() < f32::EPSILON,
            "before base change: 14 + 4 = 18"
        );
        // Base changes to 16 — zoom_delta stays at 4.0
        assert!(
            (vs.effective_font_size(16.0) - 20.0).abs() < f32::EPSILON,
            "after base change: 16 + 4 = 20"
        );
    }

    // ── cursor trail animation tests ─────────────────────────────────

    #[test]
    fn cursor_animation_disabled_snaps_instantly() {
        let mut vs = ViewState::new();
        let animating = vs.update_cursor_animation(10.0, 5.0, false, Duration::from_millis(150));

        assert!(!animating, "should not be animating when trail disabled");
        assert!(
            (vs.cursor_visual_col - 10.0).abs() < f32::EPSILON,
            "visual col should snap to target"
        );
        assert!(
            (vs.cursor_visual_row - 5.0).abs() < f32::EPSILON,
            "visual row should snap to target"
        );
        assert!(vs.cursor_last_frame.is_none());
    }

    #[test]
    fn cursor_animation_first_frame_snaps_to_target() {
        let mut vs = ViewState::new();
        // First ever call snaps visual to target so we don't glide from (0,0).
        let animating = vs.update_cursor_animation(10.0, 5.0, true, Duration::from_millis(150));

        assert!(!animating, "first observation should snap, not animate");
        assert!(
            vs.cursor_last_frame.is_some(),
            "should record timestamp on first frame"
        );
        assert!(
            (vs.cursor_visual_col - 10.0).abs() < f32::EPSILON,
            "visual col should snap to target on first frame"
        );
        assert!(
            (vs.cursor_visual_row - 5.0).abs() < f32::EPSILON,
            "visual row should snap to target on first frame"
        );
    }

    #[test]
    fn cursor_animation_converges_toward_target() {
        let mut vs = ViewState::new();
        let duration = Duration::from_millis(150);

        // First call — snaps to (0, 0) as initialization.
        vs.update_cursor_animation(0.0, 0.0, true, duration);

        // Change target to (10, 5) — should start animating.
        std::thread::sleep(Duration::from_millis(30));
        let animating = vs.update_cursor_animation(10.0, 5.0, true, duration);
        assert!(animating, "should be animating toward new target");
        assert!(
            vs.cursor_visual_col > 0.0,
            "visual col should have moved toward target, got {}",
            vs.cursor_visual_col
        );
        assert!(
            vs.cursor_visual_col < 10.0,
            "visual col should not overshoot target, got {}",
            vs.cursor_visual_col
        );
        assert!(
            vs.cursor_visual_row > 0.0,
            "visual row should have moved toward target, got {}",
            vs.cursor_visual_row
        );
    }

    #[test]
    fn cursor_animation_at_target_returns_false() {
        let mut vs = ViewState::new();
        // Initialize at (5, 3).
        vs.update_cursor_animation(5.0, 3.0, true, Duration::from_millis(150));

        // Call again with same target — nothing to animate.
        let animating = vs.update_cursor_animation(5.0, 3.0, true, Duration::from_millis(150));

        assert!(!animating, "should not be animating when already at target");
    }

    #[test]
    fn cursor_animation_retarget_changes_direction() {
        let mut vs = ViewState::new();
        let duration = Duration::from_millis(150);

        // Initialize at (0, 0), then move toward (10, 0).
        vs.update_cursor_animation(0.0, 0.0, true, duration);
        std::thread::sleep(Duration::from_millis(30));
        vs.update_cursor_animation(10.0, 0.0, true, duration);

        let mid_col = vs.cursor_visual_col;
        assert!(
            mid_col > 0.0 && mid_col < 10.0,
            "should be mid-animation, got {mid_col}"
        );

        // Change target to (20, 0) — exponential decay smoothly redirects.
        std::thread::sleep(Duration::from_millis(30));
        let animating = vs.update_cursor_animation(20.0, 0.0, true, duration);
        assert!(animating, "should still be animating after retarget");
        assert!(
            vs.cursor_visual_col > mid_col,
            "visual should have moved further toward new target, got {}",
            vs.cursor_visual_col
        );
        assert!(
            (vs.cursor_target_col - 20.0).abs() < f32::EPSILON,
            "target should update to 20.0"
        );
    }

    #[test]
    fn cursor_animation_zero_duration_snaps() {
        let mut vs = ViewState::new();
        // Initialize, then move with zero duration.
        vs.update_cursor_animation(0.0, 0.0, true, Duration::from_millis(150));
        std::thread::sleep(Duration::from_millis(5));
        let animating = vs.update_cursor_animation(10.0, 5.0, true, Duration::ZERO);

        assert!(!animating, "zero duration should snap instantly");
        assert!(
            (vs.cursor_visual_col - 10.0).abs() < f32::EPSILON,
            "visual col should be at target"
        );
        assert!(
            (vs.cursor_visual_row - 5.0).abs() < f32::EPSILON,
            "visual row should be at target"
        );
    }

    #[test]
    fn snap_cursor_animation_places_cursor_at_target_and_is_not_animating() {
        let mut vs = ViewState::new();
        // Establish a trail in progress: a far move that has not converged.
        vs.update_cursor_animation(0.0, 0.0, true, Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
        assert!(
            vs.update_cursor_animation(30.0, 10.0, true, Duration::from_secs(10)),
            "precondition: the trail is mid-glide"
        );

        let animating = vs.snap_cursor_animation(30.0, 10.0);

        assert!(!animating, "a snap is never an animation in progress");
        assert!((vs.cursor_visual_col - 30.0).abs() < f32::EPSILON);
        assert!((vs.cursor_visual_row - 10.0).abs() < f32::EPSILON);
        assert!((vs.cursor_target_col - 30.0).abs() < f32::EPSILON);
        assert!((vs.cursor_target_row - 10.0).abs() < f32::EPSILON);
    }

    #[test]
    fn snap_cursor_animation_does_not_glide_on_next_focused_update() {
        let mut vs = ViewState::new();
        vs.update_cursor_animation(0.0, 0.0, true, Duration::from_secs(10));
        vs.snap_cursor_animation(12.0, 4.0);

        // Staying put after a snap: nothing left to animate.
        let animating = vs.update_cursor_animation(12.0, 4.0, true, Duration::from_secs(10));

        assert!(!animating, "no glide from a stale position after a snap");
        assert!((vs.cursor_visual_col - 12.0).abs() < f32::EPSILON);
        assert!((vs.cursor_visual_row - 4.0).abs() < f32::EPSILON);
    }

    #[test]
    fn cursor_animation_default_state_at_origin() {
        let vs = ViewState::new();
        assert!(
            vs.cursor_visual_col.abs() < f32::EPSILON,
            "default visual_col should be 0.0"
        );
        assert!(
            vs.cursor_visual_row.abs() < f32::EPSILON,
            "default visual_row should be 0.0"
        );
        assert!(
            vs.cursor_target_col.abs() < f32::EPSILON,
            "default target_col should be 0.0"
        );
        assert!(
            vs.cursor_target_row.abs() < f32::EPSILON,
            "default target_row should be 0.0"
        );
        assert!(
            vs.cursor_last_frame.is_none(),
            "default cursor_last_frame should be None"
        );
    }

    // ── SelectionState::shape tests ───────────────────────────────

    #[test]
    fn selection_state_default_is_not_block() {
        let sel = SelectionState::default();
        assert_eq!(
            sel.shape,
            SelectionShape::Linear,
            "default SelectionState must not be block mode"
        );
    }

    #[test]
    fn selection_state_clear_resets_the_unit() {
        let cell = LogicalCell {
            col: 2,
            row: RowNumber::new(1),
        };
        let mut sel = SelectionState {
            anchor: Some(cell),
            end: Some(cell),
            unit: Some(SelectionUnit {
                start: cell,
                end: cell,
                text: UnitText::Present,
            }),
            ..SelectionState::default()
        };
        sel.clear();
        assert_eq!(sel.unit, None);
    }

    #[test]
    fn selection_state_clear_resets_shape() {
        let mut sel = SelectionState {
            anchor: Some(LogicalCell {
                col: 2,
                row: RowNumber::new(0),
            }),
            end: Some(LogicalCell {
                col: 5,
                row: RowNumber::new(3),
            }),
            is_selecting: false,
            shape: SelectionShape::Block,
            unit: None,
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };
        sel.clear();
        assert_eq!(
            sel.shape,
            SelectionShape::Linear,
            "clear() must reset the shape to linear"
        );
        assert!(sel.anchor.is_none(), "clear() must reset anchor");
        assert!(sel.end.is_none(), "clear() must reset end");
        assert!(!sel.is_selecting, "clear() must reset is_selecting");
    }

    #[test]
    fn selection_state_has_selection_block_mode() {
        // has_selection only cares that anchor != end; shape does not affect it.
        let sel = SelectionState {
            anchor: Some(LogicalCell {
                col: 1,
                row: RowNumber::new(0),
            }),
            end: Some(LogicalCell {
                col: 3,
                row: RowNumber::new(2),
            }),
            is_selecting: false,
            shape: SelectionShape::Block,
            unit: None,
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };
        assert!(
            sel.has_selection(),
            "block selection with anchor != end should report has_selection"
        );
    }

    #[test]
    fn selection_state_block_normalised_puts_earlier_row_first() {
        // Dragged from row 5 back to row 2 — normalised should flip them.
        let sel = SelectionState {
            anchor: Some(LogicalCell {
                col: 4,
                row: RowNumber::new(5),
            }),
            end: Some(LogicalCell {
                col: 1,
                row: RowNumber::new(2),
            }),
            is_selecting: false,
            shape: SelectionShape::Block,
            unit: None,
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };
        let (s, e) = sel.normalised().unwrap();
        assert_eq!(
            s.row,
            RowNumber::new(2),
            "normalised start row should be the smaller row"
        );
        assert_eq!(
            e.row,
            RowNumber::new(5),
            "normalised end row should be the larger row"
        );
    }

    // ── Logical rows across eviction ───────────────────────

    /// A snapshot of `total_rows` rows whose oldest retained row is numbered
    /// `row_base`.
    fn snap_at_base(row_base: u64, total_rows: usize) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.row_base = RowNumber::new(row_base);
        snap.total_rows = total_rows;
        snap.term_height = 5;
        snap
    }

    fn lc(col: usize, row: u64) -> LogicalCell {
        LogicalCell {
            col,
            row: RowNumber::new(row),
        }
    }

    fn cc(col: usize, row: usize) -> CellCoord {
        CellCoord { col, row }
    }

    #[test]
    fn logical_cell_round_trips_through_a_snapshot() {
        let snap = snap_at_base(100, 10);
        let cell = LogicalCell::at(&snap, cc(4, 3));
        assert_eq!(cell, lc(4, 103));
        assert_eq!(cell.resolve(&snap), Some(cc(4, 3)));
    }

    #[test]
    fn logical_cell_resolves_to_the_same_text_after_eviction() {
        // The cell is taken while row 103 is retained index 3 ...
        let cell = LogicalCell::at(&snap_at_base(100, 10), cc(4, 3));
        // ... and two rows are evicted at capacity: total_rows is frozen,
        // the base advanced, and the same text is now retained index 1.
        let after = snap_at_base(102, 10);
        assert_eq!(cell.resolve(&after), Some(cc(4, 1)));
    }

    #[test]
    fn logical_cell_resolves_to_nothing_once_its_row_is_evicted() {
        let cell = LogicalCell::at(&snap_at_base(100, 10), cc(4, 3));
        assert_eq!(cell.resolve(&snap_at_base(104, 10)), None);
    }

    #[test]
    fn logical_cell_residency_classifies_every_case() {
        let snap = snap_at_base(100, 10);
        assert_eq!(lc(0, 100).residency(&snap), RowResidency::Retained);
        assert_eq!(lc(0, 109).residency(&snap), RowResidency::Retained);
        assert_eq!(lc(0, 99).residency(&snap), RowResidency::Evicted);
        assert_eq!(
            lc(0, 110).residency(&snap),
            RowResidency::PastEnd,
            "same namespace, past the last retained row"
        );
        assert_eq!(lc(0, 5_000).residency(&snap), RowResidency::PastEnd);
        let alt = LogicalCell {
            col: 0,
            row: RowNumber::ALTERNATE_BASE,
        };
        assert_eq!(alt.residency(&snap), RowResidency::Foreign);
    }

    #[test]
    fn selection_stays_on_the_same_text_across_eviction() {
        let mut sel = SelectionState {
            anchor: Some(lc(2, 103)),
            end: Some(lc(5, 104)),
            ..SelectionState::default()
        };
        let before = snap_at_base(100, 10);
        assert_eq!(sel.resolved(&before), Some((cc(2, 3), cc(5, 4))));

        // Capacity eviction: the base advances by two, total_rows is frozen.
        let after = snap_at_base(102, 10);
        sel.reconcile(&after);
        assert_eq!(
            sel.normalised(),
            Some((lc(2, 103), lc(5, 104))),
            "eviction must not rewrite the stored selection"
        );
        assert_eq!(
            sel.resolved(&after),
            Some((cc(2, 1), cc(5, 2))),
            "the same text, two retained rows higher"
        );
    }

    #[test]
    fn evicted_anchor_clamps_to_the_first_retained_row_in_a_linear_selection() {
        let mut sel = SelectionState {
            anchor: Some(lc(6, 101)),
            end: Some(lc(2, 105)),
            is_selecting: false,
            shape: SelectionShape::Linear,
            unit: None,
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };
        sel.reconcile(&snap_at_base(103, 10));
        assert_eq!(
            sel.anchor,
            Some(lc(0, 103)),
            "a linear selection starts the first retained row at column 0"
        );
        assert_eq!(sel.end, Some(lc(2, 105)), "the retained end is untouched");
    }

    #[test]
    fn evicted_anchor_keeps_its_column_in_a_block_selection() {
        let mut sel = SelectionState {
            anchor: Some(lc(6, 101)),
            end: Some(lc(2, 105)),
            is_selecting: false,
            shape: SelectionShape::Block,
            unit: None,
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };
        sel.reconcile(&snap_at_base(103, 10));
        assert_eq!(
            sel.anchor,
            Some(lc(6, 103)),
            "a block's column bounds belong to the rectangle, not to a row"
        );
    }

    #[test]
    fn evicted_end_clamps_when_the_selection_was_made_upward() {
        let mut sel = SelectionState {
            anchor: Some(lc(3, 106)),
            end: Some(lc(8, 101)),
            ..SelectionState::default()
        };
        sel.reconcile(&snap_at_base(103, 10));
        assert_eq!(sel.end, Some(lc(0, 103)));
        assert_eq!(sel.anchor, Some(lc(3, 106)));
        assert!(sel.has_selection());
    }

    #[test]
    fn selection_with_both_endpoints_evicted_is_cleared() {
        let mut sel = SelectionState {
            anchor: Some(lc(1, 100)),
            end: Some(lc(4, 102)),
            is_selecting: true,
            shape: SelectionShape::Block,
            unit: None,
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };
        sel.reconcile(&snap_at_base(110, 10));
        assert_eq!(sel.anchor, None);
        assert_eq!(sel.end, None);
        assert!(!sel.is_selecting);
        assert_eq!(sel.shape, SelectionShape::Linear);
    }

    #[test]
    fn a_drag_in_progress_survives_its_anchor_being_evicted() {
        // Anchor set, no end yet (pointer has not moved): nothing is "both
        // evicted", so the drag keeps going from the clamped anchor.
        let mut sel = SelectionState {
            anchor: Some(lc(5, 100)),
            end: None,
            is_selecting: true,
            shape: SelectionShape::Linear,
            unit: None,
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };
        sel.reconcile(&snap_at_base(101, 10));
        assert_eq!(sel.anchor, Some(lc(0, 101)));
        assert!(sel.is_selecting);
    }

    #[test]
    fn selection_in_the_other_screens_namespace_is_cleared() {
        // E.g. a primary-screen selection when the alternate screen is up.
        let mut sel = SelectionState {
            anchor: Some(lc(1, 100)),
            end: Some(lc(4, 102)),
            ..SelectionState::default()
        };
        let mut alt = snap_at_base(0, 5);
        alt.row_base = RowNumber::ALTERNATE_BASE;
        sel.reconcile(&alt);
        assert!(!sel.has_selection());
        assert_eq!(sel.anchor, None);
    }

    #[test]
    fn reconcile_leaves_a_fully_retained_selection_alone() {
        let mut sel = SelectionState {
            anchor: Some(lc(1, 102)),
            end: Some(lc(4, 105)),
            is_selecting: true,
            shape: SelectionShape::Block,
            unit: None,
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };
        sel.reconcile(&snap_at_base(100, 10));
        assert_eq!(sel.anchor, Some(lc(1, 102)));
        assert_eq!(sel.end, Some(lc(4, 105)));
        assert!(sel.is_selecting);
        assert_eq!(sel.shape, SelectionShape::Block);
    }

    #[test]
    fn resolved_is_none_while_an_endpoint_is_not_retained() {
        let sel = SelectionState {
            anchor: Some(lc(1, 100)),
            end: Some(lc(4, 105)),
            ..SelectionState::default()
        };
        // `resolved` does not clamp; `reconcile` does.
        assert_eq!(sel.resolved(&snap_at_base(102, 10)), None);
    }

    // ── Rows past the last retained row (young terminals) ────────────────

    /// 3 rows of text in a 20x31 window: `total_rows` (3) < `term_height` (31).
    fn young_terminal() -> (
        freminal_terminal_emulator::interface::TerminalEmulator,
        TerminalSnapshot,
        crossbeam_channel::Receiver<freminal_common::pty_write::PtyWrite>,
    ) {
        use freminal_terminal_emulator::interface::TerminalEmulator;
        let (mut emu, rx) = TerminalEmulator::new_headless(Some(100));
        let _ = emu.set_win_size(20, 31, 8, 16);
        emu.handle_incoming_data(b"alpha\r\nbeta\r\ngamma");
        let snap = emu.build_snapshot();
        assert_eq!(snap.total_rows, 3, "setup: a young terminal");
        assert_eq!(snap.term_height, 31);
        (emu, snap, rx)
    }

    fn copy_selection(
        emu: &freminal_terminal_emulator::interface::TerminalEmulator,
        sel: &SelectionState,
    ) -> String {
        let (start, end) = sel.normalised().unwrap();
        emu.extract_selection_text(start.row, start.col, end.row, end.col, sel.shape)
    }

    #[test]
    fn same_namespace_row_past_the_end_resolves_clamped_to_the_last_row() {
        let snap = snap_at_base(100, 10);
        assert_eq!(lc(4, 110).resolve(&snap), Some(cc(4, 9)));
        assert_eq!(lc(4, 5_000).resolve(&snap), Some(cc(4, 9)));
        // Not rows of the other namespace, and not evicted ones.
        assert_eq!(lc(4, 99).resolve(&snap), None);
        let alt = LogicalCell {
            col: 4,
            row: RowNumber::ALTERNATE_BASE,
        };
        assert_eq!(alt.resolve(&snap), None);
        // A buffer with no rows has nothing to clamp to.
        assert_eq!(lc(0, 100).resolve(&snap_at_base(100, 0)), None);
    }

    #[test]
    fn reconcile_keeps_an_endpoint_past_the_last_row() {
        let snap = snap_at_base(100, 10);
        let mut sel = SelectionState {
            anchor: Some(lc(2, 103)),
            end: Some(lc(5, 130)),
            ..SelectionState::default()
        };
        sel.reconcile(&snap);
        assert_eq!(sel.anchor, Some(lc(2, 103)));
        assert_eq!(
            sel.end,
            Some(lc(5, 130)),
            "stays attached to its row number, not rewritten"
        );
    }

    #[test]
    fn resolved_clamps_a_linear_end_past_the_last_row_to_its_last_column() {
        let mut snap = snap_at_base(100, 10);
        snap.term_width = 80;
        let sel = SelectionState {
            anchor: Some(lc(2, 103)),
            end: Some(lc(5, 130)),
            ..SelectionState::default()
        };
        assert_eq!(sel.resolved(&snap), Some((cc(2, 3), cc(79, 9))));
    }

    #[test]
    fn resolved_keeps_the_column_of_a_block_end_past_the_last_row() {
        let mut snap = snap_at_base(100, 10);
        snap.term_width = 80;
        let sel = SelectionState {
            anchor: Some(lc(2, 103)),
            end: Some(lc(5, 130)),
            shape: SelectionShape::Block,
            ..SelectionState::default()
        };
        assert_eq!(sel.resolved(&snap), Some((cc(2, 3), cc(5, 9))));
    }

    #[test]
    fn a_selection_past_the_end_becomes_exact_once_the_buffer_grows() {
        let sel = SelectionState {
            anchor: Some(lc(0, 100)),
            end: Some(lc(3, 105)),
            ..SelectionState::default()
        };
        let mut young = snap_at_base(100, 3);
        young.term_width = 80;
        assert_eq!(sel.resolved(&young), Some((cc(0, 0), cc(79, 2))));
        let grown = snap_at_base(100, 10);
        assert_eq!(sel.resolved(&grown), Some((cc(0, 0), cc(3, 5))));
    }

    #[test]
    fn select_all_survives_reconcile_in_a_young_terminal_and_copies_every_row() {
        let (emu, snap, _rx) = young_terminal();
        let mut sel = SelectionState::default();
        sel.select_all(&snap);
        let end = sel.end.unwrap();
        assert!(
            end.row >= snap.row_number_at(snap.total_rows),
            "setup: the last cell is past the last retained row"
        );

        sel.reconcile(&snap);

        assert!(sel.has_selection(), "Select All must not be cleared");
        let (start, end) = sel.resolved(&snap).unwrap();
        assert_eq!(start, cc(0, 0));
        assert_eq!(end.row, 2, "clamped to the last retained row");
        assert_eq!(end.col, snap.term_width - 1, "a linear end covers the row");
        assert_eq!(copy_selection(&emu, &sel), "alpha\nbeta\ngamma");
    }

    #[test]
    fn dragging_below_the_last_row_survives_reconcile_and_copies_the_text() {
        let (emu, snap, _rx) = young_terminal();
        // The press lands on "beta"; the drag ends on screen row 30, far below
        // the last row of text. Both endpoints are formed as the input seams
        // form them: `snap.row_number_at(buffer_row)`.
        let mut sel = SelectionState {
            anchor: Some(LogicalCell::at(&snap, cc(1, 1))),
            end: Some(LogicalCell::at(&snap, cc(7, 30))),
            is_selecting: true,
            ..SelectionState::default()
        };

        sel.reconcile(&snap);

        assert!(sel.has_selection(), "a drag past the last row is kept");
        assert!(sel.is_selecting, "the drag is still in progress");
        let (start, end) = sel.resolved(&snap).unwrap();
        assert_eq!(start, cc(1, 1));
        assert_eq!(end.row, 2);
        assert_eq!(copy_selection(&emu, &sel), "eta\ngamma");
    }

    #[test]
    fn dragging_upward_from_below_the_last_row_survives_reconcile() {
        let (emu, snap, _rx) = young_terminal();
        let mut sel = SelectionState {
            anchor: Some(LogicalCell::at(&snap, cc(7, 30))),
            end: Some(LogicalCell::at(&snap, cc(1, 1))),
            ..SelectionState::default()
        };
        sel.reconcile(&snap);
        assert!(sel.has_selection());
        assert_eq!(copy_selection(&emu, &sel), "eta\ngamma");
    }

    #[test]
    fn selection_ending_past_the_last_row_is_still_cleared_across_namespaces() {
        let (_emu, snap, _rx) = young_terminal();
        let mut sel = SelectionState {
            anchor: Some(LogicalCell::at(&snap, cc(1, 1))),
            end: Some(LogicalCell {
                col: 3,
                row: RowNumber::ALTERNATE_BASE.saturating_add(30),
            }),
            ..SelectionState::default()
        };
        sel.reconcile(&snap);
        assert!(!sel.has_selection());
    }

    #[test]
    fn multi_click_proximity_uses_logical_row_distance() {
        let mut vs = ViewState::new();
        let t = Instant::now();
        vs.register_click(coord(3, 105), t);
        assert_eq!(vs.register_click(coord(3, 106), t), 2, "adjacent row");
        let mut vs = ViewState::new();
        vs.register_click(coord(3, 105), t);
        assert_eq!(vs.register_click(coord(3, 108), t), 1, "three rows apart");
    }

    #[test]
    fn clicks_in_different_row_namespaces_are_never_a_multi_click() {
        let mut vs = ViewState::new();
        let t = Instant::now();
        vs.register_click(coord(3, 5), t);
        let alt = LogicalCell {
            col: 3,
            row: RowNumber::ALTERNATE_BASE.saturating_add(5),
        };
        assert_eq!(vs.register_click(alt, t), 1);
    }

    // ── Search corpus staleness ────────────────────────────

    #[test]
    fn corpus_is_stale_until_one_has_been_accepted() {
        let st = SearchState::default();
        assert!(st.corpus_is_stale(
            BufferExtent {
                row_base: RowNumber::ZERO,
                total_rows: 0,
            },
            OutputGeneration::ZERO
        ));
    }

    #[test]
    fn corpus_matching_the_live_extent_is_fresh() {
        let extent = BufferExtent {
            row_base: RowNumber::new(40),
            total_rows: 100,
        };
        let st = SearchState {
            last_known_extent: Some(extent),
            ..SearchState::default()
        };
        assert!(!st.corpus_is_stale(extent, OutputGeneration::ZERO));
    }

    /// The bug: at scrollback capacity `total_rows` is frozen, so keying
    /// staleness on it alone never refreshed the corpus again. The base
    /// advances with every evicted row, so the extent pair does notice.
    #[test]
    fn corpus_goes_stale_at_capacity_where_total_rows_is_frozen() {
        let st = SearchState {
            last_known_extent: Some(BufferExtent {
                row_base: RowNumber::new(40),
                total_rows: 100,
            }),
            ..SearchState::default()
        };
        assert!(st.corpus_is_stale(
            BufferExtent {
                row_base: RowNumber::new(41),
                total_rows: 100,
            },
            OutputGeneration::ZERO
        ));
    }

    #[test]
    fn corpus_goes_stale_when_rows_are_added_below_capacity() {
        let st = SearchState {
            last_known_extent: Some(BufferExtent {
                row_base: RowNumber::ZERO,
                total_rows: 50,
            }),
            ..SearchState::default()
        };
        assert!(st.corpus_is_stale(
            BufferExtent {
                row_base: RowNumber::ZERO,
                total_rows: 51,
            },
            OutputGeneration::ZERO
        ));
    }

    // ── Corpus exchange ─────────────────────────────

    fn extent(row_base: u64, total_rows: usize) -> BufferExtent {
        BufferExtent {
            row_base: RowNumber::new(row_base),
            total_rows,
        }
    }

    fn corpus(extent: BufferExtent) -> SearchCorpus {
        SearchCorpus {
            extent,
            output_generation: OutputGeneration::ZERO,
            cut_cost: Duration::ZERO,
            reflow: ReflowGeneration::ZERO,
            chars: Vec::new(),
            widths: Vec::new(),
            clusters: ClusterTableView::default(),
        }
    }

    /// The text of an accepted reply keeps the reply's column widths, and
    /// closing the search drops it.
    #[test]
    fn an_accepted_corpus_keeps_its_column_widths_until_the_search_closes() {
        let mut st = SearchState {
            is_open: true,
            query: "x".to_owned(),
            ..SearchState::default()
        };
        let reply = SearchCorpus {
            extent: extent(0, 1),
            output_generation: OutputGeneration::ZERO,
            cut_cost: Duration::ZERO,
            reflow: ReflowGeneration::ZERO,
            chars: vec![TChar::from('中'), TChar::from('x')],
            widths: vec![2, 1],
            clusters: ClusterTableView::default(),
        };
        let _ = st.step_corpus(
            Some(reply),
            extent(0, 1),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            0.0,
        );
        st.settle(ReflowGeneration::ZERO);
        assert_eq!(
            st.matches.iter().map(|m| m.col_start).collect::<Vec<_>>(),
            vec![2]
        );
        assert!(matches!(st.worker, WorkerSlot::Running(_)));
        st.close();
        assert!(matches!(st.worker, WorkerSlot::NotStarted));
    }

    /// A query set by other means than the field, which stops at the limit,
    /// is refused.
    #[test]
    fn an_over_long_query_is_rejected() {
        let mut st = SearchState {
            is_open: true,
            query: "é".repeat(crate::gui::search_engine::QUERY_CHAR_LIMIT + 1),
            ..SearchState::default()
        };
        let _ = st.step_corpus(
            Some(corpus(extent(0, 1))),
            extent(0, 1),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            0.0,
        );
        st.settle(ReflowGeneration::ZERO);
        assert_eq!(st.query_error(), Some(&QueryError::QueryTooLong));
        assert!(!st.needs_refresh());
    }

    fn corpus_at(extent: BufferExtent, reflow: ReflowGeneration) -> SearchCorpus {
        SearchCorpus {
            reflow,
            ..corpus(extent)
        }
    }

    /// A reply cut before a reflow the pane has applied is dropped, leaves a
    /// request that is still in flight alone, and the corpus stays stale so
    /// a fresh one is requested.
    #[test]
    fn a_reply_older_than_the_applied_reflow_is_dropped() {
        let mut st = SearchState::default();
        let applied = ReflowGeneration::ZERO.next().next();
        assert_eq!(
            st.step_corpus(None, extent(0, 5), OutputGeneration::ZERO, applied, 0.0),
            CorpusRequest::Send
        );

        let stale = corpus_at(extent(0, 5), ReflowGeneration::ZERO.next());
        assert_eq!(
            st.step_corpus(
                Some(stale),
                extent(0, 5),
                OutputGeneration::ZERO,
                applied,
                0.01
            ),
            CorpusRequest::NotNeeded,
            "the request that is in flight is still owed its reply"
        );
        assert!(st.last_known_extent.is_none());
        assert_eq!(st.buffer_request_state, BufferRequestState::Pending);

        st.corpus_request_failed();
        assert!(matches!(
            st.step_corpus(None, extent(0, 5), OutputGeneration::ZERO, applied, 0.02),
            CorpusRequest::RetryAfter(_)
        ));
        assert_eq!(
            st.step_corpus(None, extent(0, 5), OutputGeneration::ZERO, applied, 0.5),
            CorpusRequest::Send
        );
        let fresh = corpus_at(extent(0, 5), applied);
        let _ = st.step_corpus(
            Some(fresh),
            extent(0, 5),
            OutputGeneration::ZERO,
            applied,
            0.51,
        );
        assert!(st.last_known_extent.is_some());
    }

    /// A reply cut at the applied generation, or at a newer one the pane has
    /// yet to follow, is accepted: the follow that comes drops it again if it
    /// has to.
    #[test]
    fn a_reply_at_or_after_the_applied_reflow_is_accepted() {
        for cut in [
            ReflowGeneration::ZERO.next(),
            ReflowGeneration::ZERO.next().next(),
        ] {
            let mut st = SearchState::default();
            let applied = ReflowGeneration::ZERO.next();
            let _ = st.step_corpus(
                Some(corpus_at(extent(0, 5), cut)),
                extent(0, 5),
                OutputGeneration::ZERO,
                applied,
                0.0,
            );
            assert!(st.last_known_extent.is_some(), "cut at {cut:?}");
        }
    }

    /// An open search with a corpus, matches, a request just made and another
    /// still in flight.
    fn search_with_matches_and_a_pending_request() -> SearchState {
        let mut st = SearchState {
            is_open: true,
            query: "needle".to_owned(),
            regex_mode: true,
            case_sensitive: true,
            ..SearchState::default()
        };
        let _ = st.step_corpus(
            Some(corpus(extent(0, 50))),
            extent(0, 50),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            1.0,
        );
        st.wait_until_corpus_taken();
        st.replace_matches(vec![MatchSpan {
            row: RowNumber::new(3),
            col_start: 0,
            col_end: 5,
        }]);
        assert_eq!(
            st.step_corpus(
                None,
                extent(1, 50),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                2.0
            ),
            CorpusRequest::Send,
            "fixture: a request is in flight"
        );
        st
    }

    #[test]
    fn a_reflow_drops_the_matches_and_the_corpus_but_keeps_the_query() {
        let mut st = search_with_matches_and_a_pending_request();

        st.invalidate_for_reflow();

        assert_eq!(st.matches, Vec::new());
        assert_eq!(st.current(), None);
        assert!(st.last_known_extent.is_none());
        assert_eq!(st.last_known_extent, None);
        assert_eq!(st.searched_extent, None);
        assert_eq!(st.query, "needle");
        assert!(st.regex_mode && st.case_sensitive, "the toggles are kept");
    }

    /// The throttle and the in-flight request both hold a refresh back; a
    /// reflow must get past both, because the request in flight may predate it.
    #[test]
    fn a_reflow_makes_the_next_corpus_request_immediate() {
        let mut st = search_with_matches_and_a_pending_request();
        assert_eq!(
            st.step_corpus(
                None,
                extent(1, 50),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                2.01
            ),
            CorpusRequest::NotNeeded,
            "fixture: the pending request holds a new one back"
        );

        st.invalidate_for_reflow();

        assert_eq!(
            st.step_corpus(
                None,
                extent(1, 50),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                2.01
            ),
            CorpusRequest::Send,
            "inside the throttle, with a request already in flight"
        );
    }

    #[test]
    fn a_reflow_leaves_a_closed_search_alone() {
        let mut st = SearchState {
            buffer_request_state: BufferRequestState::Pending,
            last_corpus_request_at: Some(4.0),
            ..SearchState::default()
        };

        st.invalidate_for_reflow();

        assert_eq!(st.buffer_request_state, BufferRequestState::Pending);
        assert_eq!(st.last_corpus_request_at, Some(4.0));
    }

    #[test]
    fn the_first_corpus_request_is_immediate() {
        let mut st = SearchState::default();
        assert_eq!(
            st.step_corpus(
                None,
                extent(0, 50),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                0.0
            ),
            CorpusRequest::Send
        );
        assert_eq!(st.buffer_request_state, BufferRequestState::Pending);
        // Nothing more while that request is in flight, however long it takes.
        assert_eq!(
            st.step_corpus(
                None,
                extent(0, 50),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                10.0
            ),
            CorpusRequest::NotNeeded
        );
    }

    /// The bug: at capacity the live extent advances while the request is in
    /// flight, so the reply never equalled it and was discarded, forever.
    #[test]
    fn a_reply_older_than_the_live_extent_is_accepted() {
        let mut st = SearchState::default();
        assert_eq!(
            st.step_corpus(
                None,
                extent(100, 1000),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                0.0
            ),
            CorpusRequest::Send
        );
        // Three rows were evicted before the reply arrived.
        let _ = st.step_corpus(
            Some(corpus(extent(100, 1000))),
            extent(103, 1000),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            0.016,
        );
        assert!(st.last_known_extent.is_some(), "the reply must be kept");
        assert_eq!(st.last_known_extent, Some(extent(100, 1000)));
        assert_eq!(
            st.buffer_request_state,
            BufferRequestState::Idle,
            "the exchange completed"
        );
        assert!(
            st.needs_refresh(),
            "matches must be recomputed from the new corpus even with an unchanged query"
        );
    }

    #[test]
    fn accepting_a_corpus_does_not_re_request_within_the_interval() {
        let mut st = SearchState::default();
        let _ = st.step_corpus(
            None,
            extent(100, 1000),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            0.0,
        );
        // Reply accepted at once, but the live extent has already moved on.
        let _ = st.step_corpus(
            Some(corpus(extent(100, 1000))),
            extent(101, 1000),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            0.016,
        );
        st.wait_until_corpus_taken();
        assert!(
            matches!(
                st.step_corpus(
                    None,
                    extent(101, 1000),
                    OutputGeneration::ZERO,
                    ReflowGeneration::ZERO,
                    0.016
                ),
                CorpusRequest::RetryAfter(_)
            ),
            "rate-limited: the last request was 16 ms ago"
        );
        let due = SearchState::CORPUS_REFRESH_INTERVAL_SECONDS;
        assert!(matches!(
            st.step_corpus(
                None,
                extent(120, 1000),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                due - 0.001
            ),
            CorpusRequest::RetryAfter(_)
        ));
        assert_eq!(
            st.step_corpus(
                None,
                extent(120, 1000),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                due
            ),
            CorpusRequest::Send,
            "the interval has elapsed and the extent advanced"
        );
    }

    /// A stale corpus held back by the throttle owes a trailing request: the
    /// state reports how long until it is due, so the caller can schedule the
    /// frame that makes it. Without that frame an idle window would never
    /// catch the search up.
    #[test]
    fn a_throttled_request_reports_the_time_remaining() {
        let mut st = SearchState::default();
        assert_eq!(
            st.step_corpus(
                None,
                extent(100, 1000),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                1.0
            ),
            CorpusRequest::Send
        );
        let _ = st.step_corpus(
            Some(corpus(extent(100, 1000))),
            extent(100, 1000),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            1.01,
        );

        st.wait_until_corpus_taken();

        let CorpusRequest::RetryAfter(remaining) = st.step_corpus(
            None,
            extent(105, 1000),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            1.1,
        ) else {
            panic!("a stale corpus inside the throttle must report the wait");
        };
        let expected = SearchState::CORPUS_REFRESH_INTERVAL_SECONDS - 0.1;
        assert!(
            (remaining.as_secs_f64() - expected).abs() < 1e-6,
            "remaining {remaining:?} should be the throttle left after 0.1 s"
        );

        // Once that time has passed the request is made, not deferred again.
        assert_eq!(
            st.step_corpus(
                None,
                extent(105, 1000),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                1.0 + SearchState::CORPUS_REFRESH_INTERVAL_SECONDS
            ),
            CorpusRequest::Send
        );
    }

    /// Nothing is owed while a request is in flight or when the corpus is
    /// current, so an idle search schedules no wake.
    #[test]
    fn no_wake_is_owed_when_nothing_is_stale_or_a_request_is_in_flight() {
        let mut st = SearchState::default();
        assert_eq!(
            st.step_corpus(
                None,
                extent(0, 50),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                0.0
            ),
            CorpusRequest::Send
        );
        assert_eq!(
            st.step_corpus(
                None,
                extent(9, 50),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                0.01
            ),
            CorpusRequest::NotNeeded,
            "in flight: the reply is what wakes the window"
        );
        let _ = st.step_corpus(
            Some(corpus(extent(9, 50))),
            extent(9, 50),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            0.02,
        );
        assert_eq!(
            st.step_corpus(
                None,
                extent(9, 50),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                0.03
            ),
            CorpusRequest::NotNeeded,
            "current corpus: nothing to catch up"
        );
    }

    #[test]
    fn an_unchanged_extent_is_never_re_requested() {
        let mut st = SearchState::default();
        let _ = st.step_corpus(
            None,
            extent(0, 50),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            0.0,
        );
        let _ = st.step_corpus(
            Some(corpus(extent(0, 50))),
            extent(0, 50),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            0.01,
        );
        for frame in 0..100 {
            let now = 1.0 + f64::from(frame);
            assert_eq!(
                st.step_corpus(
                    None,
                    extent(0, 50),
                    OutputGeneration::ZERO,
                    ReflowGeneration::ZERO,
                    now
                ),
                CorpusRequest::NotNeeded
            );
        }
    }

    /// At capacity under continuous eviction -- the live extent advances every
    /// frame -- over ten seconds at 60 fps: every reply is accepted, and the
    /// number of requests stays near the rate limit, not near the frame count.
    #[test]
    fn at_capacity_under_continuous_eviction_replies_are_accepted_and_requests_rate_limited() {
        let mut st = SearchState::default();
        let mut requests = 0_u32;
        let mut accepted = 0_u32;
        // The PTY thread answers one frame after the request, with the extent
        // it had at that moment.
        let mut in_flight: Option<BufferExtent> = None;
        let frames = 600_u32; // 10 s at 60 fps
        for frame in 0..frames {
            let now = f64::from(frame) / 60.0;
            let live = extent(u64::from(frame), 10_000);
            let reply = in_flight.take().map(corpus);
            let had_reply = reply.is_some();
            if st.step_corpus(
                reply,
                live,
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                now,
            ) == CorpusRequest::Send
            {
                requests += 1;
                in_flight = Some(live);
            }
            st.wait_until_corpus_taken();
            if had_reply {
                accepted += 1;
                assert!(st.last_known_extent.is_some());
            }
        }
        assert_eq!(accepted, requests - u32::from(in_flight.is_some()));
        assert!(accepted >= 30, "replies are consumed, got {accepted}");
        // 10 s / 0.25 s = 40 requests at most, plus the first.
        assert!(requests <= 41, "requests must be rate-limited: {requests}");
        assert!(requests >= 30, "but refreshed regularly: {requests}");
    }

    #[test]
    fn a_failed_send_releases_the_pending_request() {
        let mut st = SearchState::default();
        assert_eq!(
            st.step_corpus(
                None,
                extent(0, 5),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                0.0
            ),
            CorpusRequest::Send
        );
        st.corpus_request_failed();
        assert_eq!(st.buffer_request_state, BufferRequestState::Idle);
        // The failed attempt still counts against the rate limit.
        assert!(matches!(
            st.step_corpus(
                None,
                extent(0, 5),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                0.01
            ),
            CorpusRequest::RetryAfter(_)
        ));
        assert_eq!(
            st.step_corpus(
                None,
                extent(0, 5),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                1.0
            ),
            CorpusRequest::Send
        );
    }

    #[test]
    fn closing_search_resets_the_corpus_exchange() {
        let mut st = SearchState::default();
        let _ = st.step_corpus(
            None,
            extent(0, 5),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            3.0,
        );
        let _ = st.step_corpus(
            Some(corpus(extent(0, 5))),
            extent(0, 5),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            3.1,
        );
        st.close();
        assert_eq!(st.last_corpus_request_at, Some(3.0));
        assert_eq!(st.throttle, RequestThrottle::CostOnly);
        assert_eq!(st.searched_extent, None);
        assert_eq!(
            st.step_corpus(
                None,
                extent(0, 5),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                3.2
            ),
            CorpusRequest::Send,
            "reopening is not delayed by the previous session's rate limit"
        );
    }

    fn span(row: u64) -> MatchSpan {
        MatchSpan {
            row: RowNumber::new(row),
            col_start: 0,
            col_end: 1,
        }
    }

    #[test]
    fn a_corpus_refresh_keeps_the_focused_match_when_it_survives() {
        let mut st = SearchState {
            query: "x".to_owned(),
            ..SearchState::default()
        };
        st.replace_matches(vec![span(10), span(20), span(30)]);
        st.current_match = 1;
        // Same query, a newer corpus: row 10 was evicted, row 40 is new.
        st.replace_matches(vec![span(20), span(30), span(40)]);
        assert_eq!(st.current(), Some(span(20)), "focus follows the row");
        // The focused match itself vanished: back to the first.
        st.replace_matches(vec![span(30), span(40)]);
        assert_eq!(st.current_match, 0);
    }

    /// Move every match one row down, and drop the match on `gone`.
    fn shift_down(gone: u64) -> impl Fn(MatchSpan) -> Option<MatchSpan> {
        move |m| {
            (m.row != RowNumber::new(gone)).then_some(MatchSpan {
                row: m.row.saturating_add(1),
                ..m
            })
        }
    }

    fn open_search_with(matches: Vec<MatchSpan>, focused: usize) -> SearchState {
        let mut st = SearchState {
            is_open: true,
            query: "x".to_owned(),
            ..SearchState::default()
        };
        st.replace_matches(matches);
        st.current_match = focused;
        st
    }

    #[test]
    fn translated_matches_keep_the_focused_match_and_the_throttle() {
        let mut st = open_search_with(vec![span(10), span(20), span(30)], 2);
        st.last_corpus_request_at = Some(5.0);

        st.translate_matches_from(RowNumber::ZERO, shift_down(u64::MAX));

        assert_eq!(st.matches, vec![span(11), span(21), span(31)]);
        assert_eq!(st.current(), Some(span(31)));
        assert_eq!(st.last_corpus_request_at, Some(5.0), "throttle kept");
    }

    #[test]
    fn a_dropped_focused_match_focuses_the_next_survivor() {
        let mut st = open_search_with(vec![span(10), span(20), span(30)], 1);

        st.translate_matches_from(RowNumber::ZERO, shift_down(20));

        assert_eq!(st.matches, vec![span(11), span(31)]);
        assert_eq!(st.current(), Some(span(31)));
    }

    #[test]
    fn a_dropped_last_focused_match_focuses_the_last_survivor() {
        let mut st = open_search_with(vec![span(10), span(20), span(30)], 2);

        st.translate_matches_from(RowNumber::ZERO, shift_down(30));

        assert_eq!(st.current(), Some(span(21)));
    }

    #[test]
    fn dropping_every_match_leaves_none_focused() {
        let mut st = open_search_with(vec![span(10)], 0);

        st.translate_matches_from(RowNumber::ZERO, shift_down(10));

        assert_eq!(st.matches, Vec::new());
        assert_eq!(st.current_match, 0);
    }

    #[test]
    fn translating_matches_keeps_the_corpus() {
        let mut st = SearchState {
            is_open: true,
            ..SearchState::default()
        };
        let _ = st.step_corpus(
            Some(corpus(extent(0, 5))),
            extent(0, 5),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            1.0,
        );
        st.replace_matches(vec![span(1)]);

        st.translate_matches_from(RowNumber::ZERO, shift_down(u64::MAX));

        assert_eq!(st.last_known_extent, Some(extent(0, 5)));
        assert_eq!(
            st.matches,
            vec![span(2)],
            "matches kept until the next corpus"
        );
    }

    /// The first row number of the alternate screen.
    const ALTERNATE: u64 = 1 << 63;

    /// Matches in row order, several often on one row; `gaps` are the rows
    /// from one match to the next.
    fn spans_on(first: u64, gaps: &[usize]) -> Vec<MatchSpan> {
        gaps.iter()
            .enumerate()
            .scan(RowNumber::new(first), |row, (col, &gap)| {
                *row = row.saturating_add(gap);
                Some(MatchSpan {
                    row: *row,
                    col_start: col,
                    col_end: col,
                })
            })
            .collect()
    }

    /// One generated splice.
    #[derive(Debug, Clone)]
    struct Splice {
        screen: u64,
        at: u64,
        removed: usize,
        inserted: usize,
        /// Insert where the splice before this one ended its own insert, so
        /// that the two merge.
        continues: bool,
    }

    fn splices_strategy() -> impl Strategy<Value = Vec<Splice>> {
        let splice = (
            prop_oneof![4 => Just(0_u64), 1 => Just(ALTERNATE)],
            0..70_u64,
            0..5_usize,
            0..5_usize,
            prop::bool::weighted(0.3),
        )
            .prop_map(|(screen, at, removed, inserted, continues)| Splice {
                screen,
                at,
                removed,
                inserted,
                continues,
            });
        prop::collection::vec(splice, 0..8)
    }

    /// The splices as one remap, and how many were given to it.
    fn remap_of(splices: &[Splice]) -> (ReflowRemap, usize) {
        let mut remap = ReflowRemap::default();
        let mut inserted_up_to = None;
        for splice in splices {
            let old_end = RowNumber::new(splice.screen + 100);
            let (at, removed, old_end) = match inserted_up_to {
                Some((at, end)) if splice.continues => (at, 0, end),
                _ => (
                    RowNumber::new(splice.screen + splice.at),
                    splice.removed,
                    old_end,
                ),
            };
            remap.chain(ReflowRemap::splice(at, removed, splice.inserted, old_end));
            inserted_up_to = (removed == 0 && splice.inserted > 0).then(|| {
                (
                    at.saturating_add(splice.inserted),
                    old_end.saturating_add(splice.inserted),
                )
            });
        }
        (remap, splices.len())
    }

    #[test]
    fn carrying_only_the_affected_matches_matches_carrying_every_one() {
        const SEEN: [&str; 11] = [
            "no matches",
            "every match dropped",
            "focus before the affected rows",
            "focused match dropped",
            "focus past a dropped match",
            "matches changed",
            "matches unchanged",
            "stages merged",
            "stages left apart",
            "as many removed as inserted",
            "both screens",
        ];
        let strategy = (
            prop_oneof![
                3 => prop::collection::vec(0..4_usize, 0..40),
                1 => prop::collection::vec(0..4_usize, 0..3),
            ],
            prop::option::weighted(0.3, prop::collection::vec(0..4_usize, 1..20)),
            splices_strategy(),
            any::<prop::sample::Index>(),
        );
        let seen = std::cell::RefCell::new([0_usize; SEEN.len()]);
        TestRunner::new_with_rng(
            ProptestConfig::with_cases(20_000),
            TestRng::deterministic_rng(RngAlgorithm::ChaCha),
        )
        .run(&strategy, |(primary, alternate, splices, focus)| {
            let mut spans = spans_on(0, &primary);
            if let Some(alternate) = &alternate {
                spans.extend(spans_on(ALTERNATE, alternate));
            }
            let focused = if spans.is_empty() {
                0
            } else {
                focus.index(spans.len())
            };
            let (remap, given) = remap_of(&splices);

            let mut walked = open_search_with(spans.clone(), focused);
            let mut carried = open_search_with(spans.clone(), focused);
            let before = carried.matches_generation;
            walked.translate_matches_by_walking(&remap);
            let visited = carried.translate_matches(&remap);

            prop_assert_eq!(&carried.matches, &walked.matches);
            prop_assert_eq!(carried.current_match, walked.current_match);
            prop_assert_eq!(carried.matches_generation, walked.matches_generation);
            let changed = carried.matches_generation != before;
            prop_assert_eq!(changed, carried.matches != spans);

            let first = remap.first_affected_row();
            let unaffected = spans
                .iter()
                .take_while(|span| first.is_none_or(|first| span.row < first))
                .count();
            prop_assert_eq!(visited, spans.len() - unaffected);

            let dropped = |span: &MatchSpan| carry_span([&remap], *span).is_none();
            let situations = [
                spans.is_empty(),
                !spans.is_empty() && carried.matches.is_empty(),
                visited > 0 && focused < unaffected,
                spans.get(focused).is_some_and(dropped),
                spans.iter().take(focused).any(dropped)
                    && spans.get(focused).is_some_and(|span| !dropped(span)),
                changed,
                !changed && visited > 0,
                remap.stage_count() < given,
                remap.stage_count() > 1,
                splices
                    .iter()
                    .any(|s| s.removed > 0 && s.removed == s.inserted),
                alternate.is_some() && splices.iter().any(|s| s.screen == ALTERNATE),
            ];
            for (count, happened) in seen.borrow_mut().iter_mut().zip(situations) {
                *count += usize::from(happened);
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
        for (name, count) in SEEN.iter().zip(seen.into_inner()) {
            assert!(count > 100, "{name}: {count}");
        }
    }

    /// A flood under a pinned line renumbers that line alone, so it is the only
    /// thing the search may look at, however much it holds.
    #[test]
    fn a_scroll_above_a_pinned_line_visits_only_its_matches() {
        let mut matches: Vec<_> = (0..100_000).map(span).collect();
        matches.push(span(200_000));
        let mut st = open_search_with(matches, 7);
        let before = st.matches_generation;

        let visited = st.translate_matches(&ReflowRemap::splice(
            RowNumber::new(150_000),
            0,
            1,
            RowNumber::new(200_001),
        ));

        assert_eq!(visited, 1);
        assert_eq!(st.matches.last(), Some(&span(200_001)));
        assert_eq!(st.matches[99_999], span(99_999));
        assert_eq!(st.current_match, 7);
        assert_ne!(st.matches_generation, before);
    }

    #[test]
    fn a_changed_query_focuses_the_first_match() {
        let mut st = SearchState {
            query: "x".to_owned(),
            ..SearchState::default()
        };
        st.replace_matches(vec![span(10), span(20)]);
        st.current_match = 1;
        st.query = "y".to_owned();
        st.replace_matches(vec![span(10), span(20)]);
        assert_eq!(st.current_match, 0);
    }

    // ── SelectionState::finalize_interrupted_drag tests ──

    #[test]
    fn finalize_interrupted_drag_keeps_real_selection() {
        // Interrupting a drag that has already produced a real
        // range (anchor != end) must KEEP anchor/end so the selection
        // survives — only `is_selecting` is cleared.
        let mut sel = SelectionState {
            anchor: Some(LogicalCell {
                col: 0,
                row: RowNumber::new(0),
            }),
            end: Some(LogicalCell {
                col: 5,
                row: RowNumber::new(0),
            }),
            is_selecting: true,
            shape: SelectionShape::Linear,
            unit: None,
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };
        sel.finalize_interrupted_drag();
        assert_eq!(
            sel.anchor,
            Some(LogicalCell {
                col: 0,
                row: RowNumber::new(0)
            }),
            "anchor must be unchanged"
        );
        assert_eq!(
            sel.end,
            Some(LogicalCell {
                col: 5,
                row: RowNumber::new(0)
            }),
            "end must be unchanged"
        );
        assert!(!sel.is_selecting, "is_selecting must be cleared");
        assert!(sel.has_selection(), "the real selection must be kept");
    }

    #[test]
    fn finalize_interrupted_drag_clears_point_selection() {
        // A drag interrupted before it ever moved past its
        // starting cell (anchor == end) has no real range and must be
        // fully cleared rather than left stranded.
        let mut sel = SelectionState {
            anchor: Some(LogicalCell {
                col: 3,
                row: RowNumber::new(1),
            }),
            end: Some(LogicalCell {
                col: 3,
                row: RowNumber::new(1),
            }),
            is_selecting: true,
            shape: SelectionShape::Linear,
            unit: None,
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };
        sel.finalize_interrupted_drag();
        assert!(sel.anchor.is_none(), "point selection anchor must clear");
        assert!(sel.end.is_none(), "point selection end must clear");
        assert!(!sel.is_selecting);
    }

    /// A one-cell selection made by a double click on a unit with `text`.
    fn one_cell_unit_selection(text: UnitText) -> SelectionState {
        let cell = LogicalCell {
            col: 3,
            row: RowNumber::new(1),
        };
        SelectionState {
            anchor: Some(cell),
            end: Some(cell),
            is_selecting: true,
            unit: Some(SelectionUnit {
                start: cell,
                end: cell,
                text,
            }),
            ..SelectionState::default()
        }
    }

    #[test]
    fn a_one_cell_unit_holding_text_is_a_selection_and_a_blank_one_is_not() {
        assert!(one_cell_unit_selection(UnitText::Present).has_selection());
        assert!(!one_cell_unit_selection(UnitText::Blank).has_selection());
    }

    #[test]
    fn finalize_interrupted_drag_keeps_a_one_cell_unit_holding_text() {
        let mut sel = one_cell_unit_selection(UnitText::Present);
        sel.finalize_interrupted_drag();
        assert!(sel.anchor.is_some());
        assert!(!sel.is_selecting);

        let mut blank = one_cell_unit_selection(UnitText::Blank);
        blank.finalize_interrupted_drag();
        assert!(blank.anchor.is_none(), "a blank unit is cleared");
    }

    #[test]
    fn finalize_interrupted_drag_keeps_a_unit_whose_answer_is_awaited() {
        let mut sel = one_cell_unit_selection(UnitText::Blank);
        sel.pending_unit = Some(PendingUnit {
            request: UnitRequestId::FIRST,
        });
        sel.finalize_interrupted_drag();
        assert!(sel.anchor.is_some(), "kept while the answer is awaited");
        assert!(!sel.is_selecting);
    }

    #[test]
    fn finalize_interrupted_drag_clears_when_end_none() {
        // An anchor with no tracked end (e.g. interrupted before
        // the first `PointerMoved`) is not a real selection and must clear.
        let mut sel = SelectionState {
            anchor: Some(LogicalCell {
                col: 2,
                row: RowNumber::new(2),
            }),
            end: None,
            is_selecting: true,
            shape: SelectionShape::Linear,
            unit: None,
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };
        sel.finalize_interrupted_drag();
        assert!(sel.anchor.is_none());
        assert!(sel.end.is_none());
        assert!(!sel.is_selecting);
    }

    #[test]
    fn finalize_interrupted_drag_then_next_press_not_stuck() {
        // After keeping a real selection, the state machine
        // must not be stranded — a subsequent `clear()` (simulating the
        // "clear existing selection" branch a fresh primary press takes)
        // must fully reset the state so a new anchor/end can be set.
        let mut sel = SelectionState {
            anchor: Some(LogicalCell {
                col: 0,
                row: RowNumber::new(0),
            }),
            end: Some(LogicalCell {
                col: 5,
                row: RowNumber::new(0),
            }),
            is_selecting: true,
            shape: SelectionShape::Linear,
            unit: None,
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };
        sel.finalize_interrupted_drag();
        assert!(
            sel.has_selection(),
            "kept selection must be visible after finalize"
        );

        // Simulate the next press's "clear existing selection" step.
        sel.clear();
        assert!(!sel.has_selection(), "clear() must fully reset selection");
        assert!(sel.anchor.is_none());
        assert!(sel.end.is_none());

        // A fresh drag can now start without interference from stale state.
        sel.anchor = Some(LogicalCell {
            col: 1,
            row: RowNumber::new(1),
        });
        sel.end = Some(LogicalCell {
            col: 1,
            row: RowNumber::new(1),
        });
        sel.is_selecting = true;
        assert_eq!(sel.anchor, sel.end, "fresh point selection can be set");
    }

    #[test]
    fn cursor_animation_snap_threshold() {
        let mut vs = ViewState::new();
        // Place visual very close to target (within SNAP_THRESHOLD of 0.01).
        vs.cursor_visual_col = 9.995;
        vs.cursor_visual_row = 4.998;

        let animating = vs.update_cursor_animation(10.0, 5.0, true, Duration::from_millis(150));

        assert!(!animating, "should snap when within threshold, not animate");
        assert!(
            (vs.cursor_visual_col - 10.0).abs() < f32::EPSILON,
            "visual col should snap to target"
        );
        assert!(
            (vs.cursor_visual_row - 5.0).abs() < f32::EPSILON,
            "visual row should snap to target"
        );
    }

    // ── Kitty animated image playback ──────────────────

    use freminal_terminal_emulator::{AnimationControl, ImageFrame, ImageUsageHint};

    /// Build a tiny (1x1 pixel) `InlineImage` for animation-tick tests.
    ///
    /// `n_extra_frames` additional frames are appended (so `frame_count()` is
    /// `1 + n_extra_frames`); every frame (root and extra) shares `gap_ms`.
    fn anim_image(
        id: u64,
        n_extra_frames: usize,
        gap_ms: u32,
        run_mode: AnimationRunMode,
        loop_count: u32,
    ) -> InlineImage {
        let frames = (0..n_extra_frames)
            .map(|_| ImageFrame {
                pixels: Arc::from(vec![0u8; 4]),
                gap_ms,
                usage_hint: ImageUsageHint::Persistent,
            })
            .collect();
        InlineImage {
            id,
            pixels: Arc::from(vec![0u8; 4]),
            pixel_format: freminal_terminal_emulator::ImagePixelFormat::Rgba8,
            width_px: 1,
            height_px: 1,
            frames,
            root_gap_ms: gap_ms,
            animation: AnimationControl {
                run_mode,
                loop_count,
                ..AnimationControl::default()
            },
            usage_hint: ImageUsageHint::Persistent,
        }
    }

    #[test]
    fn a_tick_over_n_animated_images_sizes_the_clock_map_once() {
        const N: usize = 5;
        let mut vs = ViewState::new();
        let images: HashMap<u64, Arc<InlineImage>> = (1..=5u64)
            .map(|id| {
                (
                    id,
                    Arc::new(anim_image(id, 3, 40, AnimationRunMode::Running, 0)),
                )
            })
            .collect();

        vs.tick_image_animations(BufferType::Primary, &images);
        assert_eq!(vs.image_anim_clocks.len(), N);
        assert!(vs.image_anim_clocks.capacity() >= N);

        vs.tick_image_animations(BufferType::Primary, &images);
        assert_eq!(
            vs.image_anim_clocks.len(),
            N,
            "a second tick over the same images adds no clocks"
        );
    }

    #[test]
    fn a_screen_switch_between_same_id_animated_images_carries_no_playback_state() {
        let mut vs = ViewState::new();
        let primary_key = ImageKey::new(BufferType::Primary, 1);
        let alternate_key = ImageKey::new(BufferType::Alternate, 1);

        // The primary screen's image 1 is on frame 3 with one loop done.
        let mut primary_images = HashMap::new();
        primary_images.insert(
            1,
            Arc::new(anim_image(1, 4, 40, AnimationRunMode::Running, 1)),
        );
        vs.seed_anim_clock_for_test(1, 3, Duration::ZERO, 1);
        vs.tick_image_animations(BufferType::Primary, &primary_images);
        assert_eq!(vs.selected_frame(BufferType::Primary, 1), 3);
        assert_eq!(vs.image_anim_clocks[&primary_key].loops_done, 1);

        // Switch to the alternate screen, whose image 1 is another animation:
        // it starts from its own, fresh clock, and the primary's is gone.
        let mut alternate_images = HashMap::new();
        alternate_images.insert(
            1,
            Arc::new(anim_image(1, 6, 40, AnimationRunMode::Running, 1)),
        );
        vs.tick_image_animations(BufferType::Alternate, &alternate_images);
        assert_eq!(
            vs.selected_frame(BufferType::Alternate, 1),
            1,
            "the alternate image does not inherit the primary image's frame"
        );
        assert_eq!(
            vs.image_anim_clocks[&alternate_key].loops_done, 0,
            "nor its loop count"
        );
        assert!(
            !vs.image_anim_clocks.contains_key(&primary_key),
            "the inactive screen's clock is pruned"
        );
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            1,
            "and the primary has no clock to report while it is away"
        );

        // The alternate image plays on to frame 2 with two loops done...
        if let Some(clock) = vs.image_anim_clocks.get_mut(&alternate_key) {
            clock.current_frame = 2;
            clock.loops_done = 2;
        }
        vs.tick_image_animations(BufferType::Alternate, &alternate_images);
        assert_eq!(vs.selected_frame(BufferType::Alternate, 1), 2);

        // ... and switching back starts the primary image afresh (a kitty
        // client cannot observe a restart), not on the alternate's frame 2.
        vs.tick_image_animations(BufferType::Primary, &primary_images);
        assert_eq!(vs.selected_frame(BufferType::Primary, 1), 1);
        assert_eq!(vs.image_anim_clocks[&primary_key].loops_done, 0);
        assert!(!vs.image_anim_clocks.contains_key(&alternate_key));
    }

    #[test]
    fn a_tick_for_one_screen_never_reads_the_other_screens_clock() {
        // A clock seeded for the primary screen's image 1 does not make the
        // alternate screen's image 1 report that frame, even though the
        // alternate map holds the same id.
        let mut vs = ViewState::new();
        vs.seed_anim_clock_for_test(1, 3, Duration::ZERO, 1);
        let mut images = HashMap::new();
        images.insert(
            1,
            Arc::new(anim_image(1, 4, 40, AnimationRunMode::Running, 1)),
        );

        vs.tick_image_animations(BufferType::Alternate, &images);

        assert_eq!(vs.selected_frame(BufferType::Alternate, 1), 1);
    }

    #[test]
    fn tick_still_image_is_noop() {
        let mut vs = ViewState::new();
        let mut images = HashMap::new();
        images.insert(
            1,
            Arc::new(anim_image(1, 0, 40, AnimationRunMode::Running, 1)),
        );

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert!(
            tick.changed.is_empty(),
            "a still image (no extra frames) must never report as changed"
        );
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            1,
            "a still image has no clock and always reports frame 1"
        );
        assert!(
            tick.next_due.is_none(),
            "a still image must not schedule a repaint"
        );
    }

    #[test]
    fn tick_running_advances_by_wall_clock() {
        let mut vs = ViewState::new();
        let mut images = HashMap::new();
        // 3 total frames (root + 2 extra), 40ms gap each.
        images.insert(
            1,
            Arc::new(anim_image(1, 2, 40, AnimationRunMode::Running, 1)),
        );
        // The clock started at frame 1 100ms ago, two whole gaps. A tick
        // takes one step, not two: there is no catch-up.
        vs.seed_anim_clock_for_test(1, 1, Duration::from_millis(100), 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert!(
            tick.changed.contains(&1),
            "image should be reported changed after advancing"
        );
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            2,
            "a tick advances one frame, even when two gaps have elapsed"
        );
    }

    #[test]
    fn tick_advances_exactly_one_gapful_frame_however_far_behind() {
        let mut vs = ViewState::new();
        let mut images = HashMap::new();
        images.insert(
            1,
            Arc::new(anim_image(1, 9, 40, AnimationRunMode::Running, 1)),
        );
        // Many hundreds of gaps behind, as after a long suspend.
        vs.seed_anim_clock_for_test(1, 1, Duration::from_secs(30), 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);
        assert_eq!(tick.changed, vec![1]);
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            2,
            "exactly one step, not a catch-up"
        );

        // The lag was dropped rather than carried: the very next tick is
        // not due yet.
        let again = vs.tick_image_animations(BufferType::Primary, &images);
        assert!(again.changed.is_empty(), "the lag was dropped, not carried");
        assert_eq!(vs.selected_frame(BufferType::Primary, 1), 2);
        assert!(
            again
                .next_due
                .is_some_and(|due| due <= Duration::from_millis(40))
        );
    }

    #[test]
    fn tick_running_wraps_to_first_frame_on_infinite_loop() {
        let mut vs = ViewState::new();
        let mut images = HashMap::new();
        // 3 total frames, infinite loop (loop_count = 1).
        images.insert(
            1,
            Arc::new(anim_image(1, 2, 40, AnimationRunMode::Running, 1)),
        );
        // Seed at the LAST frame (3), started just over one gap ago so
        // exactly one wrap occurs.
        vs.seed_anim_clock_for_test(1, 3, Duration::from_millis(50), 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert!(tick.changed.contains(&1), "wrap must report a change");
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            1,
            "infinite-loop animation must wrap from the last frame back to frame 1"
        );
    }

    #[test]
    fn tick_finite_loop_holds_at_last_frame_when_exhausted() {
        let mut vs = ViewState::new();
        let mut images = HashMap::new();
        // 3 total frames, finite loop_count = 2 (play 1 full loop then stop).
        images.insert(
            1,
            Arc::new(anim_image(1, 2, 40, AnimationRunMode::Running, 2)),
        );
        // Already completed the one allowed loop (loops_done = 1), sitting at
        // the last frame, started long enough ago that if it were going to
        // advance again it definitely would have.
        vs.seed_anim_clock_for_test(1, 3, Duration::from_secs(1), 1);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert!(
            tick.changed.is_empty(),
            "an exhausted finite-loop animation must hold, not advance"
        );
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            3,
            "must hold at the last frame once loop_count is exhausted"
        );
        assert!(
            tick.next_due.is_none(),
            "an animation holding at its end must not schedule further repaints"
        );
    }

    #[test]
    fn tick_stopped_holds_current_frame() {
        let mut vs = ViewState::new();
        let mut images = HashMap::new();
        images.insert(
            1,
            Arc::new(anim_image(1, 2, 40, AnimationRunMode::Stopped, 1)),
        );
        // Started long enough ago that a running animation would definitely
        // have advanced by now — proving Stopped truly holds.
        vs.seed_anim_clock_for_test(1, 2, Duration::from_secs(10), 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert!(
            tick.changed.is_empty(),
            "a stopped animation must never advance"
        );
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            2,
            "a stopped animation must hold its current frame"
        );
        assert!(
            tick.next_due.is_none(),
            "a stopped animation must not schedule a repaint"
        );
    }

    #[test]
    fn tick_prunes_clocks_for_vanished_images() {
        let mut vs = ViewState::new();
        vs.seed_anim_clock_for_test(99, 2, Duration::from_secs(1), 0);

        // `images` does not contain id 99 at all.
        let images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        let _ = vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(
            vs.selected_frame(BufferType::Primary, 99),
            1,
            "clock for a vanished image id must be pruned, reverting to frame 1"
        );
    }

    #[test]
    fn tick_run_loading_holds_at_last_frame_without_wrapping() {
        let mut vs = ViewState::new();
        let mut images = HashMap::new();
        // 3 total frames, RunLoading: waiting for more frames to arrive.
        images.insert(
            1,
            Arc::new(anim_image(1, 2, 40, AnimationRunMode::RunLoading, 1)),
        );
        vs.seed_anim_clock_for_test(1, 3, Duration::from_secs(1), 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert!(
            tick.changed.is_empty(),
            "RunLoading at the last frame must not advance"
        );
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            3,
            "RunLoading must hold at the last frame, never wrap to frame 1"
        );
    }

    #[test]
    fn tick_next_due_reflects_remaining_gap() {
        let mut vs = ViewState::new();
        let mut images = HashMap::new();
        images.insert(
            1,
            Arc::new(anim_image(1, 2, 40, AnimationRunMode::Running, 1)),
        );
        // 10ms into a 40ms gap: 30ms remaining, well short of a full step.
        vs.seed_anim_clock_for_test(1, 1, Duration::from_millis(10), 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert!(
            tick.changed.is_empty(),
            "10ms into a 40ms gap must not have advanced yet"
        );
        assert!(
            tick.next_due.is_some(),
            "a running, not-yet-due animation must schedule a repaint"
        );
        let due = tick.next_due.unwrap();
        assert!(
            due <= Duration::from_millis(40),
            "next_due must not exceed the frame gap, got {due:?}"
        );
        assert!(
            due > Duration::from_millis(0),
            "next_due must be positive, got {due:?}"
        );
    }

    #[test]
    fn clock_sees_unseen_events_only_when_a_generation_differs() {
        let now = Instant::now();
        let clock = ImageAnimationClock::new(now);
        let mut control = AnimationControl::default();
        assert!(
            !clock.has_unseen_events(&control),
            "a fresh clock and a fresh control agree"
        );

        control.loop_reset_generation = 1;
        assert!(clock.has_unseen_events(&control), "loop reset is an event");

        control = AnimationControl::default();
        control.seek.generation = 1;
        assert!(clock.has_unseen_events(&control), "a seek is an event");

        control = AnimationControl::default();
        control.record_deletion(2);
        assert!(clock.has_unseen_events(&control), "a deletion is an event");
    }

    #[test]
    fn advance_reports_the_time_left_when_the_gap_has_not_elapsed() {
        let img = anim_image(1, 2, 40, AnimationRunMode::Running, 1);
        let now = Instant::now();
        let mut clock = ImageAnimationClock::new(now);
        clock.frame_started = now.checked_sub(Duration::from_millis(10)).unwrap();

        let outcome = clock.advance(&img, &img.animation, 3, Duration::from_millis(40), now);

        assert_eq!(
            outcome,
            PlaybackOutcome::Waiting(Duration::from_millis(30)),
            "10 ms into a 40 ms gap leaves 30 ms"
        );
        assert_eq!(clock.current_frame, 1, "waiting does not move the clock");
    }

    #[test]
    fn tick_next_due_after_a_step_is_the_new_frames_gap() {
        let mut vs = ViewState::new();
        // Frame 2 has a 25 ms gap, so right after stepping onto it that is
        // the time to the next step.
        let images = single(with_gaps(
            anim_image(1, 2, 40, AnimationRunMode::Running, 1),
            40,
            &[25, 40],
        ));
        vs.seed_anim_clock_for_test(1, 1, Duration::from_millis(40), 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(tick.changed, vec![1]);
        let due = tick.next_due.unwrap();
        assert!(
            due <= Duration::from_millis(25) && due > Duration::ZERO,
            "next_due is bounded by the new frame's gap, got {due:?}"
        );
    }

    #[test]
    fn tick_with_unchanged_generations_still_applies_the_gap_change_of_a_stored_frame() {
        let mut vs = ViewState::new();
        let mut images = single(anim_image(1, 2, 40, AnimationRunMode::Running, 1));
        vs.seed_anim_clock_for_test(1, 1, Duration::from_millis(10), 0);
        vs.tick_image_animations(BufferType::Primary, &images);

        // The stored gap shrinks while no control generation changes: the
        // tick must read the stored gap, not a remembered one.
        Arc::make_mut(images.get_mut(&1).unwrap()).root_gap_ms = 5;
        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(tick.changed, vec![1], "10 ms exceeds the new 5 ms gap");
        assert_eq!(vs.selected_frame(BufferType::Primary, 1), 2);
    }

    /// Give `img` the stated gaps: the root's, then one per extra frame.
    fn with_gaps(mut img: InlineImage, root_gap_ms: u32, frame_gaps: &[u32]) -> InlineImage {
        img.root_gap_ms = root_gap_ms;
        for (frame, gap_ms) in img.frames.iter_mut().zip(frame_gaps) {
            frame.gap_ms = *gap_ms;
        }
        img
    }

    /// Back-date an existing clock without disturbing which one-shot events
    /// it has already seen.
    fn age_clock(vs: &mut ViewState, id: u64, ago: Duration) {
        let clock = vs
            .image_anim_clocks
            .get_mut(&ImageKey::new(BufferType::Primary, id))
            .unwrap();
        clock.frame_started = Instant::now().checked_sub(ago).unwrap();
    }

    fn single(img: InlineImage) -> HashMap<u64, Arc<InlineImage>> {
        HashMap::from([(img.id, Arc::new(img))])
    }

    #[test]
    fn tick_skips_gapless_frames() {
        let mut vs = ViewState::new();
        // Frames 2 and 3 are gapless; frames 1, 4 and 5 have a gap.
        let img = with_gaps(
            anim_image(1, 4, 40, AnimationRunMode::Running, 1),
            40,
            &[0, 0, 40, 40],
        );
        let images = single(img);
        vs.seed_anim_clock_for_test(1, 1, Duration::from_millis(100), 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(tick.changed, vec![1]);
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            4,
            "one step lands on the next gapful frame"
        );
    }

    #[test]
    fn tick_wraps_past_a_gapless_last_frame() {
        let mut vs = ViewState::new();
        let img = with_gaps(
            anim_image(1, 2, 40, AnimationRunMode::Running, 1),
            40,
            &[40, 0],
        );
        let images = single(img);
        vs.seed_anim_clock_for_test(1, 2, Duration::from_millis(100), 0);

        vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            1,
            "the gapless last frame is skipped"
        );
        assert_eq!(
            vs.image_anim_clocks[&ImageKey::new(BufferType::Primary, 1)].loops_done,
            1,
            "passing the end is a loop"
        );
    }

    #[test]
    fn tick_all_gapless_image_holds_and_does_not_spin() {
        let mut vs = ViewState::new();
        let img = with_gaps(
            anim_image(1, 3, 40, AnimationRunMode::Running, 1),
            0,
            &[0, 0, 0],
        );
        let images = single(img);
        vs.seed_anim_clock_for_test(1, 2, Duration::from_secs(5), 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert!(tick.changed.is_empty(), "nothing moved");
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            2,
            "no frame has a gap to move to"
        );
        assert!(
            tick.next_due.is_none(),
            "an all-gapless animation schedules no repaint"
        );
    }

    #[test]
    fn tick_running_skips_a_gapless_root_until_it_gets_a_gap() {
        let mut vs = ViewState::new();
        // Root gapless (the default), frames 2 and 3 at 40 ms.
        let mut images = single(with_gaps(
            anim_image(1, 2, 40, AnimationRunMode::Running, 1),
            0,
            &[40, 40],
        ));

        // A fresh clock starts on the gapless root and leaves it at once.
        vs.tick_image_animations(BufferType::Primary, &images);
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            2,
            "the root is not shown in a running loop"
        );

        // The loop wraps from the last frame past the root to frame 2.
        vs.seed_anim_clock_for_test(1, 3, Duration::from_millis(100), 0);
        vs.tick_image_animations(BufferType::Primary, &images);
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            2,
            "the gapless root is skipped on every loop"
        );

        // Once the root has a gap it takes its turn.
        Arc::make_mut(images.get_mut(&1).unwrap()).root_gap_ms = 40;
        vs.seed_anim_clock_for_test(1, 3, Duration::from_millis(100), 0);
        vs.tick_image_animations(BufferType::Primary, &images);
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            1,
            "a root with a gap is part of the loop"
        );
    }

    #[test]
    fn tick_seek_is_applied_once_and_does_not_snap_back() {
        let mut vs = ViewState::new();
        let mut img = anim_image(1, 2, 40, AnimationRunMode::Running, 1);
        img.animation.seek.generation = 1;
        img.animation.seek.frame = 3;
        let images = single(img);
        vs.seed_anim_clock_for_test(1, 1, Duration::ZERO, 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);
        assert_eq!(tick.changed, vec![1]);
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            3,
            "the seek shows its frame"
        );

        // The animation then plays on from the sought frame. The control
        // still carries the same seek, and must not re-snap to it.
        age_clock(&mut vs, 1, Duration::from_millis(100));
        vs.tick_image_animations(BufferType::Primary, &images);
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            1,
            "frame 3 wrapped to frame 1; the seek was consumed, not sticky"
        );
    }

    #[test]
    fn tick_seek_to_the_showing_frame_does_not_restart_its_timer() {
        let mut vs = ViewState::new();
        let mut img = anim_image(1, 2, 40, AnimationRunMode::Running, 1);
        img.animation.seek.generation = 1;
        img.animation.seek.frame = 2;
        let images = single(img);
        vs.seed_anim_clock_for_test(1, 2, Duration::from_millis(30), 0);
        let started = vs.image_anim_clocks[&ImageKey::new(BufferType::Primary, 1)].frame_started;

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert!(
            tick.changed.is_empty(),
            "seeking to the frame on screen changes nothing"
        );
        assert_eq!(
            vs.image_anim_clocks[&ImageKey::new(BufferType::Primary, 1)].frame_started,
            started
        );
    }

    #[test]
    fn tick_seek_to_a_missing_frame_is_ignored() {
        let mut vs = ViewState::new();
        let mut img = anim_image(1, 2, 40, AnimationRunMode::Stopped, 1);
        img.animation.seek.generation = 1;
        img.animation.seek.frame = 9;
        let images = single(img);
        vs.seed_anim_clock_for_test(1, 2, Duration::ZERO, 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert!(tick.changed.is_empty(), "nothing moved");
        assert_eq!(vs.selected_frame(BufferType::Primary, 1), 2);
    }

    #[test]
    fn tick_seek_onto_a_gapless_frame_of_a_running_animation_advances_at_once() {
        let mut vs = ViewState::new();
        let mut img = with_gaps(
            anim_image(1, 2, 40, AnimationRunMode::Running, 1),
            40,
            &[0, 40],
        );
        img.animation.seek.generation = 1;
        img.animation.seek.frame = 2;
        let images = single(img);
        vs.seed_anim_clock_for_test(1, 1, Duration::ZERO, 0);

        vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            3,
            "the sought frame has no gap, so playback moves on in the same tick"
        );
    }

    #[test]
    fn tick_seek_on_a_stopped_animation_stays_on_the_sought_frame() {
        let mut vs = ViewState::new();
        let mut img = anim_image(1, 2, 40, AnimationRunMode::Stopped, 1);
        img.animation.seek.generation = 4;
        img.animation.seek.frame = 3;
        let images = single(img);
        vs.seed_anim_clock_for_test(1, 1, Duration::ZERO, 0);

        vs.tick_image_animations(BufferType::Primary, &images);
        age_clock(&mut vs, 1, Duration::from_secs(10));
        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert!(tick.changed.is_empty(), "nothing moved");
        assert_eq!(vs.selected_frame(BufferType::Primary, 1), 3);
    }

    #[test]
    fn tick_running_after_a_seek_waits_out_the_sought_frames_gap() {
        let mut vs = ViewState::new();
        let mut img = anim_image(1, 2, 40, AnimationRunMode::Running, 1);
        img.animation.seek.generation = 1;
        img.animation.seek.frame = 2;
        let images = single(img);
        vs.seed_anim_clock_for_test(1, 1, Duration::ZERO, 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            2,
            "it shows the sought frame for its gap"
        );
        assert!(
            tick.next_due
                .is_some_and(|due| due <= Duration::from_millis(40))
        );
    }

    #[test]
    fn tick_loop_reset_restarts_the_completed_loop_count() {
        let mut vs = ViewState::new();
        // Two plays allowed, one already done: spent, so it would hold.
        let mut img = anim_image(1, 2, 40, AnimationRunMode::Running, 2);
        let spent = single(img.clone());
        vs.seed_anim_clock_for_test(1, 3, Duration::from_secs(1), 1);
        vs.tick_image_animations(BufferType::Primary, &spent);
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            3,
            "precondition: the loops are spent"
        );

        // A command with a non-zero `s=` bumps the reset generation.
        img.animation.loop_reset_generation = 1;
        let reset = single(img);
        vs.tick_image_animations(BufferType::Primary, &reset);

        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            1,
            "the loop count started over, so it wraps"
        );
        assert_eq!(
            vs.image_anim_clocks[&ImageKey::new(BufferType::Primary, 1)].loops_done,
            1
        );

        // The reset is consumed: it does not zero the count again.
        age_clock(&mut vs, 1, Duration::from_secs(1));
        vs.tick_image_animations(BufferType::Primary, &reset);
        assert_eq!(
            vs.image_anim_clocks[&ImageKey::new(BufferType::Primary, 1)].loops_done,
            1
        );
    }

    #[test]
    fn tick_deleted_frame_before_the_clock_shifts_it_down() {
        let mut vs = ViewState::new();
        // Five frames before, four after frame 2 was deleted.
        let mut img = anim_image(1, 3, 40, AnimationRunMode::Stopped, 1);
        img.animation.deletion.generation = 1;
        img.animation.deletion.frame = 2;
        let images = single(img);
        vs.seed_anim_clock_for_test(1, 4, Duration::ZERO, 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(tick.changed, vec![1]);
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            3,
            "the old frame 4 is now frame 3"
        );

        // Consumed: a second tick must not shift it again.
        vs.tick_image_animations(BufferType::Primary, &images);
        assert_eq!(vs.selected_frame(BufferType::Primary, 1), 3);
    }

    #[test]
    fn tick_deleted_current_frame_shows_the_frame_that_followed_it() {
        let mut vs = ViewState::new();
        let mut img = anim_image(1, 3, 40, AnimationRunMode::Running, 1);
        img.animation.deletion.generation = 1;
        img.animation.deletion.frame = 2;
        let images = single(img);
        vs.seed_anim_clock_for_test(1, 2, Duration::from_millis(30), 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(
            tick.changed,
            vec![1],
            "a different picture is now on screen"
        );
        assert_eq!(vs.selected_frame(BufferType::Primary, 1), 2);
        assert!(
            vs.image_anim_clocks[&ImageKey::new(BufferType::Primary, 1)]
                .frame_started
                .elapsed()
                < Duration::from_millis(30),
            "the replacement frame gets a fresh gap"
        );
    }

    #[test]
    fn tick_deleted_last_frame_clamps_a_clock_sitting_on_it() {
        let mut vs = ViewState::new();
        // Frames 1..=3 remain; the old frame 4 was deleted.
        let mut img = anim_image(1, 2, 40, AnimationRunMode::Stopped, 1);
        img.animation.deletion.generation = 1;
        img.animation.deletion.frame = 4;
        let images = single(img);
        vs.seed_anim_clock_for_test(1, 4, Duration::ZERO, 0);

        vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            3,
            "clamped to the new last frame"
        );
    }

    #[test]
    fn tick_a_stopped_clock_never_selects_a_missing_frame() {
        let mut vs = ViewState::new();
        // No event at all: the frame count simply shrank under the clock.
        let images = single(anim_image(1, 1, 40, AnimationRunMode::Stopped, 1));
        vs.seed_anim_clock_for_test(1, 6, Duration::ZERO, 0);

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(tick.changed, vec![1]);
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            2,
            "the clock is clamped every tick"
        );
    }

    #[test]
    fn tick_applies_a_seek_before_a_later_deletion_in_the_old_numbering() {
        let mut vs = ViewState::new();
        // Sought frame 4 of 5, then frame 2 deleted: the seek's frame was
        // the old 4, which is now 3.
        let mut img = anim_image(1, 3, 40, AnimationRunMode::Stopped, 1);
        img.animation.seek.generation = 1;
        img.animation.seek.frame = 4;
        img.animation.deletion.generation = 1;
        img.animation.deletion.frame = 2;
        img.animation.deletion.seek_generation = 1;
        let images = single(img);
        vs.seed_anim_clock_for_test(1, 1, Duration::ZERO, 0);

        vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(vs.selected_frame(BufferType::Primary, 1), 3);
    }

    #[test]
    fn tick_applies_a_deletion_before_a_later_seek_in_the_new_numbering() {
        let mut vs = ViewState::new();
        // Frame 2 deleted first (seek generation 0 then), then a seek to
        // frame 4 of the remaining 4: no further renumbering applies to it.
        let mut img = anim_image(1, 3, 40, AnimationRunMode::Stopped, 1);
        img.animation.deletion.generation = 1;
        img.animation.deletion.frame = 2;
        img.animation.deletion.seek_generation = 0;
        img.animation.seek.generation = 1;
        img.animation.seek.frame = 4;
        let images = single(img);
        vs.seed_anim_clock_for_test(1, 1, Duration::ZERO, 0);

        vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(vs.selected_frame(BufferType::Primary, 1), 4);
    }

    /// A stopped animation of `frame_count` frames carrying `control`.
    fn image_with_control(frame_count: u32, control: AnimationControl) -> InlineImage {
        let extra = usize::try_from(frame_count - 1).expect("frame count fits");
        let mut img = anim_image(1, extra, 40, AnimationRunMode::Stopped, 1);
        img.animation = AnimationControl {
            run_mode: AnimationRunMode::Stopped,
            loop_count: 1,
            ..control
        };
        img
    }

    /// How many deletions a control remembers for a clock that missed them:
    /// the newest one plus the earlier ones it keeps.
    fn pending_window() -> usize {
        AnimationControl::default().earlier_deletions.len() + 1
    }

    /// A control that has had `deleted` frames removed, in that order.
    fn control_after_deletions(deleted: &[u32]) -> AnimationControl {
        let mut control = AnimationControl::default();
        for frame in deleted {
            control.record_deletion(*frame);
        }
        control
    }

    /// Where a clock starting on `start` ends up for an animation of `total`
    /// frames from which `deleted` were removed in order: told of them all in
    /// one tick, and told of them one per tick.
    fn replay_deletions(total: u32, start: u32, deleted: &[u32]) -> (u32, u32) {
        let after_all = u32::try_from(deleted.len()).expect("few deletions");

        let mut batched = ViewState::new();
        batched.seed_anim_clock_for_test(1, start, Duration::ZERO, 0);
        let images = single(image_with_control(
            total - after_all,
            control_after_deletions(deleted),
        ));
        batched.tick_image_animations(BufferType::Primary, &images);

        let mut stepped = ViewState::new();
        stepped.seed_anim_clock_for_test(1, start, Duration::ZERO, 0);
        for done in 1..=deleted.len() {
            let remaining = total - u32::try_from(done).expect("few deletions");
            let images = single(image_with_control(
                remaining,
                control_after_deletions(&deleted[..done]),
            ));
            stepped.tick_image_animations(BufferType::Primary, &images);
        }

        (
            batched.selected_frame(BufferType::Primary, 1),
            stepped.selected_frame(BufferType::Primary, 1),
        )
    }

    #[test]
    fn tick_two_deletions_before_one_tick_land_where_one_per_tick_does() {
        // Six frames, frames 2 and 4 deleted in turn, clock on the last.
        let (batched, stepped) = replay_deletions(6, 6, &[2, 4]);
        assert_eq!(stepped, 4, "6 -> 5 -> 4 applying them one at a time");
        assert_eq!(batched, stepped, "the first deletion is not dropped");

        for start in 1..=6 {
            for deleted in [[2, 4], [4, 2], [1, 1], [3, 3]] {
                let (batched, stepped) = replay_deletions(6, start, &deleted);
                assert_eq!(
                    batched, stepped,
                    "start {start}, deleted {deleted:?}: batching changes the result"
                );
            }
        }
    }

    #[test]
    fn tick_three_deletions_before_one_tick_land_where_one_per_tick_does() {
        // Seven frames, then 1, 3 and 2 deleted, clock on frame 6.
        let (batched, stepped) = replay_deletions(7, 6, &[1, 3, 2]);
        assert_eq!(stepped, 3, "6 -> 5 -> 4 -> 3 applying them one at a time");
        assert_eq!(batched, stepped);

        for start in 1..=7 {
            for deleted in [[1, 3, 2], [7, 6, 5], [2, 2, 2], [5, 1, 4]] {
                let (batched, stepped) = replay_deletions(7, start, &deleted);
                assert_eq!(
                    batched, stepped,
                    "start {start}, deleted {deleted:?}: batching changes the result"
                );
            }
        }
    }

    #[test]
    fn tick_deletions_applied_in_one_tick_consume_every_one_of_them() {
        let mut vs = ViewState::new();
        vs.seed_anim_clock_for_test(1, 5, Duration::ZERO, 0);
        let images = single(image_with_control(4, control_after_deletions(&[1, 1])));

        vs.tick_image_animations(BufferType::Primary, &images);
        assert_eq!(vs.selected_frame(BufferType::Primary, 1), 3, "5 -> 4 -> 3");

        // Consumed: a second tick must not replay any of them.
        vs.tick_image_animations(BufferType::Primary, &images);
        assert_eq!(vs.selected_frame(BufferType::Primary, 1), 3);
    }

    #[test]
    fn tick_more_deletions_than_the_window_restart_from_the_root_frame() {
        let mut vs = ViewState::new();
        vs.seed_anim_clock_for_test(1, 5, Duration::from_secs(5), 0);
        // Twelve frames, the last one deleted nine times: three remain.
        let deleted: Vec<u32> = (4..=12).rev().collect();
        assert_eq!(deleted.len(), pending_window() + 1);
        let images = single(image_with_control(3, control_after_deletions(&deleted)));

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(tick.changed, vec![1]);
        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            1,
            "too far behind to replay"
        );
        assert!(
            vs.image_anim_clocks[&ImageKey::new(BufferType::Primary, 1)]
                .frame_started
                .elapsed()
                < Duration::from_secs(1),
            "the root frame gets a fresh gap"
        );

        // Consumed: it stays on the root frame afterwards.
        vs.tick_image_animations(BufferType::Primary, &images);
        assert_eq!(vs.selected_frame(BufferType::Primary, 1), 1);
    }

    #[test]
    fn tick_exactly_the_window_of_deletions_is_still_replayed() {
        let mut vs = ViewState::new();
        vs.seed_anim_clock_for_test(1, 2, Duration::ZERO, 0);
        // Eleven frames, the last one deleted eight times: three remain, and
        // frame 2 was never touched.
        let deleted: Vec<u32> = (4..=11).rev().collect();
        assert_eq!(deleted.len(), pending_window());
        let images = single(image_with_control(3, control_after_deletions(&deleted)));

        let tick = vs.tick_image_animations(BufferType::Primary, &images);

        assert!(tick.changed.is_empty(), "nothing on screen moved");
        assert_eq!(vs.selected_frame(BufferType::Primary, 1), 2);
    }

    #[test]
    fn tick_applies_a_seek_between_two_deletions_in_the_numbering_of_its_time() {
        // Six frames. Frame 2 is deleted (five left), the app seeks to frame 5
        // of those five, then frame 1 is deleted (four left). One at a time:
        // 1 -> 1 (deleted 2), -> 5 (seek), -> 4 (deleted 1).
        let mut control = AnimationControl::default();
        control.record_deletion(2);
        let mut steps = vec![image_with_control(5, control)];
        control.seek.generation = 1;
        control.seek.frame = 5;
        steps.push(image_with_control(5, control));
        control.record_deletion(1);
        steps.push(image_with_control(4, control));

        let mut stepped = ViewState::new();
        stepped.seed_anim_clock_for_test(1, 1, Duration::ZERO, 0);
        for img in &steps {
            stepped.tick_image_animations(BufferType::Primary, &single(img.clone()));
        }
        assert_eq!(stepped.selected_frame(BufferType::Primary, 1), 4);

        let mut batched = ViewState::new();
        batched.seed_anim_clock_for_test(1, 1, Duration::ZERO, 0);
        let last = steps.last().expect("three steps").clone();
        batched.tick_image_animations(BufferType::Primary, &single(last));
        assert_eq!(
            batched.selected_frame(BufferType::Primary, 1),
            4,
            "the seek is applied after the first deletion and before the second"
        );
    }

    #[test]
    fn tick_after_overflow_honours_a_seek_issued_after_the_last_deletion() {
        let deleted: Vec<u32> = (4..=12).rev().collect();
        let mut control = control_after_deletions(&deleted);
        control.seek.generation = 1;
        control.seek.frame = 2;
        let images = single(image_with_control(3, control));

        let mut vs = ViewState::new();
        vs.seed_anim_clock_for_test(1, 3, Duration::ZERO, 0);
        vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            2,
            "the seek followed every deletion, so it is in the current numbering"
        );
    }

    #[test]
    fn tick_after_overflow_drops_a_seek_that_preceded_a_deletion() {
        let mut control = AnimationControl::default();
        control.seek.generation = 1;
        control.seek.frame = 2;
        for frame in (4..=12).rev() {
            control.record_deletion(frame);
        }
        let images = single(image_with_control(3, control));

        let mut vs = ViewState::new();
        vs.seed_anim_clock_for_test(1, 3, Duration::ZERO, 0);
        vs.tick_image_animations(BufferType::Primary, &images);

        assert_eq!(
            vs.selected_frame(BufferType::Primary, 1),
            1,
            "the seek's numbering is unknown, so it is not applied"
        );
        assert_eq!(
            vs.image_anim_clocks[&ImageKey::new(BufferType::Primary, 1)].seen_seek,
            1,
            "and it is consumed"
        );
    }

    // ─── SearchState::render_epoch ──────────────────────────────

    /// Build a search state as it would be right after a search completed.
    fn searched(query: &str, matches: Vec<MatchSpan>) -> SearchState {
        let mut st = SearchState {
            is_open: true,
            query: query.to_owned(),
            matches,
            ..SearchState::default()
        };
        st.mark_fresh();
        st
    }

    /// The reported case: narrowing "day" to "days" keeps a single match and
    /// keeps the focused index at 0, but the highlight must still be rebuilt.
    #[test]
    fn render_epoch_changes_when_a_query_edit_keeps_the_match_count() {
        let before = searched(
            "day",
            vec![MatchSpan {
                row: RowNumber::new(4),
                col_start: 10,
                col_end: 12,
            }],
        );
        let after = searched(
            "days",
            vec![MatchSpan {
                row: RowNumber::new(4),
                col_start: 10,
                col_end: 13,
            }],
        );

        assert_eq!(before.matches.len(), after.matches.len());
        assert_eq!(before.current_match, after.current_match);
        assert_ne!(
            before.render_epoch(),
            after.render_epoch(),
            "an edit that only widens the match must still force a rebuild"
        );
    }

    /// Under streaming output a refreshed corpus often finds as many matches as
    /// before on other rows. The output itself was drawn on an earlier frame,
    /// so only this fingerprint can ask for the highlights to move.
    #[test]
    fn render_epoch_changes_when_a_refresh_finds_as_many_matches_elsewhere() {
        let at = |row| MatchSpan {
            row: RowNumber::new(row),
            col_start: 0,
            col_end: 2,
        };
        let mut st = searched("foo", vec![at(4)]);
        let before = st.render_epoch();

        st.replace_matches(vec![at(9)]);
        assert_eq!(st.matches, [at(9)]);
        let moved = st.render_epoch();
        assert_ne!(before, moved);

        st.replace_matches(vec![at(9)]);
        assert_eq!(moved, st.render_epoch(), "an equal result redraws nothing");
    }

    #[test]
    fn render_epoch_changes_when_matches_are_translated_or_dropped() {
        let at = |row| MatchSpan {
            row: RowNumber::new(row),
            col_start: 0,
            col_end: 2,
        };
        let mut st = searched("foo", vec![at(4)]);
        let before = st.render_epoch();
        st.translate_matches_from(RowNumber::ZERO, |_| Some(at(5)));
        let translated = st.render_epoch();
        assert_ne!(before, translated);

        st.invalidate_for_reflow();
        assert_ne!(translated, st.render_epoch());
    }

    /// The reason stays readable for as long as the bad pattern is shown, not
    /// only on the frame that tried it, and survives a refreshed corpus and a
    /// reflow. Only a search that works clears it.
    #[test]
    fn a_rejected_query_keeps_its_error_until_a_search_works() {
        let mut st = SearchState {
            is_open: true,
            query: "(foo".to_owned(),
            regex_mode: true,
            last_known_extent: Some(BufferExtent {
                row_base: RowNumber::ZERO,
                total_rows: 1,
            }),
            ..SearchState::default()
        };
        assert_eq!(st.query_error(), None);

        st.reject_query(QueryError::PatternTooLarge);
        assert!(!st.needs_refresh(), "the next frame does not search again");
        assert_eq!(st.query_error(), Some(&QueryError::PatternTooLarge));

        st.last_known_extent = Some(BufferExtent {
            row_base: RowNumber::new(1),
            total_rows: 30,
        });
        assert!(st.needs_refresh(), "a new corpus is searched");
        st.reject_query(QueryError::PatternTooLarge);
        assert_eq!(st.query_error(), Some(&QueryError::PatternTooLarge));

        st.invalidate_for_reflow();
        assert_eq!(st.query_error(), Some(&QueryError::PatternTooLarge));

        st.query.push(')');
        assert_eq!(st.query_error(), Some(&QueryError::PatternTooLarge));
        st.replace_matches(Vec::new());
        assert_eq!(st.query_error(), None);
    }

    #[test]
    fn found_nothing_only_after_a_search_that_ran() {
        let mut st = SearchState {
            is_open: true,
            ..SearchState::default()
        };
        st.replace_matches(Vec::new());
        assert!(!st.found_nothing(), "an empty query looks for nothing");

        st.query = "foo".to_owned();
        assert!(!st.found_nothing(), "typed, not searched yet");
        st.replace_matches(Vec::new());
        assert!(st.found_nothing());

        st.invalidate_for_reflow();
        assert!(
            !st.found_nothing(),
            "the reflowed buffer is not searched yet"
        );

        st.reject_query(QueryError::PatternTooLarge);
        assert!(!st.found_nothing());
    }

    /// Sustained output splices rows on every frame; with nothing to move, that
    /// must not cost the pane its cheaper repaint.
    #[test]
    fn a_splice_that_moves_no_match_keeps_the_render_epoch() {
        let mut st = searched("foo", vec![]);
        let before = st.render_epoch();
        st.translate_matches_from(RowNumber::ZERO, Some);
        assert_eq!(before, st.render_epoch());
    }

    #[test]
    fn a_rejected_query_drops_the_previous_matches() {
        let mut st = searched(
            "foo",
            vec![MatchSpan {
                row: RowNumber::new(4),
                col_start: 0,
                col_end: 2,
            }],
        );
        st.query = "foo(".to_owned();
        st.reject_query(QueryError::PatternTooLarge);
        assert_eq!(st.matches, []);

        st.query = "foo".to_owned();
        st.replace_matches(Vec::new());
        assert_eq!(st.status, SearchStatus::Complete);

        st.reject_query(QueryError::PatternTooLarge);
        st.close();
        assert_eq!(st.status, SearchStatus::Idle);
    }

    /// Stepping between matches must force a rebuild -- the focused match is
    /// drawn in a different colour from the others.
    #[test]
    fn render_epoch_changes_when_the_focused_match_moves() {
        let mut st = searched(
            "x",
            vec![
                MatchSpan {
                    row: RowNumber::new(1),
                    col_start: 0,
                    col_end: 0,
                },
                MatchSpan {
                    row: RowNumber::new(2),
                    col_start: 0,
                    col_end: 0,
                },
            ],
        );
        let before = st.render_epoch();
        st.next_match();
        assert_ne!(before, st.render_epoch());
    }

    /// Toggling a search mode re-runs the search, so it must invalidate.
    #[test]
    fn render_epoch_changes_when_a_search_mode_is_toggled() {
        let base = searched("abc", vec![]);
        let mut regex = searched("abc", vec![]);
        regex.regex_mode = true;
        regex.mark_fresh();
        assert_ne!(base.render_epoch(), regex.render_epoch());

        let mut case = searched("abc", vec![]);
        case.case_sensitive = true;
        case.mark_fresh();
        assert_ne!(base.render_epoch(), case.render_epoch());
    }

    /// Opening and closing the overlay changes whether highlights are drawn.
    #[test]
    fn render_epoch_changes_when_the_overlay_opens_or_closes() {
        let mut st = searched("abc", vec![]);
        let open = st.render_epoch();
        st.is_open = false;
        assert_ne!(open, st.render_epoch());
    }

    /// An unsettled edit -- typed but not yet searched -- must NOT invalidate:
    /// `matches` still describes the previous query, and rebuilding would just
    /// redraw the same geometry.
    #[test]
    fn render_epoch_is_stable_until_the_search_actually_reruns() {
        let mut st = searched(
            "day",
            vec![MatchSpan {
                row: RowNumber::new(4),
                col_start: 10,
                col_end: 12,
            }],
        );
        let settled = st.render_epoch();

        st.query.push('s');
        assert!(st.needs_refresh(), "the edit must be pending a re-search");
        assert_eq!(
            settled,
            st.render_epoch(),
            "a query edit alone must not invalidate; the re-search does"
        );

        st.matches = vec![MatchSpan {
            row: RowNumber::new(4),
            col_start: 10,
            col_end: 13,
        }];
        st.mark_fresh();
        assert_ne!(settled, st.render_epoch());
    }

    /// Identical state must produce an identical fingerprint, or every frame
    /// would rebuild.
    #[test]
    fn render_epoch_is_stable_for_unchanged_state() {
        let a = searched(
            "hello",
            vec![MatchSpan {
                row: RowNumber::new(3),
                col_start: 1,
                col_end: 5,
            }],
        );
        let b = searched(
            "hello",
            vec![MatchSpan {
                row: RowNumber::new(3),
                col_start: 1,
                col_end: 5,
            }],
        );
        assert_eq!(a.render_epoch(), b.render_epoch());
    }

    // ── Paste guard mode ───────────────────────────────────────────────

    #[test]
    fn only_cmd_with_alt_bypasses_an_unrequested_paste() {
        let held = |mac_cmd: bool, alt: bool, ctrl: bool| egui::Modifiers {
            mac_cmd,
            alt,
            ctrl,
            command: mac_cmd || ctrl,
            ..egui::Modifiers::NONE
        };
        assert_eq!(
            PasteGuardMode::for_unrecorded_paste(held(true, true, false)),
            PasteGuardMode::Bypassed
        );
        for modifiers in [
            held(false, false, false),
            held(true, false, false),
            held(false, true, false),
            held(false, true, true),
        ] {
            assert_eq!(
                PasteGuardMode::for_unrecorded_paste(modifiers),
                PasteGuardMode::Enforced,
                "{modifiers:?}"
            );
        }
    }

    // ── Pacing by what a corpus costs to cut ────────────────

    #[test]
    fn the_request_interval_is_the_minimum_or_ten_times_the_cost() {
        let minimum = Duration::from_millis(250);
        let at = SearchState::request_interval;
        assert_eq!(at(Duration::ZERO), minimum);
        assert_eq!(
            at(Duration::from_millis(25) - Duration::from_nanos(1)),
            minimum
        );
        assert_eq!(at(Duration::from_millis(25)), minimum);
        assert_eq!(
            at(Duration::from_millis(25) + Duration::from_nanos(1)),
            minimum + Duration::from_nanos(10)
        );
        assert_eq!(at(Duration::from_secs(3)), Duration::from_secs(30));
        assert_eq!(at(Duration::MAX), Duration::MAX, "saturates");
    }

    /// Accept a corpus that took `cut_cost`, requested at time 0, and report
    /// what a stale frame at `now` is told.
    fn request_after_a_cut_of(cut_cost: Duration, now: f64) -> CorpusRequest {
        let mut st = SearchState::default();
        let step = |st: &mut SearchState, reply, live, at| {
            st.step_corpus(
                reply,
                extent(0, live),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                at,
            )
        };
        assert_eq!(step(&mut st, None, 1, 0.0), CorpusRequest::Send);
        let reply = SearchCorpus {
            cut_cost,
            ..corpus(extent(0, 1))
        };
        let _ = step(&mut st, Some(reply), 1, 0.0);
        st.wait_until_corpus_taken();
        step(&mut st, None, 2, now)
    }

    #[test]
    fn a_costly_cut_holds_the_next_request_back_for_ten_times_as_long() {
        let cost = Duration::from_secs(1);
        assert_eq!(
            request_after_a_cut_of(cost, 4.0),
            CorpusRequest::RetryAfter(Duration::from_secs(6))
        );
        assert_eq!(request_after_a_cut_of(cost, 10.0), CorpusRequest::Send);
        assert_eq!(
            request_after_a_cut_of(Duration::MAX, 4.0),
            CorpusRequest::RetryAfter(Duration::MAX.saturating_sub(Duration::from_secs(4))),
            "a wait no clock reaches, not an immediate retry"
        );
    }

    /// Rows re-wrapping on every frame drop the matches every frame. The next
    /// request skips the minimum interval but still pays for the last cut.
    #[test]
    fn re_wrapping_on_every_frame_cuts_for_a_tenth_of_the_time_at_most() {
        let cost = Duration::from_millis(50);
        let mut st = SearchState {
            is_open: true,
            ..SearchState::default()
        };
        let frames = 600_u32;
        let mut cuts = 0_u32;
        let mut in_flight = false;
        for frame in 0..frames {
            let reply = std::mem::take(&mut in_flight).then(|| SearchCorpus {
                cut_cost: cost,
                ..corpus(extent(0, 1))
            });
            st.invalidate_for_reflow();
            let step = |st: &mut SearchState, reply| {
                st.step_corpus(
                    reply,
                    extent(0, 2),
                    OutputGeneration::ZERO,
                    ReflowGeneration::ZERO,
                    f64::from(frame) / 60.0,
                )
            };
            // The reply is taken in first; it is well inside the interval.
            if reply.is_some() {
                let _ = step(&mut st, reply);
                st.wait_until_corpus_taken();
            }
            let request = step(&mut st, None);
            match request {
                CorpusRequest::Send => {
                    cuts += 1;
                    in_flight = true;
                }
                CorpusRequest::RetryAfter(wait) => assert!(wait <= cost * 10, "{wait:?}"),
                CorpusRequest::NotNeeded => assert!(in_flight, "frame {frame}: nothing owed"),
            }
        }
        let elapsed = Duration::from_secs(10);
        assert!(
            cost * cuts <= elapsed / 10 + cost,
            "{cuts} cuts of {cost:?} in {elapsed:?}"
        );
        assert!(cuts >= 18, "and the search is still refreshed: {cuts}");
    }

    #[test]
    fn staleness_goes_by_the_output_generation_and_then_by_the_extent() {
        let one = OutputGeneration::ZERO.next();
        let st = SearchState {
            last_known_extent: Some(extent(0, 5)),
            corpus_output: one,
            ..SearchState::default()
        };
        let other = extent(0, 6);

        // Older than the snapshot.
        assert!(st.corpus_is_stale(extent(0, 5), one.next()));
        assert!(st.corpus_is_stale(other, one.next()));
        // The same generation.
        assert!(!st.corpus_is_stale(extent(0, 5), one));
        assert!(st.corpus_is_stale(other, one), "a missed advance");
        // Cut after the snapshot being drawn.
        assert!(!st.corpus_is_stale(extent(0, 5), OutputGeneration::ZERO));
        assert!(!st.corpus_is_stale(other, OutputGeneration::ZERO));
    }

    /// The extent is unchanged, so only the output generation says that the
    /// accepted corpus has still to be searched.
    #[test]
    fn a_newer_corpus_of_the_same_extent_is_owed_a_search() {
        let extent = extent(0, 5);
        let mut st = SearchState {
            last_known_extent: Some(extent),
            ..SearchState::default()
        };
        st.mark_fresh();
        assert!(!st.needs_refresh());
        st.corpus_output = st.corpus_output.next();
        assert!(st.needs_refresh());
    }
}
