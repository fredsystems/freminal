// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Pane model for built-in terminal multiplexing.
//!
//! This module provides the data structures for split-pane terminal support:
//!
//! - [`PaneId`] — monotonic unique identifier for each pane.
//! - [`PaneIdGenerator`] — allocator for `PaneId` values.
//! - [`Pane`] — per-terminal struct owning PTY channels, snapshot handle, and view state.
//! - [`SplitDirection`] — horizontal vs vertical split axis.
//! - [`PaneTree`] — binary tree of panes with recursive layout, split, close, and resize.
//! - [`PaneError`] — typed errors for tree operations.
//!
//! The pane tree lives entirely on the GUI thread. PTY threads are unaware of
//! the tree structure — they just own their `TerminalEmulator` and publish
//! snapshots via `ArcSwap`.

pub(crate) mod copy_request;
mod move_pane;
mod pane_life;
pub(crate) mod pointer_hover;
pub(crate) mod reflow_anchors;
mod split_drag;
/// For `benches/search_bench.rs`, which times following a reflow.
#[doc(hidden)]
pub use reflow_anchors::follow_reflow as follow_reflow_for_bench;

pub use move_pane::{MoveDirection, MoveOutcome, SplitSide};
pub use pane_life::{PaneExit, PaneInputGate, PaneLife};
pub use split_drag::{DragStep, SplitMembers};

use std::collections::HashMap;
use std::collections::VecDeque;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use arc_swap::ArcSwap;
use crossbeam_channel::{Receiver, Sender};
use freminal_common::buffer_states::command_block::{CommandBlock, CommandBlockId};
use freminal_common::geometry::{Point, Rect, point};
use freminal_terminal_emulator::io::{InputEvent, SearchCorpus, WindowCommand};
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

use super::layout_recorder::recording_id;
use super::pane_exit::{ChildInput, PaneDeath};
use super::pane_ligatures::LigatureToggle;
use super::pane_preset::PanePreset;
use super::pane_visibility::PaneVisibilityHandle;
use super::pty::{CommandFinishedEvent, WindowCommandBudget};
use super::terminal::PaneRenderCache;
use super::terminal::RenderState;
use super::title_stack::{DEFAULT_WINDOW_LABEL, TitleStack};
use super::view_state::{PaneSizeChange, ViewState};

/// Maximum number of completed command blocks retained per pane.
///
/// `Pane::recent_commands` is a bounded ring buffer; once it reaches this cap,
/// the oldest entry is dropped each time a new finished-command event arrives.
/// The cap exists so a long-running shell cannot grow GUI memory without
/// bound, and matches the per-pane history quota for
/// recent commands.
pub const RECENT_COMMANDS_CAP: usize = 64;

// ── PaneId ───────────────────────────────────────────────────────────

/// A unique, monotonically increasing identifier for each pane.
///
/// Used to track pane identity within a tab's pane tree without relying
/// on tree structure or indices, which change when panes are split or closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PaneId(u64);

impl PaneId {
    /// The initial `PaneId` used for the first pane (id 0).
    #[must_use]
    pub const fn first() -> Self {
        Self(0)
    }

    /// Return the raw inner value.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl std::fmt::Display for PaneId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pane({})", self.0)
    }
}

// ── PaneIdGenerator ──────────────────────────────────────────────────

/// Counter for generating unique `PaneId` values.
///
/// Global to the application — every pane ever created gets a unique id,
/// even across different tabs. This avoids id collisions when panes are
/// moved between tabs in the future.
#[derive(Debug)]
pub struct PaneIdGenerator {
    next: u64,
}

impl PaneIdGenerator {
    /// Create a new generator. The first id it produces will be `PaneId(start)`.
    #[must_use]
    pub const fn new(start: u64) -> Self {
        Self { next: start }
    }

    /// Allocate the next unique `PaneId`.
    pub const fn next_id(&mut self) -> PaneId {
        let id = PaneId(self.next);
        self.next += 1;
        id
    }
}

impl Default for PaneIdGenerator {
    fn default() -> Self {
        Self::new(0)
    }
}

// ── Pane ─────────────────────────────────────────────────────────────

/// A single terminal pane.
///
/// Each pane owns an independent set of channels to its PTY consumer thread
/// and a shared snapshot handle.
///
/// The pane tree lives on the GUI thread. PTY threads are unaware of the
/// tree structure — they just own their `TerminalEmulator` and publish
/// snapshots via `ArcSwap`.
pub struct Pane {
    /// Unique identifier for this pane.
    pub id: PaneId,

    /// The latest terminal snapshot published by this pane's PTY consumer thread.
    pub arc_swap: Arc<ArcSwap<TerminalSnapshot>>,

    /// Channel sender for input events (key, resize, focus) to this pane's PTY thread.
    ///
    /// Unbounded on purpose: it carries keystrokes, which must never be
    /// dropped.  The replies the GUI sends on it are bounded at the source
    /// instead, by the per-pane `window_cmd_budget` report cap.
    pub input_tx: Sender<InputEvent>,

    /// Strong handle to a clone of [`Self::input_tx`], existing purely so
    /// that long-lived off-frame consumers can hold a `Weak` reference.
    ///
    /// The PTY consumer thread exits when every `Sender<InputEvent>` for the
    /// channel is dropped. A consumer that outlives the frame (the OSC 99
    /// desktop-notification thread blocks for the notification's whole
    /// lifetime) must therefore never own a strong sender, or it would keep a
    /// closed pane's consumer thread (and shell) alive. The pane is the only
    /// strong owner of this `Arc`; only `Weak` handles are given out, so
    /// dropping the pane drops the last strong sender and the consumer sees
    /// the channel disconnect.
    pub reply_tx: Arc<Sender<InputEvent>>,

    /// Receiver for window manipulation commands from this pane's PTY thread.
    pub window_cmd_rx: Receiver<WindowCommand>,

    /// Receiver for clipboard text extraction responses from this pane's PTY thread.
    pub clipboard_rx: Receiver<String>,

    /// Receiver for full-buffer search content from this pane's PTY thread.
    ///
    /// When the GUI sends `InputEvent::RequestSearchBuffer`, the PTY thread
    /// concatenates scrollback + visible `TChar` data and sends it here.
    /// The reply carries the buffer extent (row base + row count) at the time
    /// the corpus was captured, used by the GUI to detect stale responses and
    /// to number matches.
    pub search_buffer_rx: Receiver<SearchCorpus>,

    /// Signals that this pane's PTY process has exited.
    ///
    /// The PTY consumer thread sends a [`PaneDeath`] when the child exits or
    /// the PTY read channel closes. The GUI polls this (through
    /// [`Pane::poll_exit`]) to close the pane (or the whole tab when it is the
    /// last remaining pane), or to keep it open when it is held.
    pub pty_dead_rx: Receiver<PaneDeath>,

    /// Whether the pane's child is running, ended with the pane held open, or
    /// the user asked to close a held pane.  See [`PaneLife`].
    pub life: PaneLife,

    /// `None` while the pane's program runs; once it has ended by itself,
    /// whether it ever received input.  Set by [`Pane::poll_exit`].
    pub ended: Option<ChildInput>,

    /// Pane title, set by OSC 0/2 escape sequences.
    ///
    /// When empty, the visible label is supplied by pane creation or tab-bar UI
    /// fallback logic rather than a guaranteed model-level default title.
    pub title: String,

    /// Whether a bell has fired in this pane and not yet been cleared.
    pub bell_active: bool,

    /// Per-pane title stack for `SaveWindowTitleToStack` /
    /// `RestoreWindowTitleFromStack` (CSI 22/23 t). Each pane maintains its
    /// own stack so that background shells pushing/popping titles do not
    /// interfere with the active pane.
    pub title_stack: TitleStack,

    /// Icon name, set by OSC 0/1 escape sequences and restored by the title
    /// stack.  Not displayed anywhere; it answers `CSI 20 t`.  Starts as the
    /// window's initial title, as xterm's icon name starts as its title.
    pub icon_name: String,

    /// The preset the pane was opened with: what it shows and does instead
    /// of the global theme, bell and ligatures.
    pub preset: PanePreset,

    /// The ligature mode chosen for this pane by hand, over what `preset` and
    /// the global setting configure. Kept for as long as the pane is, and
    /// never saved.
    pub(super) ligature_toggle: LigatureToggle,

    /// Per-pane GUI view state (scroll offset, selection, blink, mouse).
    pub view_state: ViewState,

    /// Shared atomic flag reflecting whether the PTY slave currently has
    /// `ECHO` disabled (i.e. a password prompt is active).
    ///
    /// Read directly every frame by the GUI (cheap `Relaxed` atomic load)
    /// instead of going through `TerminalSnapshot`, because snapshots are
    /// only published on PTY output — if the shell is idle waiting for a
    /// password, the snapshot would be stale.
    pub echo_off: Arc<AtomicBool>,

    /// Counters for window commands sent by the PTY thread and not yet drained
    /// by the GUI.  The GUI releases one per command it drains
    /// in `crate::gui::rendering::handle_window_manipulation`; the PTY thread
    /// stops queueing a class at its cap (`MAX_OUTSTANDING_REPORTS`,
    /// `MAX_OUTSTANDING_VIEWPORT_COMMANDS`).
    pub window_cmd_budget: WindowCommandBudget,

    /// Whether this pane's tab is the one the window shows.
    ///
    /// Written by the GUI once per frame (see
    /// [`crate::gui::pane_visibility::sync`]) and read by this pane's PTY
    /// consumer thread, which skips the GUI wake for plain output while the
    /// pane is hidden. Starts [`PaneVisibility::Shown`](crate::gui::pane_visibility::PaneVisibility::Shown).
    pub visibility: PaneVisibilityHandle,

    /// Per-pane GPU resources (renderer, glyph atlas, vertex buffers).
    ///
    /// Each pane owns an independent `RenderState` so that panes can maintain
    /// their own GL state (VAOs, VBOs, atlas texture) without conflicts.
    ///
    /// The `Arc<Mutex<…>>` provides interior mutability for egui
    /// `PaintCallback` captures — not cross-thread synchronisation. See
    /// [`RenderState`](crate::gui::terminal::widget::RenderState) for
    /// the full threading rationale.
    pub(crate) render_state: Arc<Mutex<RenderState>>,

    /// OS process ID of the PTY child shell for this pane.
    ///
    /// Used for CWD discovery via `crate::gui::platform::read_cwd` when
    /// saving layouts or building recording topology snapshots.
    /// `None` on platforms where `portable_pty` cannot report the PID.
    pub child_pid: Option<u32>,

    /// Per-pane dirty-tracking cache for incremental rendering.
    ///
    /// Tracks the previous frame's cursor, theme, selection, and content pointers
    /// to detect what changed and enable fast-path (cursor-only) updates.
    pub(crate) render_cache: PaneRenderCache,

    /// Receiver for [`CommandFinishedEvent`]s emitted by this pane's PTY
    /// consumer thread.
    ///
    /// Drained once per frame by the GUI; new events are pushed onto
    /// [`Self::recent_commands`] and, when the owning tab is not active,
    /// flip the tab's pending-event indicator.
    pub command_event_rx: Receiver<CommandFinishedEvent>,

    /// Bounded ring buffer of recently finished commands for this pane.
    ///
    /// Capped at [`RECENT_COMMANDS_CAP`]; the oldest entry is dropped when the
    /// cap is reached. Populated by draining
    /// [`Self::command_event_rx`] each frame. Consumed by notification
    /// formatting, the fold/collapse UI, and the command-history palette.
    pub recent_commands: VecDeque<CommandBlock>,

    /// Pre-loaded shell-history seed for the Quick Command History Palette.
    /// Populated asynchronously by
    /// [`crate::gui::shell_history::spawn_loader`] at PTY spawn time and
    /// optionally re-published by
    /// [`crate::gui::shell_history::spawn_loader_with_path`] when the
    /// shell-integration scripts emit `OSC 1338`.
    ///
    /// Sequence-tagged `ArcSwap`: the OSC-driven load (`SEED_SEQ_OSC`)
    /// always wins over the env-derived load (`SEED_SEQ_ENV`).  An empty
    /// `entries` vec at `seq=0` means "not yet loaded or no history
    /// file"; the palette degrades gracefully to live-commands-only.
    ///
    /// Read-only after spawn -- the palette merges these historical entries
    /// (no timestamps, no exit codes) with the live entries in
    /// [`Self::recent_commands`].  See
    /// [`crate::gui::shell_history`] for the loaders and the parsers.
    pub history_seed: crate::gui::shell_history::SharedSeededHistory,

    /// Resolved shell program for this pane (if any), captured at
    /// PTY-spawn time and forwarded from
    /// [`crate::gui::pty::TabChannels::shell_program`].  Used by the GUI
    /// to pick the right parser when the shell-integration scripts emit
    /// `OSC 1338 ; HISTFILE=<path> ST`.  `None` when a positional
    /// `command` was specified or no shell could be resolved.
    pub shell_program: Option<std::path::PathBuf>,

    /// Last `shell_histfile` value observed in a snapshot for this pane.
    /// The GUI compares each frame's `snapshot.shell_histfile` against
    /// this; on change it spawns a new
    /// [`crate::gui::shell_history::spawn_loader_with_path`] (sequence
    /// `SEED_SEQ_OSC=1`) which CAS-supersedes the env-derived load.
    /// Initialised to `None`; transitions monotonically toward the
    /// authoritative shell-reported HISTFILE.
    pub shell_histfile_last_seen: Option<std::path::PathBuf>,

    /// Per-pane cache of extracted command text, keyed by
    /// [`CommandBlockId`].  Populated by the GUI when a finished
    /// [`CommandBlock`] arrives and the command's rows are still inside
    /// the snapshot's visible window, so the Quick Command History
    /// Palette can present command text synchronously
    /// without re-requesting it from the PTY thread.
    ///
    /// Entries are evicted in lock-step with [`Self::recent_commands`] --
    /// when [`Self::push_recent_command`] drops the oldest block to
    /// enforce [`RECENT_COMMANDS_CAP`], the corresponding text entry is
    /// removed here as well.  Blocks whose text could not be extracted
    /// at finish time (e.g. they had already scrolled out of the visible
    /// window) are simply absent from this map; the palette degrades to
    /// surfacing only seed entries + extractable live entries.
    pub command_texts: HashMap<CommandBlockId, String>,
}

impl Pane {
    /// Tell this pane's PTY thread its size, if it differs from what it was
    /// last told.
    ///
    /// `grid` is the pane's size in character cells and `cell_px` the pixel
    /// size of one cell. The size is sent as one `InputEvent::Resize` when the
    /// grid or the cell pixel size changed: a font or display scale change can
    /// change the cell size and leave the grid alone, and the PTY thread
    /// re-derives what every placed image covers from the cell size.
    ///
    /// Returns what was sent: [`PaneSizeChange::Unchanged`] when nothing was
    /// (the size had not changed, or the PTY thread is gone and the send
    /// failed, in which case the size is not recorded and the next frame
    /// tries again). A pane that was kept after its program ended may have no
    /// PTY thread left to tell, and never will: its size is recorded, so that
    /// not every later frame tries.
    pub fn send_size_if_changed(
        &mut self,
        grid: (usize, usize),
        cell_px: (usize, usize),
    ) -> PaneSizeChange {
        let change = self.view_state.pane_size_change(grid, cell_px);
        if change == PaneSizeChange::Unchanged {
            return change;
        }
        if let Err(e) = self
            .input_tx
            .send(InputEvent::Resize(grid.0, grid.1, cell_px.0, cell_px.1))
        {
            if self.ended.is_some() {
                self.view_state.record_sent_size(grid, cell_px);
            } else {
                tracing::error!("Failed to send resize event for {}: {e}", self.id);
            }
            return PaneSizeChange::Unchanged;
        }
        self.view_state.record_sent_size(grid, cell_px);
        change
    }

    /// Construct a `Pane` from the channels returned by
    /// [`crate::gui::pty::spawn_pty_tab`] (or by the split-pane spawn
    /// path) and the window's shared `WindowPostRenderer` handle.
    ///
    /// All GUI-owned state is initialised to its empty default: fresh
    /// [`ViewState`], empty title stack, empty `recent_commands` ring,
    /// empty `command_texts` cache, and `None` for
    /// [`Self::shell_histfile_last_seen`].  The caller supplies the
    /// initial `title` (typically `"Terminal"` or a layout-restored
    /// title), and the `preset` the pane was spawned with.
    ///
    /// Centralising this construction keeps the seven callsites in
    /// `tab_spawning`, `app_impl`, and the layout-restore path in step
    /// when new fields are added.
    pub fn from_channels(
        pane_id: PaneId,
        channels: super::pty::TabChannels,
        window_post: Arc<Mutex<crate::gui::renderer::WindowPostRenderer>>,
        title: String,
        preset: PanePreset,
    ) -> Self {
        let mut view_state = super::view_state::ViewState::new();
        view_state.last_sent_size = channels.spawn_grid;
        view_state.last_sent_cell_px = channels.spawn_cell_px;
        Self {
            id: pane_id,
            arc_swap: channels.arc_swap,
            reply_tx: Arc::new(channels.input_tx.clone()),
            input_tx: channels.input_tx,
            window_cmd_rx: channels.window_cmd_rx,
            clipboard_rx: channels.clipboard_rx,
            search_buffer_rx: channels.search_buffer_rx,
            pty_dead_rx: channels.pty_dead_rx,
            life: PaneLife::Running,
            ended: None,
            title,
            bell_active: false,
            title_stack: TitleStack::new(),
            icon_name: DEFAULT_WINDOW_LABEL.to_owned(),
            preset,
            ligature_toggle: LigatureToggle::default(),
            view_state,
            echo_off: channels.echo_off,
            window_cmd_budget: channels.window_cmd_budget,
            visibility: channels.visibility,
            child_pid: channels.child_pid,
            render_state: super::terminal::new_render_state(window_post),
            render_cache: PaneRenderCache::new(),
            command_event_rx: channels.command_event_rx,
            history_seed: channels.history_seed,
            shell_program: channels.shell_program,
            shell_histfile_last_seen: None,
            recent_commands: VecDeque::new(),
            command_texts: HashMap::new(),
        }
    }

    /// Record that the user has arrived at this pane: its bell stops showing
    /// and the `done` and `error` program-status records it holds so far stop
    /// badging its tab. Every place that makes a tab the visible one calls
    /// this for the tab's active pane.
    pub fn mark_seen(&mut self) {
        self.clear_bell();
        self.acknowledge_program_status();
    }

    /// Stop showing this pane's bell, and nothing else. For a request to show
    /// a tab that is already the visible one: the bell clears as it always
    /// has, but no arrival happened, so program status is left alone.
    pub const fn clear_bell(&mut self) {
        self.bell_active = false;
    }

    /// Record that the user is looking at this pane: the `done` and `error`
    /// program-status records it holds so far stop badging its tab. Used on
    /// its own where a pane becomes the visible tab's active pane, which says
    /// nothing about the bell.
    pub fn acknowledge_program_status(&mut self) {
        self.view_state
            .program_status_ack
            .acknowledge(&self.arc_swap.load().program_status);
    }

    /// Push a finished `CommandBlock` onto [`Self::recent_commands`],
    /// enforcing the [`RECENT_COMMANDS_CAP`] bound.
    ///
    /// When the ring is at capacity, the oldest entry is dropped before the
    /// new block is appended.  The oldest entry's text (if any) is also
    /// evicted from [`Self::command_texts`] so the cache stays in step with
    /// the ring buffer.  Used by both the per-frame command-event drain in
    /// the GUI and by unit tests.
    pub fn push_recent_command(&mut self, block: CommandBlock) {
        if self.recent_commands.len() >= RECENT_COMMANDS_CAP
            && let Some(dropped) = self.recent_commands.pop_front()
        {
            self.command_texts.remove(&dropped.id);
        }
        self.recent_commands.push_back(block);
    }

    /// Record the extracted command text for a [`CommandBlockId`].
    ///
    /// The text is the one the PTY thread sent with the command's finished
    /// event.  Storing an entry whose `id` is not in
    /// [`Self::recent_commands`] is harmless but wasteful; the typical
    /// pattern is to call this immediately after [`Self::push_recent_command`].
    pub fn record_command_text(&mut self, id: CommandBlockId, text: String) {
        self.command_texts.insert(id, text);
    }
}

impl std::fmt::Debug for Pane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pane")
            .field("id", &self.id)
            .field("title", &self.title)
            .field("bell_active", &self.bell_active)
            .field(
                "history_seed_loaded",
                &!self.history_seed.load().entries.is_empty(),
            )
            .field("command_texts_len", &self.command_texts.len())
            .finish_non_exhaustive()
    }
}

// ── SplitDirection ───────────────────────────────────────────────────

/// Axis along which a pane split divides space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitDirection {
    /// Left | Right — the divider is a vertical line.
    Horizontal,
    /// Top / Bottom — the divider is a horizontal line.
    Vertical,
}

// ── PaneError ────────────────────────────────────────────────────────

/// Typed errors for [`PaneTree`] operations.
#[derive(Debug, thiserror::Error)]
pub enum PaneError {
    /// The requested `PaneId` does not exist in the tree.
    #[error("pane {0} not found in the tree")]
    NotFound(PaneId),

    /// Attempted to close the last remaining pane.
    #[error("cannot close the last pane")]
    CannotCloseLastPane,

    /// No ancestor split in the requested direction for resize.
    #[error("no split in direction {direction:?} above pane {pane}")]
    NoSplitInDirection {
        /// The pane from which the resize was attempted.
        pane: PaneId,
        /// The direction that was requested.
        direction: SplitDirection,
    },

    /// The pane tree is in an invalid state (internal invariant violation).
    ///
    /// This should never happen in normal operation. If it does, it
    /// indicates a bug in the pane tree implementation.
    #[error("pane tree is in an invalid state")]
    InvalidState,
}

// ── ClosedPaneResult ─────────────────────────────────────────────────

/// Result of a successful [`PaneTree::close`] operation.
///
/// The caller is responsible for cleaning up the closed pane's PTY channels
/// (dropping the `Pane` will close them naturally).
#[derive(Debug)]
pub struct ClosedPaneResult {
    /// The pane that was removed from the tree.
    pub closed_pane: Pane,
}

// ── SplitBorder ──────────────────────────────────────────────────────

/// Which subtree of a split node the active pane lives in.
///
/// Used by the GUI to implement tmux-style half-highlighted borders: the
/// half of the divider on the active pane's side is drawn in the active
/// color, the other half stays inactive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveSubtree {
    /// The active pane is in the split's **first** (top or left) subtree.
    First,
    /// The active pane is in the split's **second** (bottom or right) subtree.
    Second,
    /// The active pane is in **neither** subtree of this split.
    Neither,
}

/// Names one split of a [`PaneTree`] by one pane from each of its sides.
///
/// The split meant is the lowest one that holds both panes. One pane alone
/// cannot name a split: in `H(H(A, B), C)` the pane `A` is on the first side of
/// both dividers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitId {
    /// The first leaf of the split's first (left or top) side.
    pub first: PaneId,
    /// The first leaf of the split's second (right or bottom) side.
    pub second: PaneId,
}

/// Describes a single split border between adjacent panes.
///
/// Used by the GUI to create invisible drag sensor rects on the border,
/// enabling mouse drag-to-resize. Each border maps to exactly one split
/// node in the tree: dragging the border changes that node's `ratio`.
#[derive(Debug, Clone)]
pub struct SplitBorder {
    /// The split axis.
    ///
    /// - `Horizontal`: a vertical dividing line (drag left/right).
    /// - `Vertical`: a horizontal dividing line (drag up/down).
    pub direction: SplitDirection,

    /// The split this border divides.
    ///
    /// Passed to [`PaneTree::split_members`] when a drag starts.
    pub split: SplitId,

    /// The rectangle of the border line.
    ///
    /// For a horizontal split (vertical line): a thin vertical rect at
    /// the split x-coordinate, spanning the full height of the parent.
    /// For a vertical split (horizontal line): a thin horizontal rect at
    /// the split y-coordinate, spanning the full width of the parent.
    pub rect: Rect,

    /// The extent of the parent node along the split axis.
    ///
    /// - For a horizontal split (vertical line), this is the width of the parent.
    /// - For a vertical split (horizontal line), this is the height of the parent.
    ///
    /// Used by the GUI to correctly scale pixel drag distance into ratio delta.
    pub parent_extent: f32,

    /// Which subtree of this split contains the active pane.
    ///
    /// Used by the GUI to implement tmux-style half-highlighted borders:
    /// see [`ActiveSubtree`] for what each variant means for rendering.
    pub active_subtree: ActiveSubtree,
}

/// The sub-segment of a split divider that should be highlighted to
/// _surround_ the active pane.
///
/// Returns the portion of `border.rect` that lies along an edge of
/// `active_rect`, drawn full-length in the active color, or `None` when the
/// divider does not border the active pane.
///
/// The semantics are "surround the active pane": every edge of the active
/// pane that is an interior divider is highlighted, full segment. A stacked
/// pane's bottom edge, a middle pane's top AND bottom edges, etc. each light
/// up independently, which is what makes adjacent panes distinguishable. A
/// divider shared between a full-width pane and a subdivided region below
/// highlights the full divider when the full-width pane is active, but only
/// the overlapping sub-segment when one of the smaller panes is active.
///
/// This is used for tabs with 3+ panes. The exactly-two-pane case is handled
/// separately by the renderer (see `app_impl.rs`): two panes share a single
/// full-span divider, so surrounding either lights the same line — the
/// renderer half-fills that one divider on the active pane's side instead.
///
/// Because dividers are emitted only for interior split nodes, the outer
/// edges of the window are never dividers and so are never highlighted —
/// satisfying the "exclude the outer window edges" requirement implicitly.
///
/// `epsilon` absorbs sub-pixel rounding between the split-line coordinate
/// and the active pane's edge coordinate (both derive from the same
/// `split_rect` math, but float rounding can differ by a fraction).
#[must_use]
pub fn active_highlight_segment(
    border: &SplitBorder,
    active_rect: Rect,
    epsilon: f32,
) -> Option<Rect> {
    let r = border.rect;
    match border.direction {
        // Vertical dividing line (Horizontal split): the divider runs along
        // the y axis. It borders the active pane only when the divider's x
        // sits on the pane's left or right edge.
        SplitDirection::Horizontal => {
            let divider_x = r.center().x;
            let borders_pane = (divider_x - active_rect.min.x).abs() <= epsilon
                || (divider_x - active_rect.max.x).abs() <= epsilon;
            if !borders_pane {
                return None;
            }
            let top = r.min.y.max(active_rect.min.y);
            let bottom = r.max.y.min(active_rect.max.y);
            if bottom - top <= epsilon {
                return None;
            }
            Some(Rect::from_min_max(
                point(r.min.x, top),
                point(r.max.x, bottom),
            ))
        }
        // Horizontal dividing line (Vertical split): the divider runs along
        // the x axis. It borders the active pane only when the divider's y
        // sits on the pane's top or bottom edge.
        SplitDirection::Vertical => {
            let divider_y = r.center().y;
            let borders_pane = (divider_y - active_rect.min.y).abs() <= epsilon
                || (divider_y - active_rect.max.y).abs() <= epsilon;
            if !borders_pane {
                return None;
            }
            let left = r.min.x.max(active_rect.min.x);
            let right = r.max.x.min(active_rect.max.x);
            if right - left <= epsilon {
                return None;
            }
            Some(Rect::from_min_max(
                point(left, r.min.y),
                point(right, r.max.y),
            ))
        }
    }
}

// ── PaneNode (internal) ─────────────────────────────────────────────

/// Minimum fraction for a split ratio, preventing invisible panes.
const MIN_SPLIT_RATIO: f32 = 0.1;

/// Maximum fraction for a split ratio, preventing invisible panes.
const MAX_SPLIT_RATIO: f32 = 0.9;

/// Internal tree node. Callers interact with [`PaneTree`] instead.
///
/// `Pane` is boxed inside `Leaf` to keep the enum small — `Split` only
/// holds two `Box<Self>`, an `f32`, and a `SplitDirection`.
enum PaneNode {
    /// A terminal pane (leaf node).
    Leaf(Box<Pane>),

    /// An internal split node dividing space between two subtrees.
    Split {
        /// The axis of the split.
        direction: SplitDirection,

        /// Fraction of space allocated to the first child (0.0..=1.0).
        /// Clamped to [`MIN_SPLIT_RATIO`]..=[`MAX_SPLIT_RATIO`].
        ratio: f32,

        /// The first (left or top) child.
        first: Box<Self>,

        /// The second (right or bottom) child.
        second: Box<Self>,
    },
}

impl std::fmt::Debug for PaneNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Leaf(pane) => f.debug_tuple("Leaf").field(&**pane).finish(),
            Self::Split {
                direction,
                ratio,
                first,
                second,
            } => f
                .debug_struct("Split")
                .field("direction", direction)
                .field("ratio", ratio)
                .field("first", first)
                .field("second", second)
                .finish(),
        }
    }
}

impl PaneNode {
    /// Return the number of leaf panes in this subtree.
    fn pane_count(&self) -> usize {
        match self {
            Self::Leaf(_) => 1,
            Self::Split { first, second, .. } => first.pane_count() + second.pane_count(),
        }
    }

    /// Find a pane by id (immutable).
    fn find(&self, id: PaneId) -> Option<&Pane> {
        match self {
            Self::Leaf(pane) if pane.id == id => Some(pane),
            Self::Leaf(_) => None,
            Self::Split { first, second, .. } => first.find(id).or_else(|| second.find(id)),
        }
    }

    /// Find a pane by id (mutable).
    fn find_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        match self {
            Self::Leaf(pane) if pane.id == id => Some(pane),
            Self::Leaf(_) => None,
            Self::Split { first, second, .. } => first.find_mut(id).or_else(|| second.find_mut(id)),
        }
    }

    /// Check if the target pane exists in this subtree.
    fn contains(&self, id: PaneId) -> bool {
        self.find(id).is_some()
    }

    /// Collect all leaf pane references into `out`.
    fn collect_panes<'a>(&'a self, out: &mut Vec<&'a Pane>) {
        match self {
            Self::Leaf(pane) => out.push(pane),
            Self::Split { first, second, .. } => {
                first.collect_panes(out);
                second.collect_panes(out);
            }
        }
    }

    /// Call `visit` with each leaf pane in the order [`Self::collect_panes`]
    /// lists them, stopping at the first break. Nothing is allocated here.
    fn try_for_each_pane<B>(
        &self,
        visit: &mut impl FnMut(&Pane) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        match self {
            Self::Leaf(pane) => visit(pane),
            Self::Split { first, second, .. } => {
                first.try_for_each_pane(visit)?;
                second.try_for_each_pane(visit)
            }
        }
    }

    /// [`Self::try_for_each_pane`] with a mutable pane. Nothing is allocated
    /// here.
    fn try_for_each_pane_mut<B>(
        &mut self,
        visit: &mut impl FnMut(&mut Pane) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        match self {
            Self::Leaf(pane) => visit(pane),
            Self::Split { first, second, .. } => {
                first.try_for_each_pane_mut(visit)?;
                second.try_for_each_pane_mut(visit)
            }
        }
    }

    /// Collect all mutable leaf pane references into `out`.
    fn collect_panes_mut<'a>(&'a mut self, out: &mut Vec<&'a mut Pane>) {
        match self {
            Self::Leaf(pane) => out.push(pane),
            Self::Split { first, second, .. } => {
                first.collect_panes_mut(out);
                second.collect_panes_mut(out);
            }
        }
    }

    /// Compute the layout rectangle for each leaf pane.
    fn layout(&self, rect: Rect, out: &mut Vec<(PaneId, Rect)>) {
        // The visitor never breaks, so the walk always completes.
        let _ = self.try_for_each_layout(rect, &mut |pane, pane_rect| {
            out.push((pane.id, pane_rect));
            ControlFlow::<()>::Continue(())
        });
    }

    /// Call `visit` with each leaf pane and its layout rectangle, in the order
    /// [`Self::layout`] lists them, stopping at the first break.
    ///
    /// [`Self::layout`] is built on this, so the two cannot disagree; nothing
    /// is allocated here.
    fn try_for_each_layout<B>(
        &self,
        rect: Rect,
        visit: &mut impl FnMut(&Pane, Rect) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        match self {
            Self::Leaf(pane) => visit(pane, rect),
            Self::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                let (r1, r2) = split_rect(rect, *direction, *ratio);
                first.try_for_each_layout(r1, visit)?;
                second.try_for_each_layout(r2, visit)
            }
        }
    }

    /// Collect all split borders with their screen rects.
    ///
    /// For each `Split` node, computes the split coordinate and emits a
    /// [`SplitBorder`] whose `rect` is a thin (1px) strip at the split
    /// line spanning the full cross-axis extent of the parent rect.
    /// Then recurses into both children with their respective sub-rects.
    ///
    /// `active_pane` is the currently focused pane; used to compute
    /// [`SplitBorder::active_subtree`] for tmux-style half-highlighted
    /// borders.
    fn split_borders(&self, rect: Rect, active_pane: PaneId, out: &mut Vec<SplitBorder>) {
        match self {
            Self::Leaf(_) => {}
            Self::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                let (r1, r2) = split_rect(rect, *direction, *ratio);

                // Emit a border descriptor for this split.
                let border_rect = match direction {
                    SplitDirection::Horizontal => {
                        // Vertical dividing line at split_x.
                        let split_x = r1.max.x;
                        Rect::from_min_max(
                            point(split_x - 0.5, rect.min.y),
                            point(split_x + 0.5, rect.max.y),
                        )
                    }
                    SplitDirection::Vertical => {
                        // Horizontal dividing line at split_y.
                        let split_y = r1.max.y;
                        Rect::from_min_max(
                            point(rect.min.x, split_y - 0.5),
                            point(rect.max.x, split_y + 0.5),
                        )
                    }
                };

                // Determine which subtree (if either) contains the active pane.
                let active_subtree = if first.contains(active_pane) {
                    ActiveSubtree::First
                } else if second.contains(active_pane) {
                    ActiveSubtree::Second
                } else {
                    ActiveSubtree::Neither
                };

                // A leaf from each side names this split and no other.
                if let (Some(first_leaf), Some(second_leaf)) =
                    (first.first_leaf_id(), second.first_leaf_id())
                {
                    out.push(SplitBorder {
                        direction: *direction,
                        split: SplitId {
                            first: first_leaf,
                            second: second_leaf,
                        },
                        rect: border_rect,
                        parent_extent: match direction {
                            SplitDirection::Horizontal => rect.width(),
                            SplitDirection::Vertical => rect.height(),
                        },
                        active_subtree,
                    });
                }

                // Recurse into children.
                first.split_borders(r1, active_pane, out);
                second.split_borders(r2, active_pane, out);
            }
        }
    }

    /// Return the `PaneId` of the leftmost/topmost leaf in this subtree.
    fn first_leaf_id(&self) -> Option<PaneId> {
        match self {
            Self::Leaf(pane) => Some(pane.id),
            Self::Split { first, .. } => first.first_leaf_id(),
        }
    }

    /// Split the target leaf into a split node. Takes `self` by value and
    /// returns the transformed tree. The new pane becomes the second child.
    fn split(self, target_id: PaneId, direction: SplitDirection, new_pane: Pane) -> Self {
        match self {
            Self::Leaf(pane) if pane.id == target_id => Self::Split {
                direction,
                ratio: 0.5,
                first: Box::new(Self::Leaf(pane)),
                second: Box::new(Self::Leaf(Box::new(new_pane))),
            },
            leaf @ Self::Leaf(_) => leaf,
            Self::Split {
                direction: d,
                ratio,
                first,
                second,
            } => {
                // Route to the correct subtree. Only one can contain the target.
                if first.contains(target_id) {
                    Self::Split {
                        direction: d,
                        ratio,
                        first: Box::new(first.split(target_id, direction, new_pane)),
                        second,
                    }
                } else {
                    Self::Split {
                        direction: d,
                        ratio,
                        first,
                        second: Box::new(second.split(target_id, direction, new_pane)),
                    }
                }
            }
        }
    }

    /// Close the target leaf. Takes `self` by value and returns:
    /// - `Ok((replacement_node, closed_pane))` on success
    /// - `Err(self)` if the target was not found in this subtree
    ///
    /// The caller must handle the single-leaf case before calling this
    /// (returns `CannotCloseLastPane`).
    fn close(self, target_id: PaneId) -> Result<(Self, Pane), Self> {
        match self {
            Self::Leaf(pane) if pane.id == target_id => {
                // The parent split should be replaced with the sibling.
                // But we don't know the sibling here — the parent handles it.
                // This case is actually handled by the Split arm checking children.
                // If we reach here, it means close was called on a bare leaf,
                // which should have been caught by the PaneTree wrapper.
                Err(Self::Leaf(pane))
            }
            leaf @ Self::Leaf(_) => Err(leaf),
            Self::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                // Check if first is the target leaf
                if let Self::Leaf(ref pane) = *first
                    && pane.id == target_id
                {
                    let Self::Leaf(closed) = *first else {
                        // We just checked it's a Leaf
                        return Err(Self::Split {
                            direction,
                            ratio,
                            first,
                            second,
                        });
                    };
                    return Ok((*second, *closed));
                }

                // Check if second is the target leaf
                if let Self::Leaf(ref pane) = *second
                    && pane.id == target_id
                {
                    let Self::Leaf(closed) = *second else {
                        return Err(Self::Split {
                            direction,
                            ratio,
                            first,
                            second,
                        });
                    };
                    return Ok((*first, *closed));
                }

                // Target is deeper — recurse
                if first.contains(target_id) {
                    match first.close(target_id) {
                        Ok((new_first, closed)) => Ok((
                            Self::Split {
                                direction,
                                ratio,
                                first: Box::new(new_first),
                                second,
                            },
                            closed,
                        )),
                        Err(old_first) => Err(Self::Split {
                            direction,
                            ratio,
                            first: Box::new(old_first),
                            second,
                        }),
                    }
                } else {
                    match second.close(target_id) {
                        Ok((new_second, closed)) => Ok((
                            Self::Split {
                                direction,
                                ratio,
                                first,
                                second: Box::new(new_second),
                            },
                            closed,
                        )),
                        Err(old_second) => Err(Self::Split {
                            direction,
                            ratio,
                            first,
                            second: Box::new(old_second),
                        }),
                    }
                }
            }
        }
    }

    /// Adjust the split ratio of the nearest ancestor split matching
    /// `direction` above `target_id`. Mutates in place.
    ///
    /// Returns `true` if a matching split was found and resized.
    fn resize(&mut self, target_id: PaneId, direction: SplitDirection, delta: f32) -> bool {
        match self {
            Self::Leaf(_) => false,
            Self::Split {
                direction: split_dir,
                ratio,
                first,
                second,
            } => {
                let in_first = first.contains(target_id);
                let in_second = second.contains(target_id);

                if !in_first && !in_second {
                    return false;
                }

                // Try deeper splits first (closest ancestor wins).
                if in_first && first.resize(target_id, direction, delta) {
                    return true;
                }
                if in_second && second.resize(target_id, direction, delta) {
                    return true;
                }

                // No deeper match — try this split.
                if *split_dir == direction {
                    *ratio = (*ratio + delta).clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
                    return true;
                }

                false
            }
        }
    }

    /// The direction and ratio of the lowest split holding both panes of
    /// `split`, or `None` if no split in this subtree holds both.
    fn lowest_split_holding(&mut self, split: SplitId) -> Option<(SplitDirection, &mut f32)> {
        match self {
            Self::Leaf(_) => None,
            Self::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                let in_first = (first.contains(split.first), first.contains(split.second));
                let in_second = (second.contains(split.first), second.contains(split.second));

                if in_first == (true, true) {
                    first.lowest_split_holding(split)
                } else if in_second == (true, true) {
                    second.lowest_split_holding(split)
                } else if (in_first.0 || in_second.0) && (in_first.1 || in_second.1) {
                    Some((*direction, ratio))
                } else {
                    None
                }
            }
        }
    }
}

// ── PaneTree (public wrapper) ────────────────────────────────────────

/// A binary tree of terminal panes.
///
/// A single-pane tab is represented as a tree with one leaf — functionally
/// identical to the current non-split `Tab`. Splits produce internal nodes.
/// The tree is always non-empty after construction: the last pane cannot be
/// closed (returns [`PaneError::CannotCloseLastPane`]).
///
/// The tree lives on the GUI thread and is never shared with PTY threads.
///
/// Internally uses `Option<PaneNode>` so that by-value tree transforms can
/// temporarily take the root. The `Option` is always `Some` outside of
/// method bodies.
pub struct PaneTree {
    /// The root of the pane tree. Always `Some` after construction.
    root: Option<PaneNode>,
}

impl std::fmt::Debug for PaneTree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.root {
            Some(node) => f.debug_tuple("PaneTree").field(node).finish(),
            None => f.write_str("PaneTree(<invalid>)"),
        }
    }
}

impl PaneTree {
    /// Create a new tree containing a single pane.
    #[must_use]
    #[allow(clippy::missing_const_for_fn)] // Box::new is not const-stable
    pub fn new(pane: Pane) -> Self {
        Self {
            root: Some(PaneNode::Leaf(Box::new(pane))),
        }
    }

    /// Borrow the root node. Returns `Err` if the tree is in an invalid
    /// (empty) state, which should never happen in normal operation.
    fn root(&self) -> Result<&PaneNode, PaneError> {
        self.root.as_ref().ok_or(PaneError::InvalidState)
    }

    /// Borrow the root node mutably.
    fn root_mut(&mut self) -> Result<&mut PaneNode, PaneError> {
        self.root.as_mut().ok_or(PaneError::InvalidState)
    }

    /// Take the root node out for by-value transformation, leaving `None`
    /// temporarily.
    fn take_root(&mut self) -> Result<PaneNode, PaneError> {
        self.root.take().ok_or(PaneError::InvalidState)
    }

    // ── Queries ──────────────────────────────────────────────────────

    /// Return the number of leaf panes in the tree.
    ///
    /// # Errors
    ///
    /// Returns [`PaneError::InvalidState`] if the tree is empty (bug).
    pub fn pane_count(&self) -> Result<usize, PaneError> {
        Ok(self.root()?.pane_count())
    }

    /// Find a pane by id (immutable).
    #[must_use]
    pub fn find(&self, id: PaneId) -> Option<&Pane> {
        self.root.as_ref().and_then(|r| r.find(id))
    }

    /// Find a pane by id (mutable).
    #[must_use]
    pub fn find_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.root.as_mut().and_then(|r| r.find_mut(id))
    }

    /// Collect references to all leaf panes (depth-first order).
    ///
    /// # Errors
    ///
    /// Returns [`PaneError::InvalidState`] if the tree is empty (bug).
    pub fn iter_panes(&self) -> Result<Vec<&Pane>, PaneError> {
        let root = self.root()?;
        let mut panes = Vec::with_capacity(root.pane_count());
        root.collect_panes(&mut panes);
        Ok(panes)
    }

    /// Call `visit` with each leaf pane, in the order [`PaneTree::iter_panes`]
    /// returns them, stopping at the first [`ControlFlow::Break`], whose value
    /// is returned.
    ///
    /// This is [`PaneTree::iter_panes`] without the `Vec`: it allocates
    /// nothing, for callers that run every frame and usually only compare
    /// what they see.
    ///
    /// # Errors
    ///
    /// Returns [`PaneError::InvalidState`] if the tree is empty (bug).
    pub fn try_for_each_pane<B>(
        &self,
        mut visit: impl FnMut(&Pane) -> ControlFlow<B>,
    ) -> Result<ControlFlow<B>, PaneError> {
        let root = self.root()?;
        Ok(root.try_for_each_pane(&mut visit))
    }

    /// [`PaneTree::try_for_each_pane`] with a mutable pane: the same order, the
    /// same stop at the first break, and no allocation.
    ///
    /// # Errors
    ///
    /// Returns [`PaneError::InvalidState`] if the tree is empty (bug).
    pub fn try_for_each_pane_mut<B>(
        &mut self,
        mut visit: impl FnMut(&mut Pane) -> ControlFlow<B>,
    ) -> Result<ControlFlow<B>, PaneError> {
        let root = self.root_mut()?;
        Ok(root.try_for_each_pane_mut(&mut visit))
    }

    /// Collect mutable references to all leaf panes (depth-first order).
    ///
    /// # Errors
    ///
    /// Returns [`PaneError::InvalidState`] if the tree is empty (bug).
    pub fn iter_panes_mut(&mut self) -> Result<Vec<&mut Pane>, PaneError> {
        let root = self.root_mut()?;
        let count = root.pane_count();
        let mut panes = Vec::with_capacity(count);
        root.collect_panes_mut(&mut panes);
        Ok(panes)
    }

    // ── Layout ───────────────────────────────────────────────────────

    /// Compute the layout rectangle for each leaf pane.
    ///
    /// Returns a `Vec` of `(PaneId, Rect)` pairs in depth-first order.
    /// The caller uses these rects to position each pane's terminal widget.
    ///
    /// # Errors
    ///
    /// Returns [`PaneError::InvalidState`] if the tree is empty (bug).
    pub fn layout(&self, rect: Rect) -> Result<Vec<(PaneId, Rect)>, PaneError> {
        let root = self.root()?;
        let mut result = Vec::with_capacity(root.pane_count());
        root.layout(rect, &mut result);
        Ok(result)
    }

    /// Call `visit` with each leaf pane and its layout rectangle, in the
    /// order [`PaneTree::layout`] returns them, stopping at the first
    /// [`ControlFlow::Break`], whose value is returned.
    ///
    /// This is [`PaneTree::layout`] without the `Vec`: it allocates nothing,
    /// for callers that run every frame and usually only compare what they
    /// see.
    ///
    /// # Errors
    ///
    /// Returns [`PaneError::InvalidState`] if the tree is empty (bug).
    pub fn try_for_each_layout<B>(
        &self,
        rect: Rect,
        mut visit: impl FnMut(&Pane, Rect) -> ControlFlow<B>,
    ) -> Result<ControlFlow<B>, PaneError> {
        let root = self.root()?;
        Ok(root.try_for_each_layout(rect, &mut visit))
    }

    /// Compute the split borders for the current tree layout.
    ///
    /// Returns a [`SplitBorder`] for each internal split node, with the
    /// screen-space rect of the border line and enough info to drive
    /// [`PaneTree::split_members`] when a drag starts.
    ///
    /// `active_pane` is the currently focused pane; each returned
    /// [`SplitBorder`] carries an `active_subtree` field indicating
    /// which subtree the active pane belongs to, enabling tmux-style
    /// half-highlighted border rendering.
    ///
    /// Returns an empty `Vec` when the tree has only one pane.
    ///
    /// # Errors
    ///
    /// Returns [`PaneError::InvalidState`] if the tree is empty (bug).
    pub fn split_borders(
        &self,
        rect: Rect,
        active_pane: PaneId,
    ) -> Result<Vec<SplitBorder>, PaneError> {
        let root = self.root()?;
        let mut borders = Vec::new();
        root.split_borders(rect, active_pane, &mut borders);
        Ok(borders)
    }

    // ── Mutations ────────────────────────────────────────────────────

    /// Split the pane identified by `target_id`, creating a new pane.
    ///
    /// The `make_pane` closure receives the new pane's `PaneId` and must
    /// return a fully constructed `Pane` (with PTY channels etc.). The
    /// existing pane becomes the first child; the new pane becomes the
    /// second child.
    ///
    /// Returns the new pane's `PaneId` on success.
    ///
    /// # Errors
    ///
    /// - [`PaneError::NotFound`] if `target_id` does not exist.
    /// - [`PaneError::InvalidState`] if the tree is empty (bug).
    pub fn split<F>(
        &mut self,
        target_id: PaneId,
        direction: SplitDirection,
        id_gen: &mut PaneIdGenerator,
        make_pane: F,
    ) -> Result<PaneId, PaneError>
    where
        F: FnOnce(PaneId) -> Pane,
    {
        let root = self.take_root()?;

        // Verify target exists before allocating the new pane.
        if root.find(target_id).is_none() {
            self.root = Some(root);
            return Err(PaneError::NotFound(target_id));
        }

        let new_id = id_gen.next_id();
        let new_pane = make_pane(new_id);
        self.root = Some(root.split(target_id, direction, new_pane));
        Ok(new_id)
    }

    /// Split the pane identified by `target_id` using a pre-built `Pane`.
    ///
    /// This is a lower-level variant of [`Self::split`] for callers that need to
    /// pre-allocate the `PaneId` before acquiring other borrows.  The caller is
    /// responsible for ensuring `new_pane.id` was obtained from the same
    /// [`PaneIdGenerator`] that manages this tree.
    ///
    /// # Errors
    ///
    /// - [`PaneError::NotFound`] if `target_id` does not exist.
    /// - [`PaneError::InvalidState`] if the tree is empty (bug).
    pub fn split_with_id(
        &mut self,
        target_id: PaneId,
        direction: SplitDirection,
        new_pane: Pane,
    ) -> Result<PaneId, PaneError> {
        let root = self.take_root()?;

        if root.find(target_id).is_none() {
            self.root = Some(root);
            return Err(PaneError::NotFound(target_id));
        }

        let new_id = new_pane.id;
        self.root = Some(root.split(target_id, direction, new_pane));
        Ok(new_id)
    }

    /// Put this whole tree and `second` side by side (or one above the other)
    /// under a new root split: this tree is its first child, `second` its
    /// second.
    ///
    /// `ratio` is the first child's share, clamped as every split ratio is. It
    /// may come from a layout file, which can hold any number, so one that is
    /// not a number becomes an even split. The two trees must not share a pane
    /// id.
    ///
    /// # Errors
    ///
    /// Returns [`PaneError::InvalidState`] if either tree is empty (bug); this
    /// tree is then left as it was.
    pub fn join_second(
        &mut self,
        direction: SplitDirection,
        ratio: f32,
        second: Self,
    ) -> Result<(), PaneError> {
        let second = second.root.ok_or(PaneError::InvalidState)?;
        let first = self.take_root()?;
        let ratio = if ratio.is_nan() { 0.5 } else { ratio };
        self.root = Some(PaneNode::Split {
            direction,
            ratio: ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO),
            first: Box::new(first),
            second: Box::new(second),
        });
        Ok(())
    }

    /// Close the pane identified by `target_id`, collapsing its parent split.
    ///
    /// # Errors
    ///
    /// - [`PaneError::CannotCloseLastPane`] if this is the only pane.
    /// - [`PaneError::NotFound`] if `target_id` does not exist.
    /// - [`PaneError::InvalidState`] if the tree is empty (bug).
    pub fn close(&mut self, target_id: PaneId) -> Result<ClosedPaneResult, PaneError> {
        let root = self.take_root()?;

        // Single leaf: cannot close
        if let PaneNode::Leaf(ref pane) = root {
            if pane.id == target_id {
                self.root = Some(root);
                return Err(PaneError::CannotCloseLastPane);
            }
            self.root = Some(root);
            return Err(PaneError::NotFound(target_id));
        }

        // Verify target exists
        if root.find(target_id).is_none() {
            self.root = Some(root);
            return Err(PaneError::NotFound(target_id));
        }

        match root.close(target_id) {
            Ok((new_root, closed_pane)) => {
                self.root = Some(new_root);
                Ok(ClosedPaneResult { closed_pane })
            }
            Err(old_root) => {
                // Should not happen since we verified the target exists
                self.root = Some(old_root);
                Err(PaneError::NotFound(target_id))
            }
        }
    }

    /// Adjust the split ratio of the nearest ancestor split matching
    /// `direction` above the pane identified by `target_id`.
    ///
    /// `delta` is added to the current ratio and clamped to
    /// `0.1..=0.9`.
    ///
    /// # Errors
    ///
    /// - [`PaneError::NotFound`] if `target_id` does not exist.
    /// - [`PaneError::NoSplitInDirection`] if no ancestor split matches.
    /// - [`PaneError::InvalidState`] if the tree is empty (bug).
    pub fn resize_split(
        &mut self,
        target_id: PaneId,
        direction: SplitDirection,
        delta: f32,
    ) -> Result<(), PaneError> {
        let root = self.root_mut()?;

        if root.find(target_id).is_none() {
            return Err(PaneError::NotFound(target_id));
        }

        if root.resize(target_id, direction, delta) {
            Ok(())
        } else {
            Err(PaneError::NoSplitInDirection {
                pane: target_id,
                direction,
            })
        }
    }

    /// Adjust the ratio of the one split that `split` names: the lowest split
    /// holding both of its panes. This is what dragging a divider does.
    /// [`Self::resize_split`] instead picks a split from a single pane, which
    /// cannot reach an outer split when an inner one has the same direction.
    ///
    /// `delta` is added to the current ratio and clamped to
    /// `0.1..=0.9`. Nothing is allocated here.
    ///
    /// # Errors
    ///
    /// The tree is unchanged in every error case.
    ///
    /// - [`PaneError::NotFound`] if either pane does not exist.
    /// - [`PaneError::NoSplitInDirection`] if both panes are the same one, or
    ///   the split holding them does not run in `direction` (the tree was
    ///   rearranged since the split was named).
    /// - [`PaneError::InvalidState`] if the tree is empty (bug).
    pub fn resize_identified_split(
        &mut self,
        split: SplitId,
        direction: SplitDirection,
        delta: f32,
    ) -> Result<(), PaneError> {
        let root = self.root_mut()?;

        for pane in [split.first, split.second] {
            if !root.contains(pane) {
                return Err(PaneError::NotFound(pane));
            }
        }

        let no_split = PaneError::NoSplitInDirection {
            pane: split.first,
            direction,
        };
        if split.first == split.second {
            return Err(no_split);
        }

        match root.lowest_split_holding(split) {
            Some((found, ratio)) if found == direction => {
                *ratio = (*ratio + delta).clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
                Ok(())
            }
            _ => Err(no_split),
        }
    }

    /// Serialise the pane tree as a flat `Vec<LayoutPane>` suitable for
    /// writing to a layout TOML file.
    ///
    /// `cwd_fn` is called for each leaf pane id and should return the current
    /// working directory of that pane as a string (typically via
    /// `crate::gui::platform::read_cwd`).  Returning `None` omits the
    /// `directory` field.
    #[must_use]
    pub fn to_layout_panes<F>(
        &self,
        active_pane: Option<PaneId>,
        cwd_fn: F,
    ) -> Vec<freminal_common::layout::LayoutPane>
    where
        F: Fn(PaneId) -> Option<String>,
    {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            collect_layout_panes(root, None, None, active_pane, &cwd_fn, &mut out);
        }
        out
    }

    /// Serialise the pane tree as a `PaneTreeSnapshot` for inclusion in a
    /// FREC recording's initial topology.
    ///
    /// `cwd_fn` is called for each leaf pane id and should return the current
    /// working directory of that pane as a string (typically via
    /// `crate::gui::platform::read_cwd`).  `None` omits the `cwd` field on
    /// the leaf.
    ///
    /// `shell_fn` is called for each leaf pane id and should return the
    /// shell command used to launch the pane, if known.  Most callers will
    /// return `None` — the shell is not tracked per-pane today.
    ///
    /// Returns `None` if the tree is in an invalid (empty) state.  Callers
    /// should treat this as a bug rather than a user-facing condition.
    #[must_use]
    pub fn to_recording_snapshot<C, S>(
        &self,
        cwd_fn: C,
        shell_fn: S,
    ) -> Option<freminal_terminal_emulator::recording::PaneTreeSnapshot>
    where
        C: Fn(PaneId) -> Option<String>,
        S: Fn(PaneId) -> Option<String>,
    {
        let root = self.root.as_ref()?;
        Some(freminal_terminal_emulator::recording::PaneTreeSnapshot {
            node: build_pane_node_snapshot(root, &cwd_fn, &shell_fn),
        })
    }

    /// Whether this tree has the splits and panes `recorded` describes: the
    /// same shape, directions, ratios (bit for bit) and pane ids. What a leaf
    /// says about its pane beyond the id is not compared.
    ///
    /// An empty tree (impossible outside a method body) matches anything, so
    /// that it cannot make a caller record a layout on every frame.
    pub(super) fn matches_recording_snapshot(
        &self,
        recorded: &freminal_terminal_emulator::recording::PaneTreeSnapshot,
    ) -> bool {
        self.root
            .as_ref()
            .is_none_or(|root| node_matches_snapshot(root, &recorded.node))
    }
}

// ---------------------------------------------------------------------------
//  Layout serialisation helpers (private)
// ---------------------------------------------------------------------------

/// Recursively walk a `PaneNode` tree and append `LayoutPane` entries to `out`.
///
/// Each split node is assigned a stable string id of the form `split_<first>_<second>`
/// built from the leaf-pane ids of its two subtrees' first leaves.
fn collect_layout_panes<F>(
    node: &PaneNode,
    parent_id: Option<&str>,
    position: Option<freminal_common::layout::LayoutPanePosition>,
    active_pane: Option<PaneId>,
    cwd_fn: &F,
    out: &mut Vec<freminal_common::layout::LayoutPane>,
) where
    F: Fn(PaneId) -> Option<String>,
{
    match node {
        PaneNode::Leaf(pane) => {
            let cwd = cwd_fn(pane.id);
            out.push(freminal_common::layout::LayoutPane {
                id: pane.id.to_string(),
                parent: parent_id.map(str::to_owned),
                position,
                split: None,
                ratio: 0.5,
                directory: cwd,
                command: None,
                shell: None,
                env: freminal_common::preset::PresetEnv::default(),
                // The name the pane has now, configured or not. The preset's
                // own shell, command and env stay out: written beside the name
                // they would win over later edits to the preset.
                preset: pane.preset.name().map(str::to_owned),
                title: if pane.title.is_empty() || pane.title == "Terminal" {
                    None
                } else {
                    Some(pane.title.clone())
                },
                active: active_pane == Some(pane.id),
            });
        }
        PaneNode::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            // Derive a stable id from the first-leaf ids of each child.
            let first_leaf = first
                .first_leaf_id()
                .map_or_else(|| "?".to_owned(), |id| id.to_string());
            let second_leaf = second
                .first_leaf_id()
                .map_or_else(|| "?".to_owned(), |id| id.to_string());
            let split_id = format!("split_{first_leaf}_{second_leaf}");

            let layout_dir = match direction {
                // SplitDirection::Horizontal = left/right split (vertical divider)
                // LayoutSplitDirection::Vertical = left/right split (vertical divider)
                SplitDirection::Horizontal => {
                    freminal_common::layout::LayoutSplitDirection::Vertical
                }
                // SplitDirection::Vertical = top/bottom split (horizontal divider)
                // LayoutSplitDirection::Horizontal = top/bottom split (horizontal divider)
                SplitDirection::Vertical => {
                    freminal_common::layout::LayoutSplitDirection::Horizontal
                }
            };

            out.push(freminal_common::layout::LayoutPane {
                id: split_id.clone(),
                parent: parent_id.map(str::to_owned),
                position,
                split: Some(layout_dir),
                ratio: *ratio,
                directory: None,
                command: None,
                shell: None,
                env: freminal_common::preset::PresetEnv::default(),
                preset: None,
                title: None,
                active: false,
            });

            collect_layout_panes(
                first,
                Some(&split_id),
                Some(freminal_common::layout::LayoutPanePosition::First),
                active_pane,
                cwd_fn,
                out,
            );
            collect_layout_panes(
                second,
                Some(&split_id),
                Some(freminal_common::layout::LayoutPanePosition::Second),
                active_pane,
                cwd_fn,
                out,
            );
        }
    }
}

/// A split's direction as a recording stores it.
const fn recording_direction(
    direction: SplitDirection,
) -> freminal_terminal_emulator::recording::RecordingSplitDirection {
    use freminal_terminal_emulator::recording::RecordingSplitDirection;

    match direction {
        SplitDirection::Horizontal => RecordingSplitDirection::Horizontal,
        SplitDirection::Vertical => RecordingSplitDirection::Vertical,
    }
}

/// [`PaneTree::matches_recording_snapshot`] for one subtree.
fn node_matches_snapshot(
    node: &PaneNode,
    recorded: &freminal_terminal_emulator::recording::PaneNodeSnapshot,
) -> bool {
    use freminal_terminal_emulator::recording::PaneNodeSnapshot;

    match (node, recorded) {
        (
            PaneNode::Leaf(pane),
            PaneNodeSnapshot::Leaf {
                pane_id,
                cols: _,
                rows: _,
                cwd: _,
                shell: _,
                title: _,
            },
        ) => recording_id(pane.id.raw()) == *pane_id,
        (
            PaneNode::Split {
                direction,
                ratio,
                first,
                second,
            },
            PaneNodeSnapshot::Split {
                direction: recorded_direction,
                ratio: recorded_ratio,
                first: recorded_first,
                second: recorded_second,
            },
        ) => {
            recording_direction(*direction) == *recorded_direction
                && ratio.to_bits() == recorded_ratio.to_bits()
                && node_matches_snapshot(first, recorded_first)
                && node_matches_snapshot(second, recorded_second)
        }
        (PaneNode::Leaf(_), PaneNodeSnapshot::Split { .. })
        | (PaneNode::Split { .. }, PaneNodeSnapshot::Leaf { .. }) => false,
    }
}

/// Recursively walk a `PaneNode` tree and produce a `PaneNodeSnapshot`
/// for a FREC recording's header or layout event.
///
/// `cwd_fn` / `shell_fn` are called at every leaf to populate the
/// corresponding fields on `PaneNodeSnapshot::Leaf`.  Split nodes have no
/// direct callback equivalents — their `direction` and `ratio` are copied
/// straight from the tree node.
///
/// Cols/rows are the size the pane was last told (`last_sent_size`), falling
/// back to its latest `TerminalSnapshot` when nothing has been sent or the
/// sent size was forgotten.  The published snapshot can be older than a
/// `PaneResize` the recording already holds, and a reader would then go back to
/// a size the pane no longer has; a size that was sent but not yet applied is
/// followed by its own `PaneResize`.  A zero size from the snapshot is
/// recorded as-is, so a downstream reader can detect the anomaly.
fn build_pane_node_snapshot<C, S>(
    node: &PaneNode,
    cwd_fn: &C,
    shell_fn: &S,
) -> freminal_terminal_emulator::recording::PaneNodeSnapshot
where
    C: Fn(PaneId) -> Option<String>,
    S: Fn(PaneId) -> Option<String>,
{
    use freminal_terminal_emulator::recording::PaneNodeSnapshot;

    match node {
        PaneNode::Leaf(pane) => {
            let (cols, rows) = match pane.view_state.last_sent_size {
                (0, 0) => {
                    let snap = pane.arc_swap.load();
                    (snap.term_width, snap.height)
                }
                sent => sent,
            };
            PaneNodeSnapshot::Leaf {
                pane_id: recording_id(pane.id.raw()),
                cols: u32::try_from(cols).unwrap_or(u32::MAX),
                rows: u32::try_from(rows).unwrap_or(u32::MAX),
                cwd: cwd_fn(pane.id),
                shell: shell_fn(pane.id),
                title: pane.title.clone(),
            }
        }
        PaneNode::Split {
            direction,
            ratio,
            first,
            second,
        } => PaneNodeSnapshot::Split {
            direction: recording_direction(*direction),
            ratio: *ratio,
            first: Box::new(build_pane_node_snapshot(first, cwd_fn, shell_fn)),
            second: Box::new(build_pane_node_snapshot(second, cwd_fn, shell_fn)),
        },
    }
}

// ── Layout helpers ───────────────────────────────────────────────────

/// Split a rectangle along the given direction at the given ratio.
const fn split_rect(rect: Rect, direction: SplitDirection, ratio: f32) -> (Rect, Rect) {
    match direction {
        SplitDirection::Horizontal => {
            let split_x = rect.width().mul_add(ratio, rect.min.x).round();
            let left = Rect::from_min_max(rect.min, point(split_x, rect.max.y));
            let right = Rect::from_min_max(point(split_x, rect.min.y), rect.max);
            (left, right)
        }
        SplitDirection::Vertical => {
            let split_y = rect.height().mul_add(ratio, rect.min.y).round();
            let top = Rect::from_min_max(rect.min, point(rect.max.x, split_y));
            let bottom = Rect::from_min_max(point(rect.min.x, split_y), rect.max);
            (top, bottom)
        }
    }
}

/// Whether the tab bar owns the pointer this frame.
///
/// The bar owns it while a tab is being dragged, and while a drag that was
/// cancelled (Escape) is still held until the button comes up. Whatever the
/// pointer is over meanwhile, it belongs to the tab bar's gesture, not to the
/// pane under it.
///
/// A named enum rather than `chrome_damage::TabBarDragState`: that type
/// describes what the tab bar drew for damage purposes, and `chrome_damage`
/// already depends on this module, so reusing it here would make the two
/// depend on each other. `chrome_damage` converts one into the other
/// (`From<TabBarDragState>`), so this module names no chrome type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum TabBarPointer {
    /// The tab bar owns the pointer.
    Owned,
    /// The tab bar does not own the pointer.
    Free,
}

/// Whether focus may follow the mouse this frame, and if not, why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum HoverFocus {
    /// Nothing holds it back.
    Follows,
    /// The tab bar owns the pointer.
    TabBarHasPointer,
    /// The terminals are held back: a dialog, a picker, a menu or the like is
    /// open. Moving the focus under it would change which pane's surfaces can
    /// cover it and take its keys.
    OverlayOpen,
    /// The pointer did not move this frame. A pointer resting over a pane says
    /// nothing new, and following it would undo every other change of focus (a
    /// key, a split, a close, a tab switch) on the next frame drawn.
    PointerStill,
    /// The panes are not as the last frame left them: another pane or tab has
    /// focus, or a pane is somewhere else. A motion the pointer made before
    /// that, too slight to be drawn then, is still queued in this frame, and
    /// where it was made now means another pane.
    PanesChanged,
}

impl From<TabBarPointer> for HoverFocus {
    fn from(tab_bar: TabBarPointer) -> Self {
        match tab_bar {
            TabBarPointer::Owned => Self::TabBarHasPointer,
            TabBarPointer::Free => Self::Follows,
        }
    }
}

/// Decide whether a **non-active** pane should receive keyboard focus this
/// frame.
///
/// The caller is responsible for only invoking this for non-active panes (the
/// active pane never re-focuses itself). A non-active pane is focused when
/// either:
///
/// - its terminal was explicitly left-clicked (`left_clicked`), or
/// - focus-follows-mouse is enabled (`focus_follows_mouse`), the pointer is
///   currently over the pane, its content or its title bar
///   (`pointer_over_pane`), and nothing holds the hover back (`hover`).
///
/// A press on the title bar also focuses its pane; the terminal does not see
/// that press, so it is decided apart from this.
///
/// Only the hover arm yields. Dragging a tab across a split pane must not
/// change the active pane, because the pointer's position then says nothing
/// about where the user wants keyboard focus, and neither does moving it about
/// while an overlay is open, or leaving it where it is. A click is the user's
/// explicit choice and is unaffected.
///
/// Following the mouse only changes the *focused* (keyboard target) pane; it
/// never retargets in-flight mouse input.
#[must_use]
pub(in crate::gui) const fn should_focus_inactive_pane(
    left_clicked: bool,
    focus_follows_mouse: bool,
    pointer_over_pane: bool,
    hover: HoverFocus,
) -> bool {
    let follows_mouse =
        focus_follows_mouse && pointer_over_pane && matches!(hover, HoverFocus::Follows);
    left_clicked || follows_mouse
}

/// Find which pane (if any) a point lands in, given the current pane
/// layout.
///
/// Used on pane-border drag release to determine which pane should receive
/// focus, since focus-follows-mouse is frozen for the duration of the drag
/// (see `should_focus_inactive_pane` callers in `app_impl.rs`). `layout` is
/// the `Vec<(PaneId, Rect)>` produced by `PaneNode::layout`; the first
/// entry whose rect contains `pos` wins. Returns `None` when `pos` is not
/// over any pane in `layout` (e.g. the drag ended outside the terminal
/// band).
#[must_use]
pub fn pane_at_pos(layout: &[(PaneId, Rect)], pos: Point) -> Option<PaneId> {
    layout
        .iter()
        .find(|(_, rect)| rect.contains(pos))
        .map(|(id, _)| *id)
}

// ── Tests ────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_common::buffer_states::row_number::RowNumber;

    // ── should_focus_pane tests ───────────────────────────

    use HoverFocus::{Follows, OverlayOpen, TabBarHasPointer};

    #[test]
    fn click_focuses_inactive_pane_regardless_of_ffm() {
        // A left-click on a non-active pane always transfers focus, even when
        // focus-follows-mouse is disabled and the pointer is not over it.
        assert!(should_focus_inactive_pane(true, false, false, Follows));
        assert!(should_focus_inactive_pane(true, true, true, Follows));
    }

    #[test]
    fn click_focuses_inactive_pane_even_while_the_tab_bar_owns_the_pointer() {
        // The click arm is the user's explicit choice; only the hover arm
        // yields to the tab bar.
        assert!(should_focus_inactive_pane(
            true,
            false,
            false,
            TabBarHasPointer
        ));
        assert!(should_focus_inactive_pane(
            true,
            true,
            true,
            TabBarHasPointer
        ));
    }

    #[test]
    fn hover_focuses_inactive_pane_only_when_ffm_enabled() {
        // Hover over a non-active pane focuses it only when focus-follows-mouse
        // is enabled.
        assert!(should_focus_inactive_pane(false, true, true, Follows));
        assert!(!should_focus_inactive_pane(false, false, true, Follows));
    }

    #[test]
    fn hover_does_not_focus_inactive_pane_while_the_tab_bar_owns_the_pointer() {
        // A tab dragged over a split pane (or a cancelled drag still held)
        // must not switch the active pane, with focus-follows-mouse on.
        assert!(!should_focus_inactive_pane(
            false,
            true,
            true,
            TabBarHasPointer
        ));
        assert!(!should_focus_inactive_pane(
            false,
            false,
            true,
            TabBarHasPointer
        ));
    }

    #[test]
    fn no_focus_when_inactive_and_no_interaction() {
        // A non-active pane with no click and no pointer-over does not focus.
        assert!(!should_focus_inactive_pane(false, true, false, Follows));
        assert!(!should_focus_inactive_pane(false, false, false, Follows));
        assert!(!should_focus_inactive_pane(
            false,
            true,
            false,
            TabBarHasPointer
        ));
    }

    #[test]
    fn hover_does_not_focus_inactive_pane_while_an_overlay_is_open() {
        // Moving the focus under a picker could put a search bar over it, which
        // would take the picker's keys.
        assert!(!should_focus_inactive_pane(false, true, true, OverlayOpen));
        // A click is unaffected.
        assert!(should_focus_inactive_pane(true, true, true, OverlayOpen));
        assert!(should_focus_inactive_pane(true, false, false, OverlayOpen));
    }

    #[test]
    fn the_tab_bar_pointer_decides_whether_a_hover_follows() {
        assert_eq!(HoverFocus::from(TabBarPointer::Free), Follows);
        assert_eq!(HoverFocus::from(TabBarPointer::Owned), TabBarHasPointer);
    }

    // ── pane_at_pos tests ───────────────────────────────

    #[test]
    fn pane_at_pos_finds_containing_pane() {
        let pane_a = PaneId(0);
        let pane_b = PaneId(1);
        let layout = vec![
            (
                pane_a,
                Rect::from_min_max(point(0.0, 0.0), point(100.0, 100.0)),
            ),
            (
                pane_b,
                Rect::from_min_max(point(100.0, 0.0), point(200.0, 100.0)),
            ),
        ];

        assert_eq!(
            pane_at_pos(&layout, point(50.0, 50.0)),
            Some(pane_a),
            "point inside pane A's rect must resolve to pane A"
        );
        assert_eq!(
            pane_at_pos(&layout, point(150.0, 50.0)),
            Some(pane_b),
            "point inside pane B's rect must resolve to pane B"
        );
    }

    #[test]
    fn pane_at_pos_outside_all_panes_returns_none() {
        let pane_a = PaneId(0);
        let layout = vec![(
            pane_a,
            Rect::from_min_max(point(0.0, 0.0), point(100.0, 100.0)),
        )];

        assert_eq!(
            pane_at_pos(&layout, point(500.0, 500.0)),
            None,
            "point outside every pane rect must resolve to None"
        );
    }

    #[test]
    fn pane_at_pos_empty_layout_returns_none() {
        let layout: Vec<(PaneId, Rect)> = Vec::new();
        assert_eq!(pane_at_pos(&layout, point(0.0, 0.0)), None);
    }

    // ── PaneId tests ─────────────────────────────────────────────────

    #[test]
    fn pane_id_first_is_zero() {
        let id = PaneId::first();
        assert_eq!(id, PaneId(0));
    }

    #[test]
    fn pane_id_equality() {
        assert_eq!(PaneId(42), PaneId(42));
        assert_ne!(PaneId(1), PaneId(2));
    }

    #[test]
    fn pane_id_display() {
        let id = PaneId(7);
        assert_eq!(format!("{id}"), "Pane(7)");
    }

    #[test]
    fn pane_id_hash_works() {
        use std::collections::HashSet;
        let mut set = HashSet::new();
        set.insert(PaneId(0));
        set.insert(PaneId(1));
        set.insert(PaneId(0)); // duplicate
        assert_eq!(set.len(), 2);
    }

    // ── PaneIdGenerator tests ────────────────────────────────────────

    #[test]
    fn generator_default_starts_at_zero() {
        let mut id_gen = PaneIdGenerator::default();
        assert_eq!(id_gen.next_id(), PaneId(0));
        assert_eq!(id_gen.next_id(), PaneId(1));
        assert_eq!(id_gen.next_id(), PaneId(2));
    }

    #[test]
    fn generator_custom_start() {
        let mut id_gen = PaneIdGenerator::new(100);
        assert_eq!(id_gen.next_id(), PaneId(100));
        assert_eq!(id_gen.next_id(), PaneId(101));
    }

    #[test]
    fn generator_ids_are_unique() {
        let mut id_gen = PaneIdGenerator::default();
        let ids: Vec<PaneId> = (0..50).map(|_| id_gen.next_id()).collect();
        let unique: std::collections::HashSet<PaneId> = ids.iter().copied().collect();
        assert_eq!(ids.len(), unique.len(), "all generated ids must be unique");
    }

    // ── Pane struct tests ────────────────────────────────────────────

    /// Create a dummy `Pane` for testing.
    ///
    /// Uses disconnected channels that will fail on send/recv, which is fine
    /// for testing the pane data model.
    fn dummy_pane(id: PaneId, title: &str) -> Pane {
        let (mut pane, _input_rx) = crate::gui::app_impl::window_bench::detached_pane(id);
        title.clone_into(&mut pane.title);
        pane
    }

    /// Create a dummy pane from a `PaneId` (for use as a `make_pane` closure).
    fn make_dummy(id: PaneId) -> Pane {
        dummy_pane(id, &format!("pane-{id}"))
    }

    /// Joining puts the whole of the first tree in one half and the whole of
    /// the second in the other, each keeping its own splits.
    #[test]
    fn join_second_places_both_trees_whole() {
        let mut tree = PaneTree::new(make_dummy(PaneId(1)));
        tree.split_with_id(PaneId(1), SplitDirection::Vertical, make_dummy(PaneId(2)))
            .unwrap();
        let mut second = PaneTree::new(make_dummy(PaneId(3)));
        second
            .split_with_id(PaneId(3), SplitDirection::Vertical, make_dummy(PaneId(4)))
            .unwrap();

        tree.join_second(SplitDirection::Horizontal, 0.25, second)
            .unwrap();

        let layout = tree
            .layout(Rect::from_min_max(point(0.0, 0.0), point(100.0, 100.0)))
            .unwrap();
        let rect = |x0, y0, x1, y1| Rect::from_min_max(point(x0, y0), point(x1, y1));
        assert_eq!(
            layout,
            vec![
                (PaneId(1), rect(0.0, 0.0, 25.0, 50.0)),
                (PaneId(2), rect(0.0, 50.0, 25.0, 100.0)),
                (PaneId(3), rect(25.0, 0.0, 100.0, 50.0)),
                (PaneId(4), rect(25.0, 50.0, 100.0, 100.0)),
            ]
        );
    }

    /// A ratio outside the allowed range is clamped, and one that is not a
    /// number splits evenly, so neither side of a join is ever invisible.
    #[test]
    fn join_second_keeps_both_sides_visible() {
        for (ratio, divider) in [
            (0.0, 10.0),
            (1.0, 90.0),
            (f32::NEG_INFINITY, 10.0),
            (f32::INFINITY, 90.0),
            (f32::NAN, 50.0),
        ] {
            let mut tree = PaneTree::new(make_dummy(PaneId(1)));
            tree.join_second(
                SplitDirection::Horizontal,
                ratio,
                PaneTree::new(make_dummy(PaneId(2))),
            )
            .unwrap();

            let layout = tree
                .layout(Rect::from_min_max(point(0.0, 0.0), point(100.0, 100.0)))
                .unwrap();
            assert_eq!(
                layout[0].1,
                Rect::from_min_max(point(0.0, 0.0), point(divider, 100.0)),
                "ratio {ratio}"
            );
        }
    }

    /// Joining an empty tree, which should never exist, fails and leaves this
    /// tree as it was; joining to an empty tree fails too.
    #[test]
    fn join_second_refuses_an_empty_tree() {
        let mut tree = PaneTree::new(make_dummy(PaneId(1)));
        tree.split_with_id(PaneId(1), SplitDirection::Vertical, make_dummy(PaneId(2)))
            .unwrap();
        let area = Rect::from_min_max(point(0.0, 0.0), point(100.0, 100.0));
        let before = tree.layout(area).unwrap();

        let joined = tree.join_second(SplitDirection::Horizontal, 0.5, PaneTree { root: None });

        assert!(matches!(joined, Err(PaneError::InvalidState)));
        assert_eq!(tree.layout(area).unwrap(), before);

        let mut empty = PaneTree { root: None };
        let joined = empty.join_second(
            SplitDirection::Horizontal,
            0.5,
            PaneTree::new(make_dummy(PaneId(3))),
        );
        assert!(matches!(joined, Err(PaneError::InvalidState)));
        assert!(empty.root.is_none());
    }

    /// A dummy pane whose resize events can be read back.
    fn pane_with_input_rx(id: PaneId) -> (Pane, Receiver<InputEvent>) {
        let mut pane = dummy_pane(id, "sizing");
        let (tx, rx) = crossbeam_channel::unbounded();
        pane.input_tx = tx;
        (pane, rx)
    }

    fn resizes(rx: &Receiver<InputEvent>) -> Vec<(usize, usize, usize, usize)> {
        rx.try_iter()
            .filter_map(|event| match event {
                InputEvent::Resize(cols, rows, cell_w, cell_h) => {
                    Some((cols, rows, cell_w, cell_h))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_first_size_is_sent_as_a_grid_change() {
        let (mut pane, rx) = pane_with_input_rx(PaneId(1));

        let change = pane.send_size_if_changed((80, 24), (8, 16));

        assert_eq!(change, PaneSizeChange::Grid);
        assert_eq!(resizes(&rx), vec![(80, 24, 8, 16)]);
    }

    #[test]
    fn an_unchanged_grid_and_cell_size_send_nothing() {
        let (mut pane, rx) = pane_with_input_rx(PaneId(1));
        pane.send_size_if_changed((80, 24), (8, 16));
        let _ = resizes(&rx);

        let change = pane.send_size_if_changed((80, 24), (8, 16));

        assert_eq!(change, PaneSizeChange::Unchanged);
        assert_eq!(resizes(&rx), Vec::new());
    }

    #[test]
    fn a_new_cell_size_on_an_unchanged_grid_sends_one_resize_and_is_not_a_grid_change() {
        let (mut pane, rx) = pane_with_input_rx(PaneId(1));
        pane.send_size_if_changed((80, 24), (8, 16));
        let _ = resizes(&rx);

        let change = pane.send_size_if_changed((80, 24), (9, 18));

        assert_eq!(
            change,
            PaneSizeChange::CellSizeOnly,
            "the resize overlay keys on a grid change, not this"
        );
        assert_eq!(resizes(&rx), vec![(80, 24, 9, 18)]);
        // Recorded: the same size again is quiet.
        assert_eq!(
            pane.send_size_if_changed((80, 24), (9, 18)),
            PaneSizeChange::Unchanged
        );
        assert_eq!(resizes(&rx), Vec::new());
    }

    #[test]
    fn a_new_grid_is_sent_and_reported_as_a_grid_change() {
        let (mut pane, rx) = pane_with_input_rx(PaneId(1));
        pane.send_size_if_changed((80, 24), (8, 16));
        let _ = resizes(&rx);

        let change = pane.send_size_if_changed((70, 24), (8, 16));

        assert_eq!(change, PaneSizeChange::Grid);
        assert_eq!(resizes(&rx), vec![(70, 24, 8, 16)]);
    }

    #[test]
    fn a_pane_whose_size_was_forgotten_sends_again_even_with_the_same_cell_size() {
        let (mut pane, rx) = pane_with_input_rx(PaneId(1));
        pane.send_size_if_changed((80, 24), (8, 16));
        let _ = resizes(&rx);

        pane.view_state.forget_sent_size();
        let change = pane.send_size_if_changed((80, 24), (8, 16));

        assert_eq!(change, PaneSizeChange::Grid);
        assert_eq!(resizes(&rx), vec![(80, 24, 8, 16)]);
    }

    #[test]
    fn a_failed_send_is_not_recorded_so_the_next_frame_tries_again() {
        // The default dummy pane's receiver is dropped: every send fails.
        let mut pane = dummy_pane(PaneId(1), "gone");

        let change = pane.send_size_if_changed((80, 24), (8, 16));

        assert_eq!(change, PaneSizeChange::Unchanged);
        assert_eq!(pane.view_state.last_sent_size, (0, 0));
        assert_eq!(pane.view_state.last_sent_cell_px, (0, 0));
    }

    #[test]
    fn a_kept_pane_with_no_reader_is_not_told_its_size_again_and_again() {
        let mut pane = dummy_pane(PaneId(1), "gone");
        pane.ended = Some(crate::gui::pane_exit::ChildInput::Received);

        let change = pane.send_size_if_changed((80, 24), (8, 16));

        assert_eq!(change, PaneSizeChange::Unchanged);
        assert_eq!(pane.view_state.last_sent_size, (80, 24));
        assert_eq!(pane.view_state.last_sent_cell_px, (8, 16));
    }

    #[test]
    fn a_kept_pane_whose_reader_lives_is_still_told_its_size() {
        let (mut pane, rx) = pane_with_input_rx(PaneId(1));
        pane.ended = Some(crate::gui::pane_exit::ChildInput::Received);

        let change = pane.send_size_if_changed((80, 24), (8, 16));

        assert_eq!(change, PaneSizeChange::Grid);
        assert_eq!(resizes(&rx), vec![(80, 24, 8, 16)]);
    }

    #[test]
    fn pane_debug_includes_id_and_title() {
        let pane = dummy_pane(PaneId(42), "test pane");
        let debug = format!("{pane:?}");
        assert!(debug.contains("42"));
        assert!(debug.contains("test pane"));
    }

    #[test]
    fn pane_fields_are_accessible() {
        let pane = dummy_pane(PaneId(5), "my pane");
        assert_eq!(pane.id, PaneId(5));
        assert_eq!(pane.title, "my pane");
        assert!(!pane.bell_active);
        assert!(pane.title_stack.is_empty());
        assert_eq!(pane.icon_name, "Freminal");
        assert_eq!(pane.view_state.scroll_offset, 0);
        assert!(!pane.echo_off.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn pane_view_state_is_independent() {
        let mut pane1 = dummy_pane(PaneId(0), "pane 1");
        let pane2 = dummy_pane(PaneId(1), "pane 2");

        pane1.view_state.scroll_offset = 42;
        assert_eq!(pane1.view_state.scroll_offset, 42);
        assert_eq!(pane2.view_state.scroll_offset, 0);
    }

    // ── spawn grid seeding ──────────────────────────────

    /// Build a pane through `from_channels` whose channels carry `spawn_grid`.
    fn pane_from_channels_with_spawn_grid(spawn_grid: (usize, usize)) -> Pane {
        pane_from_channels_with_spawn_size(spawn_grid, (0, 0)).0
    }

    /// Build a pane through `from_channels` whose channels carry `spawn_grid`
    /// and `spawn_cell_px`.
    fn pane_from_channels_with_spawn_size(
        spawn_grid: (usize, usize),
        spawn_cell_px: (usize, usize),
    ) -> (Pane, Receiver<InputEvent>) {
        let (input_tx, input_rx) = crossbeam_channel::unbounded::<InputEvent>();
        let (_window_cmd_tx, window_cmd_rx) = crossbeam_channel::unbounded();
        let (_clipboard_tx, clipboard_rx) = crossbeam_channel::bounded(1);
        let (_search_buffer_tx, search_buffer_rx) = crossbeam_channel::bounded::<SearchCorpus>(1);
        let (_pty_dead_tx, pty_dead_rx) = crossbeam_channel::bounded(1);
        let (_command_event_tx, command_event_rx) = crossbeam_channel::unbounded();

        let channels = crate::gui::pty::TabChannels {
            arc_swap: Arc::new(ArcSwap::from_pointee(TerminalSnapshot::empty())),
            input_tx,
            window_cmd_rx,
            clipboard_rx,
            search_buffer_rx,
            pty_dead_rx,
            command_event_rx,
            echo_off: Arc::new(AtomicBool::new(false)),
            window_cmd_budget: WindowCommandBudget::default(),
            visibility: PaneVisibilityHandle::default(),
            child_pid: None,
            history_seed: crate::gui::shell_history::new_seeded_history(),
            shell_program: None,
            spawn_grid,
            spawn_cell_px,
        };
        let window_post = Arc::new(Mutex::new(crate::gui::renderer::WindowPostRenderer::new()));
        let pane = Pane::from_channels(
            PaneId(0),
            channels,
            window_post,
            "p".to_owned(),
            PanePreset::default(),
        );
        (pane, input_rx)
    }

    /// The PTY and model start at the spawn grid, so a pane's last-sent size
    /// starts there too: a pane already at its real size sends no `Resize`.
    #[test]
    fn from_channels_starts_last_sent_size_at_the_spawn_grid() {
        let pane = pane_from_channels_with_spawn_grid((132, 43));
        assert_eq!(pane.view_state.last_sent_size, (132, 43));
    }

    /// A zero spawn grid means "nothing sent yet", the value that forces the
    /// first frame to send a `Resize`.
    #[test]
    fn from_channels_zero_spawn_grid_leaves_last_sent_size_unset() {
        let pane = pane_from_channels_with_spawn_grid((0, 0));
        assert_eq!(pane.view_state.last_sent_size, (0, 0));
    }

    /// The cell size the spawn was measured at is what the pane has last
    /// sent, so the first frame at that cell size sees no change.
    #[test]
    fn from_channels_starts_last_sent_cell_px_at_the_spawn_cell() {
        let (pane, _rx) = pane_from_channels_with_spawn_size((132, 43), (7, 15));
        assert_eq!(pane.view_state.last_sent_cell_px, (7, 15));
    }

    /// A freshly spawned pane whose grid and cell are what it was spawned at
    /// sends no `Resize` on its first frame.
    #[test]
    fn a_freshly_spawned_pane_at_its_spawn_grid_and_cell_sends_no_resize() {
        let (mut pane, rx) = pane_from_channels_with_spawn_size((132, 43), (7, 15));

        let change = pane.send_size_if_changed((132, 43), (7, 15));

        assert_eq!(change, PaneSizeChange::Unchanged);
        assert!(resizes(&rx).is_empty(), "no spurious first Resize");
    }

    /// The spawn seed does not hide a real change: a different cell size on
    /// the first frame is still sent.
    #[test]
    fn a_freshly_spawned_pane_is_sent_a_cell_size_that_differs_from_its_spawn_cell() {
        let (mut pane, rx) = pane_from_channels_with_spawn_size((132, 43), (7, 15));

        let change = pane.send_size_if_changed((132, 43), (8, 16));

        assert_eq!(change, PaneSizeChange::CellSizeOnly);
        assert_eq!(resizes(&rx), vec![(132, 43, 8, 16)]);
    }

    // ── reply handle liveness ───────────────────────────

    /// A `Pane` built by `from_channels` holds the only strong handles on its
    /// input channel (`input_tx` and `reply_tx`). Dropping the pane must
    /// therefore disconnect the channel and kill the `reply_tx` weak handles,
    /// so a notification thread can never keep the PTY thread's input channel
    /// alive after its pane is gone. The test keeps no clone of the sender.
    #[test]
    fn dropping_a_pane_releases_every_strong_input_sender() {
        use crossbeam_channel::RecvTimeoutError;
        use std::time::Duration;

        let (input_tx, input_rx) = crossbeam_channel::unbounded::<InputEvent>();
        let (_window_cmd_tx, window_cmd_rx) = crossbeam_channel::unbounded();
        let (_clipboard_tx, clipboard_rx) = crossbeam_channel::bounded(1);
        let (_search_buffer_tx, search_buffer_rx) = crossbeam_channel::bounded::<SearchCorpus>(1);
        let (_pty_dead_tx, pty_dead_rx) = crossbeam_channel::bounded(1);
        let (_command_event_tx, command_event_rx) = crossbeam_channel::unbounded();

        let channels = crate::gui::pty::TabChannels {
            arc_swap: Arc::new(ArcSwap::from_pointee(TerminalSnapshot::empty())),
            input_tx,
            window_cmd_rx,
            clipboard_rx,
            search_buffer_rx,
            pty_dead_rx,
            command_event_rx,
            echo_off: Arc::new(AtomicBool::new(false)),
            window_cmd_budget: WindowCommandBudget::default(),
            visibility: PaneVisibilityHandle::default(),
            child_pid: None,
            history_seed: crate::gui::shell_history::new_seeded_history(),
            shell_program: None,
            spawn_grid: (0, 0),
            spawn_cell_px: (0, 0),
        };
        let window_post = Arc::new(Mutex::new(crate::gui::renderer::WindowPostRenderer::new()));
        let pane = Pane::from_channels(
            PaneId(0),
            channels,
            window_post,
            "p".to_owned(),
            PanePreset::default(),
        );

        let weak = Arc::downgrade(&pane.reply_tx);
        assert!(weak.upgrade().is_some(), "handle is live while the pane is");

        drop(pane);

        assert!(
            matches!(
                input_rx.recv_timeout(Duration::from_millis(100)),
                Err(RecvTimeoutError::Disconnected)
            ),
            "a strong Sender<InputEvent> outlived the pane"
        );
        assert!(
            weak.upgrade().is_none(),
            "the reply handle must not outlive the pane"
        );
    }

    // ── recent_commands ring buffer ──────────────────────

    #[test]
    fn push_recent_command_below_cap_appends_in_order() {
        let mut pane = dummy_pane(PaneId(0), "p");
        for _ in 0..5 {
            pane.push_recent_command(CommandBlock::new_running(
                RowNumber::ZERO,
                None,
                MarkerKey::freminal(""),
            ));
        }
        assert_eq!(pane.recent_commands.len(), 5);
    }

    #[test]
    fn push_recent_command_enforces_cap_dropping_oldest() {
        let mut pane = dummy_pane(PaneId(0), "p");
        // Push CAP + 10 blocks; the first 10 must be evicted.
        let total = RECENT_COMMANDS_CAP + 10;
        let mut ids = Vec::with_capacity(total);
        for _ in 0..total {
            let block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal(""));
            ids.push(block.id);
            pane.push_recent_command(block);
        }

        assert_eq!(pane.recent_commands.len(), RECENT_COMMANDS_CAP);

        // The remaining blocks must be the last RECENT_COMMANDS_CAP pushed,
        // in insertion order.
        let expected_first = ids[total - RECENT_COMMANDS_CAP];
        let expected_last = ids[total - 1];
        assert_eq!(
            pane.recent_commands.front().unwrap().id,
            expected_first,
            "oldest retained entry should be ids[total - CAP]"
        );
        assert_eq!(
            pane.recent_commands.back().unwrap().id,
            expected_last,
            "newest entry should be the last pushed"
        );
    }

    #[test]
    fn push_recent_command_at_exact_cap_does_not_evict() {
        let mut pane = dummy_pane(PaneId(0), "p");
        for _ in 0..RECENT_COMMANDS_CAP {
            pane.push_recent_command(CommandBlock::new_running(
                RowNumber::ZERO,
                None,
                MarkerKey::freminal(""),
            ));
        }
        assert_eq!(pane.recent_commands.len(), RECENT_COMMANDS_CAP);
        // The next push must evict exactly one entry.
        pane.push_recent_command(CommandBlock::new_running(
            RowNumber::ZERO,
            None,
            MarkerKey::freminal(""),
        ));
        assert_eq!(pane.recent_commands.len(), RECENT_COMMANDS_CAP);
    }

    // ── PaneTree: single pane ────────────────────────────────────────

    #[test]
    fn tree_single_pane_count() {
        let tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        assert_eq!(tree.pane_count().unwrap(), 1);
    }

    #[test]
    fn tree_single_find() {
        let tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        assert!(tree.find(PaneId(0)).is_some());
        assert!(tree.find(PaneId(1)).is_none());
    }

    #[test]
    fn tree_single_find_mut() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let pane = tree.find_mut(PaneId(0)).unwrap();
        pane.title = "modified".to_owned();
        assert_eq!(tree.find(PaneId(0)).unwrap().title, "modified");
    }

    #[test]
    fn tree_single_layout() {
        let tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let rect = Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0));
        let layout = tree.layout(rect).unwrap();
        assert_eq!(layout.len(), 1);
        assert_eq!(layout[0].0, PaneId(0));
        assert_eq!(layout[0].1, rect);
    }

    #[test]
    fn tree_single_iter_panes() {
        let tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let panes = tree.iter_panes().unwrap();
        assert_eq!(panes.len(), 1);
        assert_eq!(panes[0].id, PaneId(0));
    }

    #[test]
    fn tree_single_cannot_close() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let err = tree.close(PaneId(0)).unwrap_err();
        assert!(matches!(err, PaneError::CannotCloseLastPane));
    }

    #[test]
    fn tree_single_close_not_found() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let err = tree.close(PaneId(99)).unwrap_err();
        assert!(matches!(err, PaneError::NotFound(_)));
    }

    // ── PaneTree: split ──────────────────────────────────────────────

    #[test]
    fn tree_split_horizontal() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        let new_id = tree
            .split(
                PaneId(0),
                SplitDirection::Horizontal,
                &mut id_gen,
                make_dummy,
            )
            .unwrap();
        assert_eq!(new_id, PaneId(1));
        assert_eq!(tree.pane_count().unwrap(), 2);
        assert!(tree.find(PaneId(0)).is_some());
        assert!(tree.find(PaneId(1)).is_some());
    }

    #[test]
    fn tree_split_vertical() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        let new_id = tree
            .split(PaneId(0), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();
        assert_eq!(new_id, PaneId(1));
        assert_eq!(tree.pane_count().unwrap(), 2);
    }

    #[test]
    fn tree_split_not_found() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        let err = tree
            .split(
                PaneId(99),
                SplitDirection::Horizontal,
                &mut id_gen,
                make_dummy,
            )
            .unwrap_err();
        assert!(matches!(err, PaneError::NotFound(_)));
        // Tree unchanged
        assert_eq!(tree.pane_count().unwrap(), 1);
    }

    #[test]
    fn tree_split_layout_horizontal() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();

        let rect = Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0));
        let layout = tree.layout(rect).unwrap();
        assert_eq!(layout.len(), 2);

        // First pane gets left half
        assert_eq!(layout[0].0, PaneId(0));
        let left = layout[0].1;
        assert!((left.width() - 400.0).abs() < 0.01);
        assert!((left.height() - 600.0).abs() < 0.01);

        // Second pane gets right half
        assert_eq!(layout[1].0, PaneId(1));
        let right = layout[1].1;
        assert!((right.width() - 400.0).abs() < 0.01);
        assert!((right.min.x - 400.0).abs() < 0.01);
    }

    #[test]
    fn tree_split_layout_vertical() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);
        tree.split(PaneId(0), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();

        let rect = Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0));
        let layout = tree.layout(rect).unwrap();
        assert_eq!(layout.len(), 2);

        // First pane gets top half
        let top = layout[0].1;
        assert!((top.height() - 300.0).abs() < 0.01);

        // Second pane gets bottom half
        let bottom = layout[1].1;
        assert!((bottom.height() - 300.0).abs() < 0.01);
        assert!((bottom.min.y - 300.0).abs() < 0.01);
    }

    // ── PaneTree: nested splits ──────────────────────────────────────

    #[test]
    fn tree_nested_split() {
        // Start with one pane, split horizontally, then split the left pane vertically
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        // Split root horizontally: [0 | 1]
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();

        // Split pane 0 vertically: [0/2 | 1]
        tree.split(PaneId(0), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();

        assert_eq!(tree.pane_count().unwrap(), 3);
        assert!(tree.find(PaneId(0)).is_some());
        assert!(tree.find(PaneId(1)).is_some());
        assert!(tree.find(PaneId(2)).is_some());
    }

    #[test]
    fn tree_nested_layout() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        // [0 | 1] horizontally
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        // [0/2 | 1] — split left pane vertically
        tree.split(PaneId(0), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();

        let rect = Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0));
        let layout = tree.layout(rect).unwrap();
        assert_eq!(layout.len(), 3);

        // Pane 0: top-left quarter
        assert_eq!(layout[0].0, PaneId(0));
        assert!((layout[0].1.width() - 400.0).abs() < 0.01);
        assert!((layout[0].1.height() - 300.0).abs() < 0.01);

        // Pane 2: bottom-left quarter
        assert_eq!(layout[1].0, PaneId(2));
        assert!((layout[1].1.min.y - 300.0).abs() < 0.01);

        // Pane 1: right half
        assert_eq!(layout[2].0, PaneId(1));
        assert!((layout[2].1.width() - 400.0).abs() < 0.01);
        assert!((layout[2].1.height() - 600.0).abs() < 0.01);
    }

    #[test]
    fn try_for_each_layout_visits_what_layout_returns_and_stops_at_a_break() {
        let mut tree = PaneTree::new(make_dummy(PaneId(0)));
        let mut id_gen = PaneIdGenerator::new(1);
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        tree.split(PaneId(0), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();
        tree.resize_split(PaneId(0), SplitDirection::Horizontal, 0.1)
            .unwrap();
        let rect = Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0));

        let mut visited = Vec::new();
        let flow = tree
            .try_for_each_layout(rect, |pane, pane_rect| {
                visited.push((pane.id, pane_rect));
                ControlFlow::<()>::Continue(())
            })
            .unwrap();
        assert_eq!(flow, ControlFlow::Continue(()));
        assert_eq!(visited, tree.layout(rect).unwrap());

        let mut seen = 0;
        let flow = tree
            .try_for_each_layout(rect, |pane, _| {
                seen += 1;
                if seen == 2 {
                    ControlFlow::Break(pane.id)
                } else {
                    ControlFlow::Continue(())
                }
            })
            .unwrap();
        assert_eq!(flow, ControlFlow::Break(PaneId(2)));
        assert_eq!(seen, 2, "the third pane was not visited");
    }

    #[test]
    fn try_for_each_pane_visits_what_iter_panes_returns_and_stops_at_a_break() {
        let mut tree = PaneTree::new(make_dummy(PaneId(0)));
        let mut id_gen = PaneIdGenerator::new(1);
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        tree.split(PaneId(0), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();

        let mut visited = Vec::new();
        let flow = tree
            .try_for_each_pane(|pane| {
                visited.push(pane.id);
                ControlFlow::<()>::Continue(())
            })
            .unwrap();
        assert_eq!(flow, ControlFlow::Continue(()));
        let listed: Vec<PaneId> = tree.iter_panes().unwrap().iter().map(|p| p.id).collect();
        assert_eq!(visited, listed);
        assert_eq!(visited.len(), 3);

        let mut seen = 0;
        let flow = tree
            .try_for_each_pane(|pane| {
                seen += 1;
                if seen == 2 {
                    ControlFlow::Break(pane.id)
                } else {
                    ControlFlow::Continue(())
                }
            })
            .unwrap();
        assert_eq!(flow, ControlFlow::Break(listed[1]));
        assert_eq!(seen, 2, "the third pane was not visited");
    }

    #[test]
    fn try_for_each_pane_mut_visits_in_tree_order_and_stops_at_a_break() {
        let mut tree = PaneTree::new(make_dummy(PaneId(0)));
        let mut id_gen = PaneIdGenerator::new(1);
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        tree.split(PaneId(0), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();
        let listed: Vec<PaneId> = tree.iter_panes().unwrap().iter().map(|p| p.id).collect();

        let mut visited = Vec::new();
        let flow = tree
            .try_for_each_pane_mut(|pane| {
                visited.push(pane.id);
                ControlFlow::<()>::Continue(())
            })
            .unwrap();
        assert_eq!(flow, ControlFlow::Continue(()));
        assert_eq!(visited, listed);

        let mut seen = 0;
        let flow = tree
            .try_for_each_pane_mut(|pane| {
                seen += 1;
                if seen == 2 {
                    ControlFlow::Break(pane.id)
                } else {
                    ControlFlow::Continue(())
                }
            })
            .unwrap();
        assert_eq!(flow, ControlFlow::Break(listed[1]));
        assert_eq!(seen, 2, "the third pane was not visited");
    }

    #[test]
    fn tree_deep_nesting() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        // Chain of horizontal splits: split pane 0 four times
        for _ in 0..4 {
            let last_id = PaneId(id_gen.next - 1);
            // Split the newest pane each time
            let target = if id_gen.next == 1 { PaneId(0) } else { last_id };
            tree.split(target, SplitDirection::Horizontal, &mut id_gen, make_dummy)
                .unwrap();
        }

        assert_eq!(tree.pane_count().unwrap(), 5);
        for i in 0..5 {
            assert!(tree.find(PaneId(i)).is_some(), "pane {i} should exist");
        }
    }

    // ── PaneTree: close ──────────────────────────────────────────────

    #[test]
    fn tree_close_second_pane() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        assert_eq!(tree.pane_count().unwrap(), 2);

        let result = tree.close(PaneId(1)).unwrap();
        assert_eq!(result.closed_pane.id, PaneId(1));
        assert_eq!(tree.pane_count().unwrap(), 1);
        assert!(tree.find(PaneId(0)).is_some());
        assert!(tree.find(PaneId(1)).is_none());
    }

    #[test]
    fn tree_close_first_pane() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();

        let result = tree.close(PaneId(0)).unwrap();
        assert_eq!(result.closed_pane.id, PaneId(0));
        assert_eq!(tree.pane_count().unwrap(), 1);
        assert!(tree.find(PaneId(1)).is_some());
    }

    #[test]
    fn tree_close_in_nested_tree() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        // [0 | 1]
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        // [0/2 | 1]
        tree.split(PaneId(0), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();
        assert_eq!(tree.pane_count().unwrap(), 3);

        // Close pane 0 — should collapse the vertical split, leaving [2 | 1]
        let result = tree.close(PaneId(0)).unwrap();
        assert_eq!(result.closed_pane.id, PaneId(0));
        assert_eq!(tree.pane_count().unwrap(), 2);
        assert!(tree.find(PaneId(1)).is_some());
        assert!(tree.find(PaneId(2)).is_some());
    }

    #[test]
    fn tree_close_deep_nested() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        // Build: [0 | 1], then [0 | 1/2], then [0 | 1/2/3]
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        tree.split(PaneId(1), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();
        tree.split(
            PaneId(2),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        assert_eq!(tree.pane_count().unwrap(), 4);

        // Close pane 2 (deeply nested)
        let result = tree.close(PaneId(2)).unwrap();
        assert_eq!(result.closed_pane.id, PaneId(2));
        assert_eq!(tree.pane_count().unwrap(), 3);
        // Remaining: 0, 1, 3
        assert!(tree.find(PaneId(0)).is_some());
        assert!(tree.find(PaneId(1)).is_some());
        assert!(tree.find(PaneId(3)).is_some());
    }

    #[test]
    fn tree_close_not_found() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();

        let err = tree.close(PaneId(99)).unwrap_err();
        assert!(matches!(err, PaneError::NotFound(_)));
    }

    // ── PaneTree: resize ─────────────────────────────────────────────

    #[test]
    fn tree_resize_horizontal_split() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();

        // Resize: increase first pane's share
        tree.resize_split(PaneId(0), SplitDirection::Horizontal, 0.1)
            .unwrap();

        let rect = Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0));
        let layout = tree.layout(rect).unwrap();
        // First pane should now be 60% wide (0.5 + 0.1 = 0.6)
        let first_width = layout[0].1.width();
        assert!(
            (first_width - 480.0).abs() < 0.01,
            "expected 480, got {first_width}"
        );
    }

    #[test]
    fn tree_resize_clamped_min() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();

        // Try to shrink way below minimum
        tree.resize_split(PaneId(0), SplitDirection::Horizontal, -0.9)
            .unwrap();

        let rect = Rect::from_min_max(point(0.0, 0.0), point(1000.0, 600.0));
        let layout = tree.layout(rect).unwrap();
        // Clamped to MIN_SPLIT_RATIO (0.1)
        let first_width = layout[0].1.width();
        assert!(
            (first_width - 100.0).abs() < 0.01,
            "expected 100 (10%), got {first_width}"
        );
    }

    #[test]
    fn tree_resize_clamped_max() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();

        // Try to grow way above maximum
        tree.resize_split(PaneId(0), SplitDirection::Horizontal, 0.9)
            .unwrap();

        let rect = Rect::from_min_max(point(0.0, 0.0), point(1000.0, 600.0));
        let layout = tree.layout(rect).unwrap();
        // Clamped to MAX_SPLIT_RATIO (0.9)
        let first_width = layout[0].1.width();
        assert!(
            (first_width - 900.0).abs() < 0.01,
            "expected 900 (90%), got {first_width}"
        );
    }

    #[test]
    fn tree_resize_wrong_direction() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);
        // Split horizontally
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();

        // Try to resize in vertical direction — no matching split
        let err = tree
            .resize_split(PaneId(0), SplitDirection::Vertical, 0.1)
            .unwrap_err();
        assert!(matches!(err, PaneError::NoSplitInDirection { .. }));
    }

    #[test]
    fn tree_resize_not_found() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let err = tree
            .resize_split(PaneId(99), SplitDirection::Horizontal, 0.1)
            .unwrap_err();
        assert!(matches!(err, PaneError::NotFound(_)));
    }

    #[test]
    fn tree_resize_nearest_ancestor() {
        // Outer horizontal split, inner vertical split.
        // Resizing in horizontal direction from an inner pane should hit the outer split.
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        // [0 | 1] horizontal
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        // [0/2 | 1] vertical split inside left
        tree.split(PaneId(0), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();

        // Resize pane 2 in horizontal direction — should find the outer horizontal split
        tree.resize_split(PaneId(2), SplitDirection::Horizontal, 0.1)
            .unwrap();

        let rect = Rect::from_min_max(point(0.0, 0.0), point(1000.0, 600.0));
        let layout = tree.layout(rect).unwrap();

        // The outer horizontal split should now be at 0.6 ratio
        // Pane 0 and 2 share the left side, which should be 600px wide
        // Pane 0 is in the top-left
        let pane0_width = layout[0].1.width();
        assert!(
            (pane0_width - 600.0).abs() < 0.01,
            "expected ~600, got {pane0_width}"
        );
    }

    // ── PaneTree: resize_identified_split ────────────────────────────

    /// A tree built by splitting pane 0 and then each `(target, direction)`
    /// in turn; the new panes are numbered 1, 2, 3 in that order.
    fn tree_of(splits: &[(u64, SplitDirection)]) -> PaneTree {
        let mut tree = PaneTree::new(make_dummy(PaneId(0)));
        let mut id_gen = PaneIdGenerator::new(1);
        for &(target, direction) in splits {
            tree.split(PaneId(target), direction, &mut id_gen, make_dummy)
                .unwrap();
        }
        tree
    }

    /// Every split ratio, in the order `split_borders` lists the dividers.
    fn ratios(tree: &PaneTree) -> Vec<f32> {
        fn walk(node: &PaneNode, out: &mut Vec<f32>) {
            if let PaneNode::Split {
                ratio,
                first,
                second,
                ..
            } = node
            {
                out.push(*ratio);
                walk(first, out);
                walk(second, out);
            }
        }
        let mut out = Vec::new();
        walk(tree.root().unwrap(), &mut out);
        out
    }

    fn assert_ratios(tree: &PaneTree, expected: &[f32]) {
        let actual = ratios(tree);
        assert_eq!(actual.len(), expected.len(), "{actual:?}");
        for (got, want) in actual.iter().zip(expected) {
            assert!((got - want).abs() < 1e-5, "{actual:?} != {expected:?}");
        }
    }

    fn border_rect() -> Rect {
        Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0))
    }

    /// Where the divider line is along the axis it is dragged on.
    fn line_position(border: &SplitBorder) -> f32 {
        match border.direction {
            SplitDirection::Horizontal => border.rect.center().x,
            SplitDirection::Vertical => border.rect.center().y,
        }
    }

    /// Drag each divider of the tree built by `splits` on its own, and check
    /// that the dragged one moved by the distance asked and that no other
    /// split's ratio changed.
    fn assert_each_divider_resizes_its_own_split(splits: &[(u64, SplitDirection)]) {
        let count = splits.len();
        for index in 0..count {
            let mut tree = tree_of(splits);
            let before = tree.split_borders(border_rect(), PaneId(0)).unwrap();
            assert_eq!(before.len(), count);
            let border = &before[index];

            tree.resize_identified_split(border.split, border.direction, 0.1)
                .unwrap();

            let mut expected = vec![0.5; count];
            expected[index] = 0.6;
            assert_ratios(&tree, &expected);
            let after = tree.split_borders(border_rect(), PaneId(0)).unwrap();
            let moved = line_position(&after[index]) - line_position(border);
            let wanted = 0.1 * border.parent_extent;
            assert!(
                (moved - wanted).abs() < 0.01,
                "divider {index} of {splits:?} moved {moved}, not {wanted}"
            );
        }
    }

    #[test]
    fn nested_horizontal_dividers_each_resize_their_own_split() {
        // H(H(A, B), C)
        assert_each_divider_resizes_its_own_split(&[
            (0, SplitDirection::Horizontal),
            (0, SplitDirection::Horizontal),
        ]);
    }

    #[test]
    fn nested_vertical_dividers_each_resize_their_own_split() {
        // V(V(A, B), C)
        assert_each_divider_resizes_its_own_split(&[
            (0, SplitDirection::Vertical),
            (0, SplitDirection::Vertical),
        ]);
    }

    #[test]
    fn dividers_of_a_mixed_tree_each_resize_their_own_split() {
        // H(V(H(A, B), C), D): the outer and innermost dividers share an axis.
        assert_each_divider_resizes_its_own_split(&[
            (0, SplitDirection::Horizontal),
            (0, SplitDirection::Vertical),
            (0, SplitDirection::Horizontal),
        ]);
    }

    #[test]
    fn every_divider_of_four_panes_resizes_its_own_split() {
        for splits in [
            // H(H(H(A, B), C), D)
            [
                (0, SplitDirection::Horizontal),
                (0, SplitDirection::Horizontal),
                (0, SplitDirection::Horizontal),
            ],
            // V(V(A, B), V(C, D))
            [
                (0, SplitDirection::Vertical),
                (0, SplitDirection::Vertical),
                (1, SplitDirection::Vertical),
            ],
            // H(V(A, B), V(C, D))
            [
                (0, SplitDirection::Horizontal),
                (0, SplitDirection::Vertical),
                (1, SplitDirection::Vertical),
            ],
            // H(A, H(B, H(C, D)))
            [
                (0, SplitDirection::Horizontal),
                (1, SplitDirection::Horizontal),
                (2, SplitDirection::Horizontal),
            ],
        ] {
            assert_each_divider_resizes_its_own_split(&splits);
        }
    }

    #[test]
    fn resizing_an_identified_split_that_cannot_be_found_changes_nothing() {
        // H(H(0, 2), 1)
        let mut tree = tree_of(&[
            (0, SplitDirection::Horizontal),
            (0, SplitDirection::Horizontal),
        ]);
        let split = |first, second| SplitId {
            first: PaneId(first),
            second: PaneId(second),
        };

        for missing in [split(99, 1), split(0, 99)] {
            let err = tree
                .resize_identified_split(missing, SplitDirection::Horizontal, 0.1)
                .unwrap_err();
            assert!(
                matches!(err, PaneError::NotFound(PaneId(99))),
                "{missing:?}: {err:?}"
            );
        }
        for (named, direction) in [
            (split(0, 0), SplitDirection::Horizontal),
            (split(0, 1), SplitDirection::Vertical),
        ] {
            let err = tree
                .resize_identified_split(named, direction, 0.1)
                .unwrap_err();
            assert!(
                matches!(err, PaneError::NoSplitInDirection { .. }),
                "{named:?}: {err:?}"
            );
        }
        assert_ratios(&tree, &[0.5, 0.5]);
    }

    #[test]
    fn a_split_on_the_other_axis_is_not_resized_in_place_of_an_outer_one() {
        // H(V(0, 2), 1): the split holding 0 and 2 is vertical. Asking for a
        // horizontal resize of it must not fall through to the outer split.
        let mut tree = tree_of(&[
            (0, SplitDirection::Horizontal),
            (0, SplitDirection::Vertical),
        ]);
        let inner = SplitId {
            first: PaneId(0),
            second: PaneId(2),
        };
        let err = tree
            .resize_identified_split(inner, SplitDirection::Horizontal, 0.1)
            .unwrap_err();
        assert!(
            matches!(err, PaneError::NoSplitInDirection { .. }),
            "{err:?}"
        );
        assert_ratios(&tree, &[0.5, 0.5]);
    }

    #[test]
    fn resizing_an_identified_split_clamps_at_both_ends() {
        let mut tree = tree_of(&[
            (0, SplitDirection::Horizontal),
            (0, SplitDirection::Horizontal),
        ]);
        let outer = tree.split_borders(border_rect(), PaneId(0)).unwrap()[0].split;

        tree.resize_identified_split(outer, SplitDirection::Horizontal, 5.0)
            .unwrap();
        assert_ratios(&tree, &[MAX_SPLIT_RATIO, 0.5]);
        tree.resize_identified_split(outer, SplitDirection::Horizontal, -5.0)
            .unwrap();
        assert_ratios(&tree, &[MIN_SPLIT_RATIO, 0.5]);
    }

    // ── PaneTree: iter_panes_mut ─────────────────────────────────────

    #[test]
    fn tree_iter_panes_mut_modifies_all() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();

        for pane in tree.iter_panes_mut().unwrap() {
            pane.bell_active = true;
        }

        for pane in tree.iter_panes().unwrap() {
            assert!(pane.bell_active, "pane {} should have bell_active", pane.id);
        }
    }

    // ── PaneTree: debug ──────────────────────────────────────────────

    #[test]
    fn tree_debug_single() {
        let tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let debug = format!("{tree:?}");
        assert!(debug.contains("PaneTree"));
        assert!(debug.contains("Leaf"));
    }

    #[test]
    fn tree_debug_split() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        let debug = format!("{tree:?}");
        assert!(debug.contains("Split"));
        assert!(debug.contains("Horizontal"));
    }

    // ── PaneTree: unbalanced tree ────────────────────────────────────

    #[test]
    fn tree_unbalanced_right_chain() {
        // All splits go to the right: root -> [0 | [1 | [2 | 3]]]
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        tree.split(
            PaneId(1),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        tree.split(
            PaneId(2),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();

        assert_eq!(tree.pane_count().unwrap(), 4);

        // Close middle pane
        tree.close(PaneId(2)).unwrap();
        assert_eq!(tree.pane_count().unwrap(), 3);
        assert!(tree.find(PaneId(0)).is_some());
        assert!(tree.find(PaneId(1)).is_some());
        assert!(tree.find(PaneId(3)).is_some());
    }

    #[test]
    fn tree_split_then_close_all_but_one() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        // Create 4 panes
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        tree.split(PaneId(0), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();
        tree.split(PaneId(1), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();
        assert_eq!(tree.pane_count().unwrap(), 4);

        // Close all but pane 0
        tree.close(PaneId(1)).unwrap();
        tree.close(PaneId(2)).unwrap();
        tree.close(PaneId(3)).unwrap();
        assert_eq!(tree.pane_count().unwrap(), 1);
        assert!(tree.find(PaneId(0)).is_some());

        // Verify can't close last one
        assert!(matches!(
            tree.close(PaneId(0)).unwrap_err(),
            PaneError::CannotCloseLastPane
        ));
    }

    // ── split_borders ────────────────────────────────────────────────

    #[test]
    fn split_borders_single_pane_returns_empty() {
        let tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let rect = Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0));
        let borders = tree.split_borders(rect, PaneId(0)).unwrap();
        assert!(borders.is_empty());
    }

    #[test]
    fn split_borders_single_horizontal_split() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();

        let rect = Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0));

        // Active pane in first child (left).
        let borders = tree.split_borders(rect, PaneId(0)).unwrap();
        assert_eq!(borders.len(), 1);
        let border = &borders[0];
        assert_eq!(border.direction, SplitDirection::Horizontal);
        assert_eq!(
            border.split,
            SplitId {
                first: PaneId(0),
                second: PaneId(1),
            }
        );
        assert_eq!(border.active_subtree, ActiveSubtree::First);

        // The split should be at x=400 (50% of 800) ± 0.5
        let center_x = border.rect.center().x;
        assert!((center_x - 400.0).abs() < 1.0, "center_x = {center_x}");
        // Vertical extent should span full height
        assert!((border.rect.min.y - 0.0).abs() < 0.01);
        assert!((border.rect.max.y - 600.0).abs() < 0.01);

        // Active pane in second child (right).
        let borders = tree.split_borders(rect, PaneId(1)).unwrap();
        assert_eq!(borders[0].active_subtree, ActiveSubtree::Second);

        // Active pane not in either subtree.
        let borders = tree.split_borders(rect, PaneId(99)).unwrap();
        assert_eq!(borders[0].active_subtree, ActiveSubtree::Neither);
    }

    #[test]
    fn split_borders_single_vertical_split() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        tree.split(PaneId(0), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();

        let rect = Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0));
        let borders = tree.split_borders(rect, PaneId(0)).unwrap();

        assert_eq!(borders.len(), 1);
        let border = &borders[0];
        assert_eq!(border.direction, SplitDirection::Vertical);
        assert_eq!(border.active_subtree, ActiveSubtree::First);

        // The split should be at y=300 (50% of 600) ± 0.5
        let center_y = border.rect.center().y;
        assert!((center_y - 300.0).abs() < 1.0, "center_y = {center_y}");
        // Horizontal extent should span full width
        assert!((border.rect.min.x - 0.0).abs() < 0.01);
        assert!((border.rect.max.x - 800.0).abs() < 0.01);
    }

    #[test]
    fn split_borders_nested_tree_returns_all_borders() {
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        // [0 | 1]
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        // [0 / 2 | 1]  (vertical split within left pane)
        tree.split(PaneId(0), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();

        let rect = Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0));

        // Active pane 0: in first child of outer H-split AND first child of inner V-split.
        let borders = tree.split_borders(rect, PaneId(0)).unwrap();
        assert_eq!(borders.len(), 2);

        // One horizontal, one vertical
        let h_count = borders
            .iter()
            .filter(|b| b.direction == SplitDirection::Horizontal)
            .count();
        let v_count = borders
            .iter()
            .filter(|b| b.direction == SplitDirection::Vertical)
            .count();
        assert_eq!(h_count, 1);
        assert_eq!(v_count, 1);

        // The outer horizontal border: active pane 0 is in the first (left) subtree.
        let h_border = borders
            .iter()
            .find(|b| b.direction == SplitDirection::Horizontal)
            .unwrap();
        assert_eq!(h_border.active_subtree, ActiveSubtree::First);

        // The inner vertical border: active pane 0 is in the first (top) subtree.
        let v_border = borders
            .iter()
            .find(|b| b.direction == SplitDirection::Vertical)
            .unwrap();
        assert_eq!(v_border.active_subtree, ActiveSubtree::First);

        // Active pane 1: in second child of outer H-split, not in inner V-split.
        let borders = tree.split_borders(rect, PaneId(1)).unwrap();
        let h_border = borders
            .iter()
            .find(|b| b.direction == SplitDirection::Horizontal)
            .unwrap();
        assert_eq!(h_border.active_subtree, ActiveSubtree::Second);
        let v_border = borders
            .iter()
            .find(|b| b.direction == SplitDirection::Vertical)
            .unwrap();
        assert_eq!(v_border.active_subtree, ActiveSubtree::Neither);

        // Active pane 2: in first child of outer H-split, second child of inner V-split.
        let borders = tree.split_borders(rect, PaneId(2)).unwrap();
        let h_border = borders
            .iter()
            .find(|b| b.direction == SplitDirection::Horizontal)
            .unwrap();
        assert_eq!(h_border.active_subtree, ActiveSubtree::First);
        let v_border = borders
            .iter()
            .find(|b| b.direction == SplitDirection::Vertical)
            .unwrap();
        assert_eq!(v_border.active_subtree, ActiveSubtree::Second);
    }

    #[test]
    fn split_borders_active_subtree_pins_first_second_and_neither() {
        // Pins `ActiveSubtree`'s three-way classification in
        // one place, isolated from the geometry/direction assertions that
        // `split_borders_nested_tree_returns_all_borders` already covers.
        //
        //       root (H split: A | B)
        //      /                    \
        //   A (V split: A1 / A2)     B
        //
        // For the inner V-split (dividing A into A1/A2):
        //   - A1 active  -> First  (active pane in the split's first subtree)
        //   - A2 active  -> Second (active pane in the split's second subtree)
        //   - B active   -> Neither, because B is a *sibling* of A, not
        //     because the pane is missing (the nonexistent-pane case for
        //     `Neither` is already covered by
        //     `split_borders_single_horizontal_split`).
        let mut tree = PaneTree::new(dummy_pane(PaneId(0), "root"));
        let mut id_gen = PaneIdGenerator::new(1);

        // Split root into A (PaneId(0)) | B (PaneId(1)).
        tree.split(
            PaneId(0),
            SplitDirection::Horizontal,
            &mut id_gen,
            make_dummy,
        )
        .unwrap();
        // Split A into A1 (PaneId(0)) / A2 (PaneId(2)).
        tree.split(PaneId(0), SplitDirection::Vertical, &mut id_gen, make_dummy)
            .unwrap();

        let rect = Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0));

        let inner_v_border = |active: PaneId| {
            tree.split_borders(rect, active)
                .unwrap()
                .into_iter()
                .find(|b| b.direction == SplitDirection::Vertical)
                .unwrap()
        };

        assert_eq!(
            inner_v_border(PaneId(0)).active_subtree,
            ActiveSubtree::First
        );
        assert_eq!(
            inner_v_border(PaneId(2)).active_subtree,
            ActiveSubtree::Second
        );
        assert_eq!(
            inner_v_border(PaneId(1)).active_subtree,
            ActiveSubtree::Neither
        );
    }

    // ── active_highlight_segment ──────────────────────────
    //
    // The 3-pane example from the plan:
    //   |----------------|
    //   | Pane 1         |   (top, full width)
    //   |----------------|   <- horizontal divider H at y=300
    //   | Pane 2 | Pane 3|   (bottom, split by vertical divider V at x=400)
    //   |----------------|
    //
    // Window 800x600, top/bottom split at y=300, bottom split at x=400.
    //   Pane 1 rect: (0,0)-(800,300)
    //   Pane 2 rect: (0,300)-(400,600)
    //   Pane 3 rect: (400,300)-(800,600)
    //   H divider rect: (0,299.5)-(800,300.5)  direction Vertical
    //   V divider rect: (399.5,300)-(400.5,600) direction Horizontal

    fn h_divider() -> SplitBorder {
        SplitBorder {
            direction: SplitDirection::Vertical,
            split: SplitId {
                first: PaneId(1),
                second: PaneId(2),
            },
            rect: Rect::from_min_max(point(0.0, 299.5), point(800.0, 300.5)),
            parent_extent: 600.0,
            active_subtree: ActiveSubtree::Neither,
        }
    }

    fn v_divider() -> SplitBorder {
        SplitBorder {
            direction: SplitDirection::Horizontal,
            split: SplitId {
                first: PaneId(2),
                second: PaneId(3),
            },
            rect: Rect::from_min_max(point(399.5, 300.0), point(400.5, 600.0)),
            parent_extent: 800.0,
            active_subtree: ActiveSubtree::Neither,
        }
    }

    const PANE1: fn() -> Rect = || Rect::from_min_max(point(0.0, 0.0), point(800.0, 300.0));
    const PANE2: fn() -> Rect = || Rect::from_min_max(point(0.0, 300.0), point(400.0, 600.0));
    const PANE3: fn() -> Rect = || Rect::from_min_max(point(400.0, 300.0), point(800.0, 600.0));

    #[test]
    fn highlight_pane1_full_horizontal_divider() {
        // Focusing Pane 1: full horizontal divider (its bottom edge, full
        // width). The vertical divider does not border P1.
        let seg = active_highlight_segment(&h_divider(), PANE1(), 1.0).unwrap();
        assert!((seg.min.x - 0.0).abs() < 0.01);
        assert!((seg.max.x - 800.0).abs() < 0.01, "full width expected");

        assert!(
            active_highlight_segment(&v_divider(), PANE1(), 1.0).is_none(),
            "V divider must not be highlighted for Pane 1"
        );
    }

    #[test]
    fn highlight_pane2_left_segment_and_full_vertical() {
        // Focusing Pane 2 (bottom-left): the horizontal divider only borders
        // its top-left, so the highlighted segment is the left portion; the
        // vertical divider is its full right edge.
        let h = active_highlight_segment(&h_divider(), PANE2(), 1.0).unwrap();
        assert!((h.min.x - 0.0).abs() < 0.01);
        assert!((h.max.x - 400.0).abs() < 0.01, "left segment expected");

        let v = active_highlight_segment(&v_divider(), PANE2(), 1.0).unwrap();
        assert!((v.min.y - 300.0).abs() < 0.01);
        assert!((v.max.y - 600.0).abs() < 0.01, "full height expected");
    }

    #[test]
    fn highlight_pane3_right_segment_and_full_vertical() {
        // Focusing Pane 3 (bottom-right): right portion of the horizontal
        // divider + the full vertical divider (its left edge).
        let h = active_highlight_segment(&h_divider(), PANE3(), 1.0).unwrap();
        assert!((h.min.x - 400.0).abs() < 0.01, "right segment expected");
        assert!((h.max.x - 800.0).abs() < 0.01);

        let v = active_highlight_segment(&v_divider(), PANE3(), 1.0).unwrap();
        assert!((v.min.y - 300.0).abs() < 0.01);
        assert!((v.max.y - 600.0).abs() < 0.01, "full height expected");
    }

    #[test]
    fn highlight_returns_none_when_divider_does_not_touch_pane() {
        let detached = Rect::from_min_max(point(10.0, 10.0), point(100.0, 100.0));
        assert!(active_highlight_segment(&h_divider(), detached, 1.0).is_none());
        assert!(active_highlight_segment(&v_divider(), detached, 1.0).is_none());
    }

    // ── Three stacked full-width panes (the user's worked example) ───
    //
    // Window 800x600, two horizontal dividers at y=200 and y=400:
    //   Top:    (0,0)-(800,200)
    //   Middle: (0,200)-(800,400)
    //   Bottom: (0,400)-(800,600)
    //   Upper divider: (0,199.5)-(800,200.5), direction Vertical
    //   Lower divider: (0,399.5)-(800,400.5), direction Vertical
    //
    // Expectation: top active -> only its bottom edge (upper divider);
    // middle active -> both edges (upper AND lower divider); bottom active ->
    // only its top edge (lower divider).

    fn three_stacked() -> (SplitBorder, SplitBorder, Rect, Rect, Rect) {
        let upper = SplitBorder {
            direction: SplitDirection::Vertical,
            split: SplitId {
                first: PaneId(0),
                second: PaneId(1),
            },
            rect: Rect::from_min_max(point(0.0, 199.5), point(800.0, 200.5)),
            parent_extent: 600.0,
            active_subtree: ActiveSubtree::Neither,
        };
        let lower = SplitBorder {
            direction: SplitDirection::Vertical,
            split: SplitId {
                first: PaneId(1),
                second: PaneId(2),
            },
            rect: Rect::from_min_max(point(0.0, 399.5), point(800.0, 400.5)),
            parent_extent: 600.0,
            active_subtree: ActiveSubtree::Neither,
        };
        let top = Rect::from_min_max(point(0.0, 0.0), point(800.0, 200.0));
        let middle = Rect::from_min_max(point(0.0, 200.0), point(800.0, 400.0));
        let bottom = Rect::from_min_max(point(0.0, 400.0), point(800.0, 600.0));
        (upper, lower, top, middle, bottom)
    }

    #[test]
    fn three_stacked_top_active_lights_only_bottom_edge() {
        let (upper, lower, top, _m, _b) = three_stacked();
        assert!(
            active_highlight_segment(&upper, top, 1.0).is_some(),
            "top pane's bottom edge (upper divider) must light"
        );
        assert!(
            active_highlight_segment(&lower, top, 1.0).is_none(),
            "top pane does not border the lower divider"
        );
    }

    #[test]
    fn three_stacked_middle_active_lights_both_edges() {
        let (upper, lower, _t, middle, _b) = three_stacked();
        assert!(
            active_highlight_segment(&upper, middle, 1.0).is_some(),
            "middle pane's top edge (upper divider) must light"
        );
        assert!(
            active_highlight_segment(&lower, middle, 1.0).is_some(),
            "middle pane's bottom edge (lower divider) must light"
        );
    }

    #[test]
    fn three_stacked_bottom_active_lights_only_top_edge() {
        let (upper, lower, _t, _m, bottom) = three_stacked();
        assert!(
            active_highlight_segment(&upper, bottom, 1.0).is_none(),
            "bottom pane does not border the upper divider"
        );
        assert!(
            active_highlight_segment(&lower, bottom, 1.0).is_some(),
            "bottom pane's top edge (lower divider) must light"
        );
    }
}
