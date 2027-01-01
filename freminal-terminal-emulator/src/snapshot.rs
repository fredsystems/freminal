// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `TerminalSnapshot` — the lock-free data contract between the PTY processing
//! thread and the GUI thread.
//!
//! The PTY thread produces a fresh snapshot after every batch of processed data
//! and publishes it atomically via an `ArcSwap<TerminalSnapshot>`.  The GUI
//! thread loads the snapshot with a single atomic pointer load — no lock, no
//! blocking.

use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    path::PathBuf,
    sync::{Arc, LazyLock},
};

use crate::io::{SelectionUnitKind, UnitRequestId, UnitRequestSlot};
use crate::reflow_log::{ReflowGeneration, ReflowLog, ReflowSince};
use freminal_buffer::{
    buffer::{HistoryEpoch, UnitExtent, WrapState},
    image_store::InlineImage,
    placement_store::{PlaceholderRun, ResolvedPlacement},
    row::RowJoin,
};
use freminal_common::{
    buffer_states::{
        buffer_type::BufferType,
        cluster_table::ClusterTableView,
        command_block::CommandBlock,
        cursor::CursorPos,
        format_tag::FormatTag,
        ftcs::FtcsState,
        modes::{
            alternate_scroll::AlternateScroll,
            application_escape_key::ApplicationEscapeKey,
            decanm::Decanm,
            decarm::Decarm,
            decbkm::Decbkm,
            decckm::Decckm,
            decscnm::ScreenInversion,
            keypad::KeypadMode,
            lnm::Lnm,
            meta_sends_escape::MetaSendsEscape,
            mouse::{MouseEncoding, MouseTrack},
            paste_events::PasteEvents,
            rl_bracket::RlBracket,
            s8c1t::S8c1t,
        },
        multi_cursor::ExtraCursors,
        multicell_span::MulticellSpan,
        pointer_shape::PointerShape,
        program_status::{ProgramStatusApp, ProgramStatusId, ReportedState},
        progress::ProgressReport,
        prompt_click::PromptClickTarget,
        row_number::RowNumber,
        tchar::TChar,
        word_characters::WordCharacters,
        wrap_gap::{WrappedHead, wrap_gap_joins},
    },
    colors::{
        ColorPalette, ColorSetting, CursorColors, DynamicColorOverrides, ResolvedColors,
        TransparentBackgroundColors,
    },
    cursor::CursorVisualStyle,
    themes::SharedTheme,
};

/// The stretch of the active screen's buffer that a snapshot, or a search
/// corpus cut from the same buffer, covers: which row is the oldest retained
/// one and how many rows are retained.
///
/// Two extents are equal only if they describe the same retained rows.
/// `total_rows` alone is **not** enough to tell: at scrollback capacity it
/// freezes while `row_base` keeps advancing by one per evicted row, so a
/// corpus fetched a moment ago has the same `total_rows` as the live buffer
/// but is made of different rows. Comparing the pair is what lets staleness
/// checks notice that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferExtent {
    /// Logical number of the oldest retained row (retained index `0`).
    pub row_base: RowNumber,
    /// Number of retained rows (scrollback + visible).
    pub total_rows: usize,
}

/// Counts the changes that can alter the text of a pane's buffer, so that a
/// copy of that text can be told from the buffer it was cut from.
///
/// It advances once for each batch of output acted on, and for each change
/// made outside one: a resize, clearing the scrollback, an answered consent
/// request and a change of the image-file policy. A change that leaves the
/// text as it was may advance it too, and how far it advances means nothing,
/// only the order. A [`BufferExtent`] cannot stand in for it: text overwritten
/// in place leaves the extent unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct OutputGeneration(u64);

impl OutputGeneration {
    /// Before the first change.
    pub const ZERO: Self = Self(0);

    /// The generation after this one. Saturates at the largest value, which
    /// no real run reaches.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// Names one image of a pane: the screen it lives on and its client image id.
///
/// A pane's primary and alternate screens keep separate image stores, so a
/// client may use the same `i=` id on both. A GUI cache or clock keyed by the
/// id alone would carry one screen's image state (texture, current frame, loop
/// count) over to the other on a screen switch; keying by this pair keeps each
/// image's state its own. `TerminalSnapshot::images` holds the images of
/// [`TerminalSnapshot::active_screen`] only, so a key for the other screen is
/// never present in the current snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageKey {
    /// The screen the image lives on.
    pub screen: BufferType,
    /// The client image id on that screen.
    pub id: u64,
}

/// The bit of the folded hash input that carries the alternate screen.
const ALTERNATE_SCREEN_HASH_BIT: u64 = 1 << 63;

/// Feeds the hasher one `u64`: the id with the screen folded into its top bit.
///
/// Image keys are looked up once per animated image per frame, and the derived
/// impl hashes the screen and the id as two separate writes. Equal keys hash
/// equal because `Eq` compares both fields and the fold is a function of both.
/// Distinct keys may collide (an id with its top bit set on the primary screen
/// folds to the same value as the alternate screen's id without it), which a
/// `HashMap` allows: equality, not the hash, decides a match.
impl Hash for ImageKey {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        let screen_bit = match self.screen {
            BufferType::Primary => 0,
            BufferType::Alternate => ALTERNATE_SCREEN_HASH_BIT,
        };
        state.write_u64(self.id ^ screen_bit);
    }
}

impl ImageKey {
    /// The key of image `id` on `screen`.
    #[must_use]
    pub const fn new(screen: BufferType, id: u64) -> Self {
        Self { screen, id }
    }
}

/// One program-status record as the GUI sees it: a stored report with its
/// `app` already resolved through the record's ancestors.
///
/// Every text field is program-supplied and untrusted; a consumer that shows
/// one sanitises it first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramStatusEntry {
    /// The record's id; `None` is the root record.
    pub id: Option<ProgramStatusId>,
    /// The reported state.
    pub state: ReportedState,
    /// The record's own `app`, or the nearest ancestor's when it has none.
    pub app: Option<ProgramStatusApp>,
    /// Short human-readable label.
    pub title: Option<String>,
    /// One human-readable line.
    pub msg: Option<String>,
    /// The collection's clock when this record was last set: larger for a
    /// later report, so a re-report of identical content is still visible.
    pub updated: u64,
}

/// What resolving a clicked cell into its whole line or word found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitResolution {
    /// The unit's extent, in the rows' numbers as of
    /// [`ResolvedSelectionUnit::reflow`].
    Resolved(UnitExtent),
    /// The cell no longer names text: its row was evicted or dropped, the
    /// screen it was on is not the active one, or the reflow log no longer
    /// reaches back to the generation the request was numbered in. The
    /// consumer keeps what it has.
    Gone,
}

/// The answer to one [`InputEvent::ResolveSelectionUnit`] request.
///
/// [`InputEvent::ResolveSelectionUnit`]: crate::io::InputEvent::ResolveSelectionUnit
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedSelectionUnit {
    /// The request this answers.
    pub request: UnitRequestId,
    /// The slot the request named, and so the slot this answer is kept in.
    pub slot: UnitRequestSlot,
    /// Whether it resolved a word or a line.
    pub kind: SelectionUnitKind,
    /// The reflow generation the rows of [`Self::resolution`] are numbered in.
    /// A consumer holding a later generation carries them through
    /// [`TerminalSnapshot::reflow_since`] like any anchor of its own.
    pub reflow: ReflowGeneration,
    /// The unit found, or why none was.
    pub resolution: UnitResolution,
}

/// The newest answer of each [`UnitRequestSlot`].
///
/// Each slot keeps its own answer, so the answer to a request of one slot is
/// never lost to a request of the other, whichever were resolved between two
/// snapshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ResolvedUnits {
    /// The newest answer to a [`UnitRequestSlot::ClickedUnit`] request.
    pub clicked_unit: Option<ResolvedSelectionUnit>,
    /// The newest answer to a [`UnitRequestSlot::MovingEdge`] request.
    pub moving_edge: Option<ResolvedSelectionUnit>,
}

impl ResolvedUnits {
    /// The answer kept for `slot`.
    #[must_use]
    pub const fn get(&self, slot: UnitRequestSlot) -> Option<ResolvedSelectionUnit> {
        match slot {
            UnitRequestSlot::ClickedUnit => self.clicked_unit,
            UnitRequestSlot::MovingEdge => self.moving_edge,
        }
    }

    /// Keep `answer` in its slot, replacing that slot's older answer.
    pub const fn set(&mut self, answer: ResolvedSelectionUnit) {
        match answer.slot {
            UnitRequestSlot::ClickedUnit => self.clicked_unit = Some(answer),
            UnitRequestSlot::MovingEdge => self.moving_edge = Some(answer),
        }
    }
}

/// Whether a snapshot window shows its rows whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowRows {
    /// Every row has the screen's width.
    #[default]
    Whole,
    /// A column switch may have left history rows wider than the screen, cut
    /// at its edge in the window, or narrower than it.
    MayBeCut {
        /// The last column the window's bottom row stores, which may lie past
        /// the screen's edge.
        last_row_end: usize,
    },
}

/// A point-in-time snapshot of the terminal state, ready for the GUI to render.
///
/// All expensive work (flattening rows → `Vec<TChar>` / `Vec<FormatTag>`) is
/// performed on the PTY thread so the GUI render path is allocation-free.
///
/// The snapshot is always immutable once constructed.  The GUI must never
/// mutate any field.
///
/// `visible_chars` and `visible_tags` are wrapped in `Arc` so that cloning a
/// snapshot (or handing the same content to a second snapshot on the clean
/// path) is a cheap atomic refcount increment rather than a full `Vec` copy.
#[allow(clippy::struct_excessive_bools)] // Six independent rendering/bookkeeping bools; enums would add noise
#[derive(Debug, Clone)]
pub struct TerminalSnapshot {
    /// Flattened visible character content, already converted from `Row`/`Cell`.
    ///
    /// Produced once on the PTY side; the GUI reads it directly.
    ///
    /// Wrapped in `Arc` so passing the same content to a new snapshot (clean
    /// path — no visible rows changed) is a refcount bump, not a Vec copy.
    pub visible_chars: Arc<Vec<TChar>>,

    /// Column span of each entry in `visible_chars`, index for index.
    ///
    /// `1` for a narrow cell, `2` for a wide head, and `0` for each
    /// `TChar::NewLine` row separator. Always the same length as
    /// `visible_chars`. Shared on the clean path exactly like `visible_chars`.
    pub visible_widths: Arc<Vec<u8>>,

    /// Format tags corresponding to `visible_chars`.
    ///
    /// Wrapped in `Arc` for the same reason as `visible_chars`.
    pub visible_tags: Arc<Vec<FormatTag>>,

    /// Resolves the `TChar::Cluster` cells in `visible_chars` to text.
    ///
    /// A cheap `Arc` clone of the pane's cluster table taken when the snapshot
    /// was assembled. The table frees entries no row holds and never reissues
    /// an id, and the view is copy-on-write, so it resolves every id in
    /// `visible_chars` (including ones carried over from an earlier snapshot
    /// on the clean path) and never changes under the GUI.
    pub clusters: ClusterTableView,

    /// The rule the buffer's double-click word walk uses, carried so the GUI's
    /// walk inside its window applies the same one.
    ///
    /// The buffer's own `Arc`, so a rule replaced on the PTY thread reaches the
    /// next snapshot and nothing is copied.
    pub word_characters: Arc<WordCharacters>,

    /// Current scroll offset (rows from the bottom, 0 = live view).
    ///
    /// The GUI reads this to stay in sync with the PTY thread's view.  New
    /// output keeps a scrolled-back view on the same rows, so the value grows
    /// as output arrives. It drops to 0, whatever the GUI last sent, when the
    /// view returns to the bottom: on the alternate screen, after ED 3, RIS
    /// or Clear Scrollback, when typing or pasting sends bytes to the child
    /// (a key press that sends bytes, a paste), or at the GUI's request.
    pub scroll_offset: usize,

    /// Maximum valid scroll offset (total scrollback rows above the visible
    /// window).  Used by the GUI to compute the scrollbar thumb position and
    /// size.  When `max_scroll_offset == 0` there is no scrollback history.
    pub max_scroll_offset: usize,

    /// Number of extra rows flattened **above** the normal visible window for
    /// command-block fold support.
    ///
    /// `visible_chars` / `visible_tags` / `row_offsets` / `visible_line_widths`
    /// describe `term_height + window_extra_rows` rows. The first `window_extra_rows` rows sit above the normal visible
    /// window (i.e. the buffer-absolute window start is
    /// `total_rows - term_height - scroll_offset - window_extra_rows`).
    ///
    /// `0` in the common case (no folds in view). The GUI uses these extra
    /// rows to fill the screen after collapsing folded blocks, keeping the
    /// live bottom pinned. It never affects `scroll_offset`, `show_cursor`, or
    /// `scroll_changed` — only the top of the flatten window moves.
    pub window_extra_rows: usize,

    /// Height of the visible window in rows.
    pub height: usize,

    /// Cursor position in screen coordinates (0-indexed, relative to the top
    /// of the visible window).
    pub cursor_pos: CursorPos,

    /// Whether the cursor has written the last column of its row and the next
    /// print wraps ([`WrapState::Pending`]), or sits on an ordinary column.
    ///
    /// `cursor_pos` is the cell the cursor is drawn on either way, so this is
    /// the only way to tell a cursor that is on the last column from one that
    /// has just filled it: the text it will write next starts after that
    /// cell.
    pub cursor_wrap: WrapState,

    /// The prompt a click may move the cursor in, as the shell's newest
    /// `A` or `N` marker described it; `None` when no prompt asked for it.
    ///
    /// The rows are logical row numbers, resolved against `row_base` like
    /// `prompt_rows`; a prompt row below `row_base` is no longer retained.
    pub prompt_click: Option<PromptClickTarget>,

    /// Whether the cursor should be painted.
    pub show_cursor: bool,

    /// Current cursor shape / blink style.
    pub cursor_visual_style: CursorVisualStyle,

    /// The screen the pane is showing: the primary screen or the alternate
    /// screen.
    ///
    /// Anything the GUI keeps per screen (the image texture cache, the
    /// animation clocks, the damage baselines) is keyed by this, since the
    /// two screens of one pane may hold the same client image id.
    pub active_screen: BufferType,

    /// Whether the screen is displayed in normal or reverse video (DECSCNM
    /// `?5`).
    ///
    /// The renderer bakes this into the per-vertex colours, so a change here
    /// stales every vertex of the pane.
    pub screen_inversion: ScreenInversion,

    /// Terminal width in character columns.
    pub term_width: usize,

    /// Terminal height in character rows.
    pub term_height: usize,

    /// Total number of rows in the buffer (scrollback + visible).
    ///
    /// The GUI uses this together with `term_height` and `scroll_offset` to
    /// compute the *visible window start* index, which is needed to convert
    /// between screen-relative row indices and retained buffer indices.
    /// Anything the GUI stores across frames (selection, search matches) is
    /// numbered with logical [`RowNumber`]s instead; see [`Self::row_base`].
    pub total_rows: usize,

    /// Logical row number of the oldest retained row (retained index `0`).
    ///
    /// Row `i` of the buffer is numbered `row_base + i`. Stable row numbers are what
    /// `prompt_rows` and `command_blocks` carry: a number never changes while
    /// its row lives, and falls below `row_base` once the row has been evicted. Convert between numbers and the
    /// retained indices the GUI's row math uses with [`Self::row_number_at`]
    /// and [`Self::retained_index_of`].
    pub row_base: RowNumber,

    /// `true` when at least one visible format tag has a non-`None` blink state.
    ///
    /// The GUI uses this to drive the blink timer — when no visible text is
    /// blinking, the timer is not ticked and no blink repaints are scheduled,
    /// saving power.
    pub has_blinking_text: bool,

    /// `true` when at least one visible format tag carries a URL (`url.is_some()`).
    ///
    /// The GUI uses this to skip the entire URL hover detection code path when
    /// no URLs exist in the visible window — the common case (~99% of terminal
    /// usage).  This avoids the `O(visible_chars)` + `O(tags)` scan that would
    /// otherwise run on every mouse-move pixel.
    pub has_urls: bool,

    /// Per-row flat-index offsets into `visible_chars`.
    ///
    /// `row_offsets[r]` is the index in `visible_chars` where row `r` begins.
    /// This enables O(1) row lookup in `flat_index_for_cell` instead of the
    /// `O(visible_chars)` linear scan for `NewLine` separators.
    ///
    /// Wrapped in `Arc` so the clean-path snapshot reuse is a refcount bump.
    pub row_offsets: Arc<Vec<usize>>,

    /// Per-row content epoch for the visible window, parallel to `row_offsets`.
    ///
    /// One entry per visible window row, top to bottom — `row_epochs[r]`
    /// addresses the same row as `row_offsets[r]`. The value changes exactly
    /// when that row's rendered content changed since the previous flatten of
    /// the window (merged characters, merged format tags, and the row's
    /// [`freminal_buffer::row::LineWidth`]); a row merely *written to* with
    /// identical bytes does not bump. Stamps are globally monotonic and never
    /// reused, so the consumer detects change by comparing each entry against
    /// the epoch it last rendered for that row, not by comparing against a
    /// fixed baseline.
    ///
    /// Unlike a `bool` edge, a monotonic stamp is level-triggered rather than
    /// edge-triggered, so it survives the many snapshots the GUI never
    /// renders: a change made between two rendered frames still shows up as a
    /// differing epoch on the next one the GUI actually consumes, instead of
    /// being silently lost. This replaced a sticky `content_changed: bool`
    /// field that went stale across exactly those unrendered snapshots.
    pub row_epochs: Arc<[u64]>,

    /// Indices into `visible_tags` of tags that carry a URL (`url.is_some()`).
    ///
    /// The GUI uses this to iterate only URL-bearing tags during hover
    /// detection instead of scanning all tags — reducing the cost from
    /// `O(all_tags)` to `O(url_tags)` (typically O(0)).
    ///
    /// Wrapped in `Arc` so the clean-path snapshot reuse is a refcount bump.
    pub url_tag_indices: Arc<Vec<usize>>,

    /// Set to `true` when the scroll offset changed since the previous
    /// snapshot (the visible window moved, but the underlying text may not
    /// have changed).
    ///
    /// The GUI uses this to distinguish a pure scroll event from actual
    /// content mutation so that text selections are not spuriously cleared
    /// when the user scrolls through history.
    pub scroll_changed: bool,

    /// Current bracketed-paste mode setting.
    ///
    /// Carried in the snapshot so the GUI can wrap pasted text in the correct
    /// escape sequences without holding the emulator lock.
    pub bracketed_paste: RlBracket,

    /// Current paste events (`?5522`) setting.
    ///
    /// Carried in the snapshot so the GUI can report a paste as a clipboard
    /// listing instead of typing it. When it is on it wins over
    /// `bracketed_paste`: a paste is never both.
    pub paste_events: PasteEvents,

    /// Current mouse-tracking mode setting.
    ///
    /// Carried in the snapshot so the GUI can decide which mouse events to
    /// encode and send to the PTY without holding the emulator lock.
    pub mouse_tracking: MouseTrack,

    /// Current mouse-encoding format setting.
    ///
    /// Orthogonal to `mouse_tracking` — the tracking level determines *which*
    /// events are reported, while the encoding determines *how* they are
    /// formatted (X11 binary vs SGR text vs UTF-8 extended).
    ///
    /// Set by `?1005` (Utf8), `?1006` (Sgr), `?1016` (`SgrPixels`).
    /// Defaults to `X11` when no encoding mode has been explicitly set.
    pub mouse_encoding: MouseEncoding,

    /// Whether the terminal should repeat key-press events while a key is held.
    pub repeat_keys: Decarm,

    /// Cursor key mode (`DECCKM`).
    ///
    /// Needed by the GUI to encode arrow / home / end keys correctly without
    /// consulting the emulator.
    pub cursor_key_app_mode: Decckm,

    /// Keypad mode (`DECPAM` / `DECPNM`).
    ///
    /// Needed by the GUI to encode keypad key presses correctly: application
    /// mode sends escape sequences (`ESC O …`) while numeric mode sends the
    /// literal digit/operator character.
    pub keypad_app_mode: KeypadMode,

    /// ANSI or VT52 mode (`DECANM`, `?2`).
    ///
    /// Needed by the key encoder: in VT52 mode the cursor keys, `PF1`–`PF4` and
    /// the application keypad send VT52 escape sequences instead of the ANSI
    /// ones.
    pub vt52_mode: Decanm,

    /// Whether the terminal has requested that rendering be suppressed
    /// (Synchronized Output / `DEC 2026`).
    ///
    /// When `true` the GUI skips the render pass entirely for this frame.
    pub skip_draw: bool,

    /// Current xterm `modifyOtherKeys` level (0, 1, or 2).
    ///
    /// Carried in the snapshot so the GUI can encode modified character keys.
    /// At present, level 2 uses the xterm `CSI 27 ; MOD ; CODE ~` format for
    /// modified keys, while levels 0 and 1 both emit the usual C0 control bytes.
    pub modify_other_keys: u8,

    /// Whether Application Escape Key mode (`?7727`) is active.
    ///
    /// When set, pressing the Escape key should send `CSI 27 ; 1 ; 27 ~`
    /// (unambiguous CSI format) instead of bare `ESC` (`0x1b`), allowing
    /// tmux to instantly distinguish the Escape key from the start of an
    /// escape sequence.
    pub application_escape_key: ApplicationEscapeKey,

    /// Backarrow key mode (`DECBKM` / `?67`).
    ///
    /// Controls whether the Backspace key sends BS (0x08) or DEL (0x7F).
    /// Default is DEL (reset), matching xterm and modern terminals.
    pub backarrow_sends_bs: Decbkm,

    /// Line Feed / New Line mode (`LNM` / mode 20).
    ///
    /// When set to `Lnm::NewLine`, the Enter key sends CR+LF instead of bare
    /// CR.  Needed by the GUI to encode the Enter key correctly without
    /// consulting the emulator.
    pub line_feed_mode: Lnm,

    /// C1 control transmission mode (`S8C1T` / `S7C1T`, `ESC SP G` / `ESC SP F`).
    ///
    /// Needed by the GUI-side input encoders so that CSI / SS3 introducers they
    /// generate (keys, mouse reports, focus, bracketed-paste markers) can use
    /// the 8-bit forms when the application has enabled 8-bit C1 controls.
    /// Reset to `SevenBit` by a full reset (RIS).
    pub s8c1t: S8c1t,

    /// Meta sends escape (`?1036`).
    ///
    /// Needed by the GUI-side input encoder: while set (the default) Alt+text
    /// is built with its `ESC` prefix, while reset it is sent as plain text.
    /// Returns to set on RIS and DECSTR.
    pub meta_sends_escape: MetaSendsEscape,

    /// Currently active Kitty keyboard protocol flags (stack top, 0 if empty).
    ///
    /// When non-zero, the GUI must encode key events using KKP format instead
    /// of the legacy xterm encoding.  The specific flags determine which
    /// extensions are active (disambiguation, event types, etc.).
    pub kitty_keyboard_flags: u32,

    /// Alternate scroll mode (`?1007`).
    ///
    /// When enabled and the alternate screen is active, mouse scroll-wheel
    /// events are translated into arrow-key sequences sent to the PTY.
    /// When disabled, scroll events on the alternate screen are ignored
    /// (unless mouse tracking is active).
    pub alternate_scroll: AlternateScroll,

    /// Current working directory reported by the shell via OSC 7, if any.
    ///
    /// The GUI can use this for tab titles, file-open dialogs, or spawning
    /// new terminals in the same directory.
    pub cwd: Option<String>,

    /// Shell history file path reported by the shell-integration scripts via
    /// `OSC 1338 ; HISTFILE=<path> ST`, if any.
    ///
    /// The GUI uses this to seed the command-history palette with the
    /// shell-evaluated `$HISTFILE` (which may differ from the parent-environment
    /// value when shell configs override it).
    pub shell_histfile: Option<PathBuf>,

    /// Current FTCS (OSC 133) shell integration state.
    ///
    /// Indicates whether the terminal is currently inside a prompt, command
    /// input, or command output region.
    pub ftcs_state: FtcsState,

    /// The exit code number to show for the most recent `OSC 133 ; D` marker,
    /// if any.  It is the number, not the outcome: `err=0` gives `Some(0)` for
    /// a command that failed, and a non-numeric `err=` gives `None` for one
    /// that failed too.  The outcome is the command block's `status()`.
    pub last_exit_code: Option<i32>,

    /// Logical row numbers where OSC 133 prompt-start markers fired.
    ///
    /// Used by the GUI for command-boundary jumping (Ctrl+Shift+Up/Down).
    /// Ordering is not guaranteed; consumers must not assume this list is
    /// sorted. A mark whose row has been evicted can linger (eviction only
    /// trims the leading run of such marks), so consumers must filter with
    /// [`Self::retained_index_of`], which yields `None` for one.
    pub prompt_rows: Arc<[RowNumber]>,

    /// OSC 133 command blocks captured by the buffer.
    ///
    /// Each block records one shell command's full lifecycle — prompt start
    /// (`A`), command input start (`B`), output start (`C`), command finished
    /// (`D`) — along with optional exit code, captured CWD, and start/finish
    /// timestamps.  Surfaced through the snapshot so the GUI can render
    /// command gutters, copy-output actions, and fold state.
    ///
    /// Ordering: oldest-first.  Capped at the buffer's `scrollback_limit`.
    ///
    /// The row fields are logical [`RowNumber`]s; see [`Self::row_base`].
    pub command_blocks: Arc<[CommandBlock]>,

    /// The kitty multiple-cursors extras, with their colour pair resolved
    /// through the current palette.
    ///
    /// Positions are screen coordinates in the same system as
    /// [`Self::cursor_pos`]. They are not affected by [`Self::show_cursor`]
    /// (DECTCEM hides only the main cursor), and the runs are empty while the
    /// view is scrolled back, since the extras mark live screen cells. The
    /// `Arc` is shared between snapshots until the extras or their resolved
    /// colours change, so the GUI may detect a change with `Arc::ptr_eq`.
    pub extra_cursors: Arc<ExtraCursors>,

    /// The active color theme palette.
    ///
    /// Carried in the snapshot so the GUI can render with the user's chosen
    /// theme without holding any lock.
    pub theme: SharedTheme,

    /// The fully resolved content colours: the theme, OSC 4 palette
    /// overrides and OSC 10/11/17/19 dynamic overrides folded into RGB.
    ///
    /// The `Arc` is shared between snapshots until a content colour actually
    /// changes, so the GUI detects a change with `Arc::ptr_eq`. The cursor
    /// colour (OSC 12) is not part of this value; it travels separately in
    /// [`Self::cursor_colors`].
    pub resolved_colors: Arc<ResolvedColors>,

    /// The main cursor's colour (OSC 12 / OSC 21 `cursor`) and the colour of
    /// the text under it (OSC 21 `cursor_text`), as settings.
    pub cursor_colors: CursorColors,

    /// The visual-bell flash colour (OSC 21 `visual_bell`).
    ///
    /// [`ColorSetting::Default`] and [`ColorSetting::Dynamic`] both mean the
    /// automatic flash.
    pub visual_bell: ColorSetting,

    /// The resolved `transparent_background_color1..7` slots: OSC 21
    /// overrides layered over the configured list the GUI delivered.
    ///
    /// Cells whose background matches a slot are drawn with that slot's
    /// alpha. The value is small and `Copy`, so the GUI detects a change by
    /// comparing it with the value its last full rebuild baked.
    pub transparent_background_colors: TransparentBackgroundColors,

    /// Pointer (mouse cursor) shape requested by the application via OSC 22:
    /// the top entry of the active screen's pointer-shape stack.
    ///
    /// The GUI maps this to `egui::CursorIcon` during the render pass.  An
    /// empty stack and an unset top entry both yield `PointerShape::Default`
    /// (the OS default arrow).
    pub pointer_shape: PointerShape,

    /// Current progress state reported via OSC 9;4.
    ///
    /// Stale reports (no update within
    /// `TerminalHandler::PROGRESS_STALE_TIMEOUT`) are expired before this
    /// field is populated — see `TerminalEmulator::build_snapshot`.
    pub progress: ProgressReport,

    /// The Program Status Protocol records, oldest insertion first.
    ///
    /// Level state, not an event: it is what the program has reported and not
    /// yet cleared, so a consumer that skips snapshots loses nothing. The
    /// `Arc` is shared between snapshots until the record set changes, so a
    /// consumer detects a change with `Arc::ptr_eq`. Empty for a terminal no
    /// program has reported to.
    pub program_status: Arc<[ProgramStatusEntry]>,

    /// All inline images referenced by the visible window.
    ///
    /// The map contains the images of every entry in `image_placements` and of
    /// every run in `image_placeholder_runs` — images that have scrolled
    /// completely out of the visible window are not included.
    /// Wrapped in `Arc` so cloning a snapshot is a refcount bump, and each
    /// image is itself an `Arc` shared with the image store, so building a
    /// snapshot copies no frames. An image is never changed behind its `Arc`:
    /// an edit puts a new image in the store, and an older snapshot keeps the
    /// data it was built from.
    ///
    /// `None` exactly when the map is empty, so a snapshot of a terminal
    /// without images neither allocates nor reference-counts for it. Read it
    /// through [`TerminalSnapshot::images()`]; a writer must keep the invariant.
    pub images: Option<Arc<HashMap<u64, Arc<InlineImage>>>>,

    /// The active screen's image placements that show at least one row of the
    /// snapshot window, oldest first.
    ///
    /// A sparse list: only placements whose still-visible rows (after any scroll
    /// clip) intersect the window (`term_height + window_extra_rows` rows) are
    /// present, so a terminal without images carries an empty list. Origins are
    /// stable [`freminal_common::buffer_states::row_number::RowNumber`]s, not
    /// window positions; the consumer translates them into window rows the way
    /// it translates every other row reference in the snapshot.
    ///
    /// Shared across snapshots for as long as the placements and the window are
    /// unchanged, so consecutive snapshots of an idle terminal hold the same
    /// allocation.
    ///
    /// `None` exactly when the list is empty (see [`Self::images()`]). Read it
    /// through [`TerminalSnapshot::image_placements()`].
    pub image_placements: Option<Arc<[ResolvedPlacement]>>,

    /// The slices of text sizing blocks in the snapshot window, one per row a
    /// block covers, ascending by row.
    ///
    /// `visible_chars` holds a block as one entry per row, with the block's
    /// column count as that entry's `visible_widths` value, so the text around
    /// it maps to the right columns; the block's size and text live only here.
    /// Rows are logical [`freminal_common::buffer_states::row_number::RowNumber`]s,
    /// like the origins of `image_placements`, so a scrolled-back window carries
    /// the spans of exactly the rows it shows.
    ///
    /// A sparse list, `None` exactly when it is empty, so a snapshot of a
    /// terminal that shows no block neither allocates nor reference-counts for
    /// it (the clean-frame path is a handful of instructions). The `Arc` is
    /// shared between snapshots for as long as no row of the window changed
    /// what a block draws, so a consumer detects a change with `Arc::ptr_eq`.
    /// Read it through [`TerminalSnapshot::multicells()`].
    pub multicells: Option<Arc<[MulticellSpan]>>,

    /// The runs of Unicode placeholder cells in the snapshot window, row by row
    /// and left to right.
    ///
    /// Each run is cells of one row, side by side, that show consecutive tiles
    /// of one image through one virtual placement; a placeholder whose image has
    /// no virtual placement is in no run. Origins are stable
    /// [`freminal_common::buffer_states::row_number::RowNumber`]s, translated by
    /// the consumer like every other row reference here. Always drawn below
    /// text. The images the runs name are in `images`.
    ///
    /// Shared across snapshots for as long as the placements, the window and the
    /// window's rows are unchanged.
    ///
    /// `None` exactly when there are no runs (see [`Self::images()`]). Read it
    /// through [`TerminalSnapshot::image_placeholder_runs()`].
    pub image_placeholder_runs: Option<Arc<[PlaceholderRun]>>,

    /// Per-row line-width attribute for the visible window.
    ///
    /// One entry per visible row, in top-to-bottom order.  The renderer uses
    /// this to apply 2× horizontal scaling for DECDWL rows and 2× scaling in
    /// both dimensions (with top/bottom clipping) for DECDHL rows.
    pub visible_line_widths: Arc<Vec<freminal_buffer::row::LineWidth>>,

    /// Per-row soft-wrap state for the visible window.
    ///
    /// One entry per window row, parallel to `row_offsets` and
    /// `visible_line_widths` (so including [`Self::window_extra_rows`]); each
    /// is the row's own join: [`RowJoin::ContinueLogicalLine`] when the row
    /// is a soft-wrap continuation of the row above it. Rebuilt for every
    /// snapshot: a change of join alone does not change a row's epoch.
    pub row_joins: Arc<[RowJoin]>,

    /// The join of the retained row directly after the flattened window:
    /// [`RowJoin::ContinueLogicalLine`] when the window's bottom row soft-wraps
    /// onto it. [`RowJoin::NewLogicalLine`] when there is no such row and on
    /// the alternate screen. Together with `row_joins[0]` it tells a consumer
    /// whether a line or word it found inside the window reaches past it.
    pub join_below_window: RowJoin,

    /// Whether the window's rows are shown whole. While they may not be, the
    /// snapshot cannot answer where a row, a word or a line ends.
    pub window_rows: WindowRows,

    /// The window rows, indexed as `row_joins` and ascending, that are not the
    /// screen's width: the window may show only the start of one, and its join
    /// to the row below does not say that the two texts meet. Empty while
    /// [`Self::window_rows`] is [`WindowRows::Whole`].
    pub rows_of_other_widths: Arc<[usize]>,

    /// The answers to the newest [`InputEvent::ResolveSelectionUnit`] of each
    /// [`UnitRequestSlot`], carried by every snapshot until a newer request of
    /// the same slot replaces them. A consumer applies a slot's answer only
    /// when its `request` is the one it is still waiting for in that slot.
    ///
    /// [`InputEvent::ResolveSelectionUnit`]: crate::io::InputEvent::ResolveSelectionUnit
    pub resolved_units: ResolvedUnits,

    /// The [`OutputGeneration`] of the buffer this snapshot was built from. A
    /// search corpus with an older one may hold text that has since changed.
    pub output_generation: OutputGeneration,

    /// The generation of the newest reflow (or reset of the row numbers) as
    /// of this snapshot; [`ReflowGeneration::ZERO`] if there has been none.
    ///
    /// Present even when [`Self::reflow_log`] is `None`, so a consumer can
    /// tell whether it is current without touching the log. Compare it
    /// against the generation last applied, or ask [`Self::reflow_since`].
    ///
    /// Invariant: when [`Self::reflow_log`] is `Some`, this equals its
    /// [`ReflowLog::latest`].
    pub reflow_latest: ReflowGeneration,

    /// The recent reflows and drops of blank rows, oldest first, each stamped
    /// with a [`ReflowGeneration`].
    ///
    /// A width-changing reflow renumbers buffer rows, and a resize that drops
    /// the blank rows below the cursor makes their numbers belong to the next
    /// rows written. A consumer that holds row anchors of its own (the GUI's
    /// selection, for one) translates them through the entries newer than the
    /// generation it last applied ([`Self::reflow_since`]); it may have skipped
    /// any number of snapshots in between, which is why the log carries
    /// several entries and not just the latest.
    ///
    /// `Some` only while the log holds entries. `None` means there is
    /// nothing to translate through: either nothing has reflowed, or every
    /// reflow was acknowledged, or the row numbers were reset outright. A
    /// consumer whose applied generation is behind [`Self::reflow_latest`]
    /// while this is `None` has a gap and must drop its anchors.
    ///
    /// Shared, not copied, per snapshot: every snapshot built without a reflow
    /// in between holds the same allocation. When `None`, a snapshot carries
    /// no allocation and no reference count at all.
    pub reflow_log: Option<Arc<ReflowLog>>,

    /// Which history of the primary screen the rows of this snapshot belong
    /// to. Changes when the scrollback is erased, on a reset and whenever the
    /// active screen changes; not on eviction, scrolling or reflow.
    ///
    /// A scroll request that names a row carries this value, so the emulator
    /// can tell a row that was evicted (the view goes to the oldest retained
    /// row) from one whose history is gone (the view goes to the live
    /// bottom).
    pub history_epoch: HistoryEpoch,
}

impl TerminalSnapshot {
    /// The furthest column text can be at in a retained row: the screen's last,
    /// or any while rows may be wider than the screen.
    #[must_use]
    pub const fn last_column_of_a_row(&self) -> usize {
        match self.window_rows {
            WindowRows::Whole => self.term_width.saturating_sub(1),
            WindowRows::MayBeCut { .. } => usize::MAX,
        }
    }

    /// The extent of the buffer this snapshot was built from.
    #[must_use]
    pub const fn extent(&self) -> BufferExtent {
        BufferExtent {
            row_base: self.row_base,
            total_rows: self.total_rows,
        }
    }

    /// The logical row number of the buffer row at retained index
    /// `retained_index` (`row_base + retained_index`).
    ///
    /// Plain arithmetic: an index at or past [`Self::total_rows`] yields the
    /// number such a row *would* have.
    #[must_use]
    pub fn row_number_at(&self, retained_index: usize) -> RowNumber {
        self.row_base.saturating_add(retained_index)
    }

    /// The retained buffer index of the row numbered `row`, or `None` if that
    /// row is not in this snapshot's buffer: evicted (below
    /// [`Self::row_base`]), not yet created (at or past `row_base +
    /// total_rows`), or numbered in the other screen's namespace.
    #[must_use]
    pub fn retained_index_of(&self, row: RowNumber) -> Option<usize> {
        row.rows_after(self.row_base)
            .filter(|&index| index < self.total_rows)
    }

    /// The reflows a consumer that has applied everything up to and including
    /// `applied` still has to apply to its row anchors.
    ///
    /// [`ReflowSince::Current`] when `applied` is at or past
    /// [`Self::reflow_latest`]; [`ReflowSince::Gap`] when it is behind but no
    /// log is carried (nothing left to translate through); otherwise the
    /// log's answer.
    #[must_use]
    pub fn reflow_since(&self, applied: ReflowGeneration) -> ReflowSince<'_> {
        debug_assert!(
            self.reflow_log
                .as_ref()
                .is_none_or(|log| log.latest() == self.reflow_latest),
            "a snapshot's reflow_latest must equal its log's latest generation"
        );
        if applied >= self.reflow_latest {
            return ReflowSince::Current;
        }
        self.reflow_log
            .as_ref()
            .map_or(ReflowSince::Gap, |log| log.since(applied))
    }

    /// The inline images the visible window shows, by image id; empty when the
    /// snapshot has none. Allocates nothing.
    #[must_use]
    pub fn images(&self) -> &HashMap<u64, Arc<InlineImage>> {
        static NO_IMAGES: LazyLock<HashMap<u64, Arc<InlineImage>>> = LazyLock::new(HashMap::new);
        self.images.as_deref().unwrap_or(&NO_IMAGES)
    }

    /// The active screen's image placements that show at least one row of the
    /// snapshot window, oldest first; empty when there are none.
    #[must_use]
    pub fn image_placements(&self) -> &[ResolvedPlacement] {
        self.image_placements.as_deref().unwrap_or(&[])
    }

    /// The text sizing block slices of the snapshot window, ascending by row;
    /// empty when the window shows no block.
    #[must_use]
    pub fn multicells(&self) -> &[MulticellSpan] {
        self.multicells.as_deref().unwrap_or(&[])
    }

    /// The runs of Unicode placeholder cells in the snapshot window; empty when
    /// there are none.
    #[must_use]
    pub fn image_placeholder_runs(&self) -> &[PlaceholderRun] {
        self.image_placeholder_runs.as_deref().unwrap_or(&[])
    }

    /// Whether the soft-wrapped row after window row `upper` continues its
    /// text with nothing in between, given the number of columns `upper` has
    /// cells in and the first cell of the lower row as `(width, text)`, `None`
    /// when that row is empty.
    ///
    /// The buffer's whole-word resolution applies the same rule (see
    /// `Buffer::resolve_word_around`): a row only wraps once it is full, so its
    /// last cell reaches the wrap column (the terminal's width, halved on a
    /// double-width row). A gap is columns whose trailing blanks were erased,
    /// and a copy of the text pads them with blanks, so the text is parted
    /// there; a gap of one before a wide glyph is the glyph that did not fit
    /// and moved whole.
    #[must_use]
    pub fn joins_over_wrap(&self, upper: usize, used: usize, head: Option<(usize, TChar)>) -> bool {
        let wrap_column = match self.visible_line_widths.get(upper) {
            Some(width) if width.is_double_width() => (self.term_width / 2).max(1),
            _ => self.term_width,
        };
        wrap_gap_joins(
            wrap_column.saturating_sub(used),
            head.map_or(WrappedHead::Ordinary, wrapped_head),
        )
    }

    /// Construct a blank snapshot suitable as the initial value for an
    /// `ArcSwap<TerminalSnapshot>` before the PTY thread has produced any
    /// real data.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            visible_chars: Arc::new(Vec::new()),
            visible_widths: Arc::new(Vec::new()),
            visible_tags: Arc::new(Vec::new()),
            clusters: ClusterTableView::default(),
            word_characters: Arc::new(WordCharacters::default()),
            scroll_offset: 0,
            max_scroll_offset: 0,
            window_extra_rows: 0,
            height: 0,
            cursor_pos: CursorPos { x: 0, y: 0 },
            cursor_wrap: WrapState::Settled,
            prompt_click: None,
            show_cursor: false,
            cursor_visual_style: CursorVisualStyle::default(),
            active_screen: BufferType::Primary,
            screen_inversion: ScreenInversion::Normal,
            term_width: 0,
            term_height: 0,
            total_rows: 0,
            row_base: RowNumber::ZERO,
            has_blinking_text: false,
            has_urls: false,
            row_offsets: Arc::new(Vec::new()),
            row_epochs: Arc::from([]),
            url_tag_indices: Arc::new(Vec::new()),
            scroll_changed: false,
            bracketed_paste: RlBracket::default(),
            paste_events: PasteEvents::default(),
            mouse_tracking: MouseTrack::default(),
            mouse_encoding: MouseEncoding::default(),
            repeat_keys: Decarm::RepeatKey,
            cursor_key_app_mode: Decckm::Ansi,
            keypad_app_mode: KeypadMode::Numeric,
            vt52_mode: Decanm::Ansi,
            skip_draw: false,
            modify_other_keys: 0,
            application_escape_key: ApplicationEscapeKey::Reset,
            backarrow_sends_bs: Decbkm::BackarrowSendsDel,
            line_feed_mode: Lnm::LineFeed,
            s8c1t: S8c1t::SevenBit,
            meta_sends_escape: MetaSendsEscape::Set,
            kitty_keyboard_flags: 0,
            alternate_scroll: AlternateScroll::Enabled,
            cwd: None,
            shell_histfile: None,
            ftcs_state: FtcsState::default(),
            last_exit_code: None,
            prompt_rows: Arc::from([]),
            command_blocks: Arc::from(Vec::<CommandBlock>::new()),
            extra_cursors: Arc::new(ExtraCursors::empty()),
            theme: SharedTheme::BuiltIn(&freminal_common::themes::CATPPUCCIN_MOCHA),
            resolved_colors: Arc::new(ResolvedColors::resolve(
                &freminal_common::themes::CATPPUCCIN_MOCHA,
                &ColorPalette::default(),
                &DynamicColorOverrides::default(),
            )),
            images: None,
            image_placements: None,
            multicells: None,
            image_placeholder_runs: None,
            visible_line_widths: Arc::new(Vec::new()),
            row_joins: Arc::from([]),
            join_below_window: RowJoin::NewLogicalLine,
            window_rows: WindowRows::Whole,
            rows_of_other_widths: Arc::default(),
            resolved_units: ResolvedUnits::default(),
            output_generation: OutputGeneration::ZERO,
            reflow_latest: ReflowGeneration::ZERO,
            reflow_log: None,
            history_epoch: HistoryEpoch::default(),
            cursor_colors: CursorColors::default(),
            visual_bell: ColorSetting::Default,
            transparent_background_colors: TransparentBackgroundColors::empty(),
            pointer_shape: PointerShape::Default,
            progress: ProgressReport::default(),
            program_status: Arc::from([]),
        }
    }
}

/// What the lower row's first cell, `(width, text)`, is as the head of a wrap.
///
/// The snapshot carries a text sizing block's top row as its text over the
/// block's whole width, and every lower row of it as a space over the same
/// width. So an entry two or more columns wide with text is a wide glyph or a
/// block's top-left cell, and a blank one is a lower row of a tall block.
const fn wrapped_head((width, text): (usize, TChar)) -> WrappedHead {
    if text.is_selection_blank() {
        WrappedHead::Ordinary
    } else if width == 2 {
        WrappedHead::WideGlyph
    } else if width > 2 {
        WrappedHead::BlockOrigin { columns: width }
    } else {
        WrappedHead::Ordinary
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_buffer::row::LineWidth;

    /// A snapshot 10 columns wide whose first window row has the width `upper`.
    fn ten_columns(upper: LineWidth) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.term_width = 10;
        snap.visible_line_widths = Arc::new(vec![upper]);
        snap
    }

    #[test]
    fn a_full_row_joins_the_row_that_wraps_from_it() {
        let snap = ten_columns(LineWidth::Normal);
        assert!(snap.joins_over_wrap(0, 10, Some((1, TChar::Ascii(b'a')))));
    }

    #[test]
    fn a_gap_before_a_narrow_cell_parts_the_rows() {
        let snap = ten_columns(LineWidth::Normal);
        assert!(!snap.joins_over_wrap(0, 9, Some((1, TChar::Ascii(b'a')))));
    }

    #[test]
    fn a_wide_glyph_that_did_not_fit_explains_a_gap_of_one() {
        let snap = ten_columns(LineWidth::Normal);
        let wide = Some((2, TChar::from('中')));
        assert!(snap.joins_over_wrap(0, 9, wide));
        assert!(!snap.joins_over_wrap(0, 8, wide));
    }

    #[test]
    fn a_block_that_did_not_fit_explains_a_gap_narrower_than_it() {
        let snap = ten_columns(LineWidth::Normal);
        let block = Some((4, TChar::Ascii(b'a')));
        assert!(snap.joins_over_wrap(0, 7, block));
        assert!(!snap.joins_over_wrap(0, 6, block));
    }

    #[test]
    fn a_blank_wide_cell_explains_no_gap() {
        // A lower row of a tall block.
        let snap = ten_columns(LineWidth::Normal);
        assert!(!snap.joins_over_wrap(0, 9, Some((2, TChar::Space))));
        assert!(!snap.joins_over_wrap(0, 9, Some((4, TChar::Space))));
    }

    #[test]
    fn a_double_width_row_wraps_at_half_the_width() {
        let snap = ten_columns(LineWidth::DoubleWidth);
        let narrow = Some((1, TChar::Ascii(b'a')));
        assert!(snap.joins_over_wrap(0, 5, narrow));
        assert!(!snap.joins_over_wrap(0, 4, narrow));
    }

    #[test]
    fn an_empty_lower_row_explains_no_gap() {
        let snap = ten_columns(LineWidth::Normal);
        assert!(snap.joins_over_wrap(0, 10, None));
        assert!(!snap.joins_over_wrap(0, 9, None));
    }

    #[test]
    fn empty_snapshot_shows_the_primary_screen() {
        assert_eq!(TerminalSnapshot::empty().active_screen, BufferType::Primary);
    }

    #[test]
    fn empty_snapshot_has_no_reflows() {
        let snapshot = TerminalSnapshot::empty();
        assert_eq!(snapshot.reflow_latest, ReflowGeneration::ZERO);
        assert!(snapshot.reflow_log.is_none());
        assert!(matches!(
            snapshot.reflow_since(ReflowGeneration::ZERO),
            ReflowSince::Current
        ));
    }

    #[test]
    fn image_keys_on_different_screens_are_distinct() {
        let primary = ImageKey::new(BufferType::Primary, 7);
        let alternate = ImageKey::new(BufferType::Alternate, 7);
        assert_ne!(primary, alternate, "same id, different screen");
        assert_eq!(primary, ImageKey::new(BufferType::Primary, 7));
        assert_ne!(primary, ImageKey::new(BufferType::Primary, 8));

        let mut map = HashMap::new();
        map.insert(primary, "primary");
        map.insert(alternate, "alternate");
        assert_eq!(map.len(), 2, "both screens' image 7 coexist as map keys");
        assert_eq!(map.get(&primary), Some(&"primary"));
        assert_eq!(map.get(&alternate), Some(&"alternate"));
    }

    #[test]
    fn equal_image_keys_hash_equal() {
        use std::hash::BuildHasher;

        let state = std::collections::hash_map::RandomState::new();
        for screen in [BufferType::Primary, BufferType::Alternate] {
            for id in [0, 1, 7, u64::MAX, 1 << 63] {
                let a = ImageKey::new(screen, id);
                let b = ImageKey::new(screen, id);
                assert_eq!(a, b);
                assert_eq!(state.hash_one(a), state.hash_one(b));
            }
        }
    }

    #[test]
    fn image_key_map_holds_both_screens_and_finds_each() {
        let mut map = HashMap::new();
        for id in 1..=8_u64 {
            map.insert(
                ImageKey::new(BufferType::Primary, id),
                (BufferType::Primary, id),
            );
            map.insert(
                ImageKey::new(BufferType::Alternate, id),
                (BufferType::Alternate, id),
            );
        }
        assert_eq!(map.len(), 16);
        for id in 1..=8_u64 {
            for screen in [BufferType::Primary, BufferType::Alternate] {
                assert_eq!(
                    map.get(&ImageKey::new(screen, id)),
                    Some(&(screen, id)),
                    "{screen:?} image {id}"
                );
            }
        }
    }

    #[test]
    fn colliding_image_keys_remain_distinct_map_keys() {
        // Primary with the top bit set and alternate without it fold to the
        // same hash input; equality must still tell them apart.
        let primary = ImageKey::new(BufferType::Primary, 1 << 63);
        let alternate = ImageKey::new(BufferType::Alternate, 0);
        assert_ne!(primary, alternate);

        let mut map = HashMap::new();
        map.insert(primary, "primary");
        map.insert(alternate, "alternate");
        assert_eq!(map.len(), 2);
        assert_eq!(map.get(&primary), Some(&"primary"));
        assert_eq!(map.get(&alternate), Some(&"alternate"));
    }

    #[test]
    fn empty_modify_other_keys_is_zero() {
        assert_eq!(TerminalSnapshot::empty().modify_other_keys, 0);
    }

    #[test]
    fn empty_s8c1t_is_seven_bit() {
        assert_eq!(TerminalSnapshot::empty().s8c1t, S8c1t::SevenBit);
    }

    #[test]
    fn empty_meta_sends_escape_is_set() {
        assert_eq!(
            TerminalSnapshot::empty().meta_sends_escape,
            MetaSendsEscape::Set
        );
    }

    #[test]
    fn empty_application_escape_key_is_reset() {
        assert_eq!(
            TerminalSnapshot::empty().application_escape_key,
            ApplicationEscapeKey::Reset
        );
    }

    #[test]
    fn empty_resolved_colors_match_the_default_theme() {
        let snap = TerminalSnapshot::empty();
        let theme = &freminal_common::themes::CATPPUCCIN_MOCHA;
        assert_eq!(snap.resolved_colors.foreground, theme.foreground);
        assert_eq!(snap.resolved_colors.background, theme.background);
        assert_eq!(snap.resolved_colors.palette[1], theme.ansi[1]);
    }

    #[test]
    fn empty_cursor_colors_and_visual_bell_are_default() {
        let snap = TerminalSnapshot::empty();
        assert_eq!(snap.cursor_colors, CursorColors::default());
        assert_eq!(snap.visual_bell, ColorSetting::Default);
        assert!(snap.transparent_background_colors.is_empty());
    }

    #[test]
    fn empty_has_blinking_text_is_false() {
        assert!(!TerminalSnapshot::empty().has_blinking_text);
    }

    #[test]
    fn empty_has_urls_is_false() {
        assert!(!TerminalSnapshot::empty().has_urls);
    }

    #[test]
    fn empty_vt52_mode_is_ansi() {
        assert_eq!(TerminalSnapshot::empty().vt52_mode, Decanm::Ansi);
    }

    #[test]
    fn empty_kitty_keyboard_flags_is_zero() {
        assert_eq!(TerminalSnapshot::empty().kitty_keyboard_flags, 0);
    }

    #[test]
    fn empty_visible_line_widths_is_empty() {
        assert!(TerminalSnapshot::empty().visible_line_widths.is_empty());
    }

    #[test]
    fn empty_pointer_shape_is_default() {
        assert_eq!(
            TerminalSnapshot::empty().pointer_shape,
            PointerShape::Default
        );
    }

    // ── logical row numbers ─────────────────────────────────────────────

    /// A snapshot of `total_rows` rows whose oldest row is numbered `base`.
    fn snap_at(base: u64, total_rows: usize, term_height: usize) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.row_base = RowNumber::new(base);
        snap.total_rows = total_rows;
        snap.term_height = term_height;
        snap
    }

    #[test]
    fn extent_pairs_row_base_with_total_rows() {
        let snap = snap_at(100, 10, 3);
        assert_eq!(
            snap.extent(),
            BufferExtent {
                row_base: RowNumber::new(100),
                total_rows: 10,
            }
        );
    }

    #[test]
    fn extent_differs_when_only_the_base_advances() {
        // At scrollback capacity `total_rows` is frozen while the base
        // advances; the two extents must still compare unequal.
        let before = snap_at(100, 10, 3);
        let after = snap_at(101, 10, 3);
        assert_ne!(before.extent(), after.extent());
    }

    #[test]
    fn empty_snapshot_has_zero_row_base() {
        assert_eq!(TerminalSnapshot::empty().row_base, RowNumber::ZERO);
        assert!(TerminalSnapshot::empty().prompt_rows.is_empty());
    }

    #[test]
    fn row_number_at_is_base_plus_index() {
        let snap = snap_at(100, 10, 4);
        assert_eq!(snap.row_number_at(0), RowNumber::new(100));
        assert_eq!(snap.row_number_at(7), RowNumber::new(107));
    }

    #[test]
    fn retained_index_of_inverts_row_number_at() {
        let snap = snap_at(100, 10, 4);
        for i in 0..10 {
            assert_eq!(snap.retained_index_of(snap.row_number_at(i)), Some(i));
        }
    }

    #[test]
    fn retained_index_of_rejects_evicted_and_not_yet_created_rows() {
        let snap = snap_at(100, 10, 4);
        assert_eq!(snap.retained_index_of(RowNumber::new(99)), None, "evicted");
        assert_eq!(
            snap.retained_index_of(RowNumber::new(110)),
            None,
            "past the last retained row"
        );
        assert_eq!(snap.retained_index_of(RowNumber::new(0)), None);
    }

    #[test]
    fn retained_index_of_rejects_the_other_namespace() {
        let snap = snap_at(100, 10, 4);
        assert_eq!(snap.retained_index_of(RowNumber::ALTERNATE_BASE), None);
        let alt = snap_at(1 << 63, 4, 4);
        assert_eq!(alt.retained_index_of(RowNumber::new(5)), None);
        assert_eq!(alt.retained_index_of(RowNumber::ALTERNATE_BASE), Some(0));
    }

    #[test]
    fn empty_progress_is_inactive() {
        use freminal_common::buffer_states::progress::ProgressState;
        let progress = TerminalSnapshot::empty().progress;
        assert_eq!(progress.state(), ProgressState::Inactive);
        assert_eq!(progress.percent(), 0);
        assert!(!progress.is_active());
    }
}

/// The soft-wrap data of a snapshot and the on-demand unit answer, read from a
/// real headless emulator.
#[cfg(test)]
mod wrap_tests {
    use super::*;
    use crate::interface::TerminalEmulator;
    use crate::io::SelectionShape;
    use freminal_buffer::buffer::{UnitCell, UnitText};

    /// A 10-column, 3-row emulator holding `lines` joined by CR LF.
    fn emulator_with(lines: &[&str]) -> TerminalEmulator {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(10, 3, 8, 16);
        emu.handle_incoming_data(lines.join("\r\n").as_bytes());
        emu
    }

    /// `Z`, a 25-character line that wraps over three rows, then `Y`.
    /// Retained rows: `Z`, `abcdefghij`, `klmnopqrst`, `uvwxy`, `Y`.
    fn wrapped_line_between_hard_lines() -> TerminalEmulator {
        emulator_with(&["Z", "abcdefghijklmnopqrstuvwxy", "Y"])
    }

    fn row(snap: &TerminalSnapshot, index: u64) -> RowNumber {
        RowNumber::new(snap.row_base.get() + index)
    }

    fn cell(snap: &TerminalSnapshot, index: u64, col: usize) -> UnitCell {
        UnitCell {
            row: row(snap, index),
            col,
        }
    }

    const REQUEST: UnitRequestId = UnitRequestId::FIRST;

    /// Resolve `kind` around `(index, col)` of the current rows, then publish.
    fn resolve(
        emu: &mut TerminalEmulator,
        kind: SelectionUnitKind,
        index: u64,
        col: usize,
    ) -> ResolvedSelectionUnit {
        let snap = emu.build_snapshot();
        emu.resolve_selection_unit(
            REQUEST,
            UnitRequestSlot::ClickedUnit,
            kind,
            row(&snap, index),
            col,
            snap.reflow_latest,
        );
        emu.build_snapshot()
            .resolved_units
            .clicked_unit
            .expect("an answer was stored")
    }

    // ── Joins ───────────────────────────────────────────────────────────

    #[test]
    fn row_joins_match_each_window_rows_join() {
        let mut emu = wrapped_line_between_hard_lines();
        let snap = emu.build_snapshot();
        assert_eq!(snap.row_joins.len(), snap.row_offsets.len());
        // The live window holds `klmnopqrst`, `uvwxy` and `Y`: the first two
        // continue the line above them, the last starts a new one.
        assert_eq!(
            &snap.row_joins[..],
            &[
                RowJoin::ContinueLogicalLine,
                RowJoin::ContinueLogicalLine,
                RowJoin::NewLogicalLine
            ]
        );
    }

    #[test]
    fn row_joins_include_the_extra_rows_above_the_window() {
        let mut emu = wrapped_line_between_hard_lines();
        emu.set_requested_scroll_window(0, 2);
        let snap = emu.build_snapshot();
        assert_eq!(snap.window_extra_rows, 2);
        assert_eq!(snap.row_joins.len(), snap.row_offsets.len());
        assert_eq!(
            &snap.row_joins[..],
            &[
                RowJoin::NewLogicalLine,
                RowJoin::NewLogicalLine,
                RowJoin::ContinueLogicalLine,
                RowJoin::ContinueLogicalLine,
                RowJoin::NewLogicalLine
            ]
        );
    }

    #[test]
    fn join_below_window_follows_the_scroll_offset() {
        let mut emu = wrapped_line_between_hard_lines();
        // Live: nothing is below the window.
        assert_eq!(
            emu.build_snapshot().join_below_window,
            RowJoin::NewLogicalLine
        );
        // Scrolled back by two the window is `Z`, `abcdefghij`, `klmnopqrst`
        // and the line continues in `uvwxy` below it.
        emu.set_requested_scroll_offset(2);
        let back = emu.build_snapshot();
        assert_eq!(back.scroll_offset, 2);
        assert_eq!(back.join_below_window, RowJoin::ContinueLogicalLine);
        // Scrolled back by one the row below is `Y`.
        emu.set_requested_scroll_offset(1);
        assert_eq!(
            emu.build_snapshot().join_below_window,
            RowJoin::NewLogicalLine
        );
    }

    #[test]
    fn join_below_window_is_a_new_line_on_the_alternate_screen() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(10, 3, 8, 16);
        emu.handle_incoming_data(b"\x1b[?1049h");
        emu.handle_incoming_data(b"abcdefghijklmnopqrstuvwxy");
        let snap = emu.build_snapshot();
        assert_eq!(snap.active_screen, BufferType::Alternate);
        assert!(snap.row_joins.contains(&RowJoin::ContinueLogicalLine));
        assert_eq!(snap.join_below_window, RowJoin::NewLogicalLine);
    }

    #[test]
    fn clean_snapshots_share_the_row_joins_allocation() {
        let mut emu = wrapped_line_between_hard_lines();
        let first = emu.build_snapshot();
        let second = emu.build_snapshot();
        assert!(Arc::ptr_eq(&first.row_joins, &second.row_joins));
    }

    #[test]
    fn row_joins_follow_a_change_of_the_joins() {
        let mut emu = wrapped_line_between_hard_lines();
        let before = emu.build_snapshot();
        assert!(before.row_joins.contains(&RowJoin::ContinueLogicalLine));

        // Three more lines scroll the wrapped line out of the window.
        emu.handle_incoming_data(b"\r\nA\r\nB\r\nC");
        let after = emu.build_snapshot();

        assert!(!Arc::ptr_eq(&before.row_joins, &after.row_joins));
        let expected: Vec<RowJoin> = emu
            .internal
            .handler
            .buffer()
            .window_row_joins(after.scroll_offset, after.window_extra_rows)
            .collect();
        assert_eq!(&after.row_joins[..], &expected[..]);
        assert_ne!(&after.row_joins[..], &before.row_joins[..]);
    }

    #[test]
    fn row_joins_follow_scrolling_extra_rows_and_a_screen_switch() {
        let mut emu = wrapped_line_between_hard_lines();
        let live = emu.build_snapshot();

        emu.set_requested_scroll_window(0, 2);
        let extended = emu.build_snapshot();
        assert_eq!(extended.row_joins.len(), live.row_joins.len() + 2);
        assert_eq!(&extended.row_joins[2..], &live.row_joins[..]);

        emu.set_requested_scroll_window(2, 0);
        let back = emu.build_snapshot();
        assert_eq!(
            &back.row_joins[..],
            &[
                RowJoin::NewLogicalLine,
                RowJoin::NewLogicalLine,
                RowJoin::ContinueLogicalLine
            ]
        );

        emu.set_requested_scroll_window(0, 0);
        emu.handle_incoming_data(b"\x1b[?1049h");
        let alternate = emu.build_snapshot();
        assert_eq!(alternate.active_screen, BufferType::Alternate);
        assert!(
            alternate
                .row_joins
                .iter()
                .all(|join| *join == RowJoin::NewLogicalLine)
        );
    }

    // ── The on-demand answer ────────────────────────────────────────────

    #[test]
    fn no_answer_is_published_until_one_is_asked_for() {
        let mut emu = wrapped_line_between_hard_lines();
        assert_eq!(
            emu.build_snapshot().resolved_units,
            ResolvedUnits::default()
        );
    }

    #[test]
    fn a_line_that_starts_in_scrollback_resolves_whole_and_carries_the_request_id() {
        let mut emu = wrapped_line_between_hard_lines();
        let snap = emu.build_snapshot();
        let request = UnitRequestId::FIRST.next().next();
        // Clicked on `klmnopqrst`, the window's top row: the line starts in
        // scrollback above the window.
        emu.resolve_selection_unit(
            request,
            UnitRequestSlot::ClickedUnit,
            SelectionUnitKind::Line,
            row(&snap, 2),
            3,
            snap.reflow_latest,
        );
        let answer = emu
            .build_snapshot()
            .resolved_units
            .clicked_unit
            .expect("answered");
        assert_eq!(answer.request, request);
        assert_eq!(answer.kind, SelectionUnitKind::Line);
        assert_eq!(answer.reflow, snap.reflow_latest);
        assert_eq!(
            answer.resolution,
            UnitResolution::Resolved(UnitExtent {
                start: cell(&snap, 1, 0),
                end: cell(&snap, 3, 4),
                text: UnitText::Present
            })
        );
    }

    #[test]
    fn a_line_running_below_a_scrolled_back_window_resolves_whole() {
        let mut emu = wrapped_line_between_hard_lines();
        emu.set_requested_scroll_offset(2);
        let snap = emu.build_snapshot();
        let answer = resolve(&mut emu, SelectionUnitKind::Line, 1, 4);
        assert_eq!(
            answer.resolution,
            UnitResolution::Resolved(UnitExtent {
                start: cell(&snap, 1, 0),
                end: cell(&snap, 3, 4),
                text: UnitText::Present
            })
        );
    }

    #[test]
    fn a_word_resolves_over_the_wraps_the_window_does_not_hold() {
        let mut emu = wrapped_line_between_hard_lines();
        let snap = emu.build_snapshot();
        let answer = resolve(&mut emu, SelectionUnitKind::Word, 2, 3);
        assert_eq!(answer.kind, SelectionUnitKind::Word);
        assert_eq!(
            answer.resolution,
            UnitResolution::Resolved(UnitExtent {
                start: cell(&snap, 1, 0),
                end: cell(&snap, 3, 4),
                text: UnitText::Present
            })
        );
    }

    #[test]
    fn a_unit_wholly_inside_the_window_resolves_inside_it() {
        let mut emu = emulator_with(&["abc def", "x"]);
        let snap = emu.build_snapshot();
        let answer = resolve(&mut emu, SelectionUnitKind::Word, 0, 5);
        assert_eq!(
            answer.resolution,
            UnitResolution::Resolved(UnitExtent {
                start: cell(&snap, 0, 4),
                end: cell(&snap, 0, 6),
                text: UnitText::Present
            })
        );
    }

    #[test]
    fn a_request_of_each_slot_resolved_before_one_snapshot_publishes_both_answers() {
        let mut emu = wrapped_line_between_hard_lines();
        let snap = emu.build_snapshot();
        let clicked = UnitRequestId::FIRST;
        let edge = clicked.next();
        emu.resolve_selection_unit(
            clicked,
            UnitRequestSlot::ClickedUnit,
            SelectionUnitKind::Line,
            row(&snap, 2),
            0,
            snap.reflow_latest,
        );
        emu.resolve_selection_unit(
            edge,
            UnitRequestSlot::MovingEdge,
            SelectionUnitKind::Line,
            row(&snap, 0),
            0,
            snap.reflow_latest,
        );

        let units = emu.build_snapshot().resolved_units;
        let clicked_answer = units.clicked_unit.expect("clicked answer kept");
        let edge_answer = units.moving_edge.expect("edge answer kept");
        assert_eq!(clicked_answer.request, clicked);
        assert_eq!(clicked_answer.slot, UnitRequestSlot::ClickedUnit);
        assert_eq!(edge_answer.request, edge);
        assert_eq!(edge_answer.slot, UnitRequestSlot::MovingEdge);
    }

    #[test]
    fn the_answer_survives_snapshots_until_a_newer_one_replaces_it() {
        let mut emu = wrapped_line_between_hard_lines();
        let first = resolve(&mut emu, SelectionUnitKind::Line, 2, 0);
        // A clean snapshot, then one after more output, still carry it.
        assert_eq!(
            emu.build_snapshot().resolved_units.clicked_unit,
            Some(first)
        );
        emu.handle_incoming_data(b"\r\nQ");
        assert_eq!(
            emu.build_snapshot().resolved_units.clicked_unit,
            Some(first)
        );

        let snap = emu.build_snapshot();
        let newer = UnitRequestId::FIRST.next();
        emu.resolve_selection_unit(
            newer,
            UnitRequestSlot::ClickedUnit,
            SelectionUnitKind::Word,
            row(&snap, 0),
            0,
            snap.reflow_latest,
        );
        let replaced = emu
            .build_snapshot()
            .resolved_units
            .clicked_unit
            .expect("answered");
        assert_eq!(replaced.request, newer);
        assert_ne!(replaced, first);
    }

    #[test]
    fn a_request_numbered_before_a_reflow_resolves_the_same_text() {
        let mut emu = wrapped_line_between_hard_lines();
        let before = emu.build_snapshot();
        // Narrower: the 25-character line now wraps over five rows.
        let _ = emu.set_win_size(5, 3, 8, 16);
        emu.resolve_selection_unit(
            REQUEST,
            UnitRequestSlot::ClickedUnit,
            SelectionUnitKind::Line,
            row(&before, 2),
            3,
            before.reflow_latest,
        );
        let after = emu.build_snapshot();
        let answer = after.resolved_units.clicked_unit.expect("answered");
        assert_eq!(answer.reflow, after.reflow_latest);
        assert!(answer.reflow > before.reflow_latest, "setup: it reflowed");
        let UnitResolution::Resolved(extent) = answer.resolution else {
            panic!("the cell survives the reflow: {answer:?}");
        };
        assert_eq!(
            emu.extract_selection_text(
                extent.start.row,
                extent.start.col,
                extent.end.row,
                extent.end.col,
                SelectionShape::Linear,
            ),
            "abcdefghijklmnopqrstuvwxy"
        );
    }

    #[test]
    fn a_request_whose_row_was_erased_is_answered_as_gone() {
        let mut emu = wrapped_line_between_hard_lines();
        let snap = emu.build_snapshot();
        emu.handle_incoming_data(b"\x1b[3J");
        emu.resolve_selection_unit(
            REQUEST,
            UnitRequestSlot::ClickedUnit,
            SelectionUnitKind::Line,
            row(&snap, 0),
            0,
            snap.reflow_latest,
        );
        let answer = emu
            .build_snapshot()
            .resolved_units
            .clicked_unit
            .expect("answered");
        assert_eq!(answer.request, REQUEST);
        assert_eq!(answer.resolution, UnitResolution::Gone);
    }

    #[test]
    fn a_request_numbered_in_a_generation_the_log_forgot_is_answered_as_gone() {
        let mut emu = wrapped_line_between_hard_lines();
        let before = emu.build_snapshot();
        let _ = emu.set_win_size(5, 3, 8, 16);
        let after = emu.build_snapshot();
        emu.acknowledge_reflow(after.reflow_latest);
        // A row that exists now, claimed to be numbered in the generation the
        // acknowledged log no longer reaches back to: it names unknown text.
        emu.resolve_selection_unit(
            REQUEST,
            UnitRequestSlot::ClickedUnit,
            SelectionUnitKind::Line,
            row(&after, 2),
            0,
            before.reflow_latest,
        );
        let answer = emu
            .build_snapshot()
            .resolved_units
            .clicked_unit
            .expect("answered");
        assert_eq!(answer.resolution, UnitResolution::Gone);
    }

    #[test]
    fn an_all_blank_line_resolves_to_its_first_cell() {
        let mut emu = emulator_with(&["x", "          ", "y"]);
        let snap = emu.build_snapshot();
        let answer = resolve(&mut emu, SelectionUnitKind::Line, 1, 4);
        assert_eq!(
            answer.resolution,
            UnitResolution::Resolved(UnitExtent {
                start: cell(&snap, 1, 0),
                end: cell(&snap, 1, 0),
                text: UnitText::Blank
            })
        );
    }
}
