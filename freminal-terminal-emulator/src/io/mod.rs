// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

pub mod child_exit_status;
pub use child_exit_status::ChildExitStatus;
pub mod gui_reply;
pub use gui_reply::{
    GuiReply, KittyClipboardReadOutcome, KittyClipboardStatus, KittyClipboardTypeData,
    KittyMimeListing, Osc99CloseTracking, WindowStateReport,
};
pub mod pane_spawn_env;
pub use pane_spawn_env::{PaneProgram, PaneSpawnEnv};
mod pane_teardown;
pub mod pty;
#[cfg(unix)]
mod reader_wake;
pub use pty::{FreminalPtyInputOutput, PtySpawnConfig, ReplyQueue};
pub mod shell_features;
pub use shell_features::SudoTerminfo;
pub mod spawn_failure;
pub use spawn_failure::{SpawnFailure, SpawnFailureReason, SpawnedProgramKind};
pub mod term_program_env;
pub use term_program_env::TermProgramEnv;

// Re-export the shared PTY I/O types from freminal-common so that all crates
// can use the same definitions without creating a circular dependency.
pub use freminal_common::pty_write::{FreminalTerminalSize, PtyWrite};

use std::sync::Arc;

use freminal_buffer::buffer::HistoryEpoch;
use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::buffer_states::url_detection::UrlDetection;
use freminal_common::buffer_states::{
    row_number::RowNumber, tchar::TChar, word_characters::WordCharacters,
};
use freminal_common::themes::SharedTheme;

use crate::reflow_log::ReflowGeneration;
use crate::snapshot::{BufferExtent, OutputGeneration};

pub struct PtyRead {
    pub buf: Vec<u8>,
    pub read_amount: usize,
}

/// How many [`PtyRead`]s the channel from a pane's reader thread to its
/// consumer holds: 256 reads.
///
/// That is at most 1 MiB, since each read fills up to the reader's 4096-byte
/// buffer. The capacity counts reads, not bytes, so line-at-a-time output fills
/// it with a few kilobytes.
///
/// The channel is bounded so that a consumer that stops receiving stops the
/// program too. While the pane's output is held (a file-transfer packet that is
/// partly applied, or an image-file request waiting for the user) the consumer
/// does not receive, and the reader, blocked in `send` on the full channel,
/// stops reading the terminal; its kernel buffer then fills and the program
/// blocks in `write`. Queued without a bound, `cat /dev/zero` after a held
/// command would grow memory for as long as the hold lasts.
///
/// The number is just under four of the GUI consumer's batches: a batch is the
/// read the consumer waits for plus up to 64 more it takes without waiting, 65
/// in all. The reader can therefore queue several whole batches ahead while the
/// consumer parses one. It is not one batch: the consumer takes reads one at a
/// time and frees a slot as it goes, and with a queue of 64 reads (one less than
/// a batch) the reader and the consumer wait on each other more often. A `seq`
/// flood ran 5.5% slower at the median than with the unbounded channel at 64,
/// with one sample four times slower, and 2.8% slower at 256. A held pane costs
/// 1 MiB at most, and the kernel's terminal buffering (a few kilobytes in the
/// line discipline, more in the flip buffers) is what fills next, so the program
/// blocks soon after the channel is full. In a flood the old unbounded channel
/// kept growing, since parsing is slower than reading; the bound moves that
/// excess out of freminal's memory and into the program's `write`.
///
/// A reader blocked in `send` cannot see the pane's close wake (the wake is a
/// readiness wait before each read); it ends because the receiver is dropped,
/// which fails the send. Every owner of the receiver must therefore drop it
/// when the pane ends, and none may hold it while waiting for the reader.
pub const PTY_READ_QUEUE_CAPACITY: usize = 256;

/// The channel a pane's reader thread sends its reads on and its consumer
/// receives them from, bounded to [`PTY_READ_QUEUE_CAPACITY`].
#[must_use]
pub fn pty_read_channel() -> (
    crossbeam_channel::Sender<PtyRead>,
    crossbeam_channel::Receiver<PtyRead>,
) {
    crossbeam_channel::bounded(PTY_READ_QUEUE_CAPACITY)
}

/// The `end_col` of an [`InputEvent::ExtractSelection`] that takes its last row
/// to that row's own end, whatever width the row is stored at. A column switch
/// can leave history rows wider than the screen.
pub const END_OF_ROW: usize = usize::MAX;

/// The geometry of a text selection.
///
/// Carried on the input channel with [`InputEvent::ExtractSelection`] so the
/// PTY thread extracts the same text the GUI highlights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SelectionShape {
    /// A stream selection: from the anchor to the end in reading order, with
    /// every row between the two endpoints taken whole.
    #[default]
    Linear,
    /// A rectangular selection: the block between the two corners, covering
    /// the same column range on every row.
    Block,
}

/// Where a scroll request from the GUI wants the view to be.
///
/// A distance from the live bottom would land on a different row whenever
/// output arrives between the snapshot the GUI computed it from and the moment
/// the PTY thread applies it, so a scrolled-back target names the row instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollTarget {
    /// The live view: the newest rows, following output.
    LiveBottom,
    /// A scrolled-back view whose first row is `row`.
    TopRow {
        /// The row's logical number in the snapshot the request was computed
        /// from.
        row: RowNumber,
        /// The reflow generation `row` was numbered in. The PTY thread follows
        /// the row through every reflow after it to find where the text went.
        numbered_in: ReflowGeneration,
        /// The history `row` was taken from. If the scrollback was erased, the
        /// terminal reset or the screen switched since, the row names nothing
        /// and the PTY thread puts the view at the live bottom.
        history: HistoryEpoch,
    },
}

/// What a double or triple click selects around the clicked cell.
///
/// Carried on the input channel with [`InputEvent::ResolveSelectionUnit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelectionUnitKind {
    /// A run of word characters, continued over soft wraps.
    Word,
    /// The whole logical line: every row joined by a soft wrap.
    Line,
}

/// Which of the two questions a [`InputEvent::ResolveSelectionUnit`] request
/// asks, and so which answer it supersedes.
///
/// A selection can have one request of each slot outstanding at once: the
/// unit the user clicked, and the unit under the pointer the edge of a drag is
/// moving over. The emulator keeps the newest answer of each slot, so a request
/// of one slot never overwrites the other slot's answer, however the two are
/// batched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnitRequestSlot {
    /// The unit of the click that began the selection.
    ClickedUnit,
    /// The unit under the pointer, for the edge a drag is moving.
    MovingEdge,
}

/// Names one [`InputEvent::ResolveSelectionUnit`] request so the answer in a
/// snapshot can be matched to the click that asked.
///
/// The GUI allocates ids, one counter per pane, and never reuses one: an
/// answer whose id is not the pending one is stale and is ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UnitRequestId(u64);

impl UnitRequestId {
    /// The first id a counter hands out.
    pub const FIRST: Self = Self(0);

    /// The id after this one.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// Events sent from the GUI thread to the PTY processing thread.
///
/// The GUI sends these through a `crossbeam_channel::Sender<InputEvent>`.
/// The PTY thread receives them in its `select!` loop alongside `PtyRead`.
#[derive(Debug, Clone)]
pub enum InputEvent {
    /// Typed keys and pasted or inserted text, written to the PTY.
    ///
    /// Typing goes to the live bottom, where the cursor is, so the PTY thread
    /// returns a scrolled-back view there before writing these bytes.
    Key(Vec<u8>),
    /// Bytes the pointer produced for the child: mouse reports, and the
    /// alternate screen's wheel converted to arrow keys.
    ///
    /// Written to the child like [`InputEvent::Key`], but they are not typing,
    /// so they leave a scrolled-back view where it is.
    PointerInput(Vec<u8>),
    /// Key bytes that are not typing: a key release, or a modifier key pressed,
    /// repeated or released on its own, which the kitty keyboard protocol
    /// reports.
    ///
    /// Written to the child like [`InputEvent::Key`], but releasing Shift after
    /// scrolling back is not an act of typing, so they leave a scrolled-back
    /// view where it is.
    KeyReport(Vec<u8>),
    /// New terminal dimensions in character cells and font pixel size.
    ///
    /// Fields: `(width_chars, height_chars, font_pixel_width, font_pixel_height)`.
    /// The pixel dimensions are needed by the PTY consumer thread to build the
    /// correct `PtyWrite::Resize(FreminalTerminalSize { … })` payload.
    Resize(usize, usize, usize, usize),
    /// Window focus gained (`true`) or lost (`false`).
    FocusChange(bool),
    /// Desired scroll window: the row the view should start at (or the live
    /// view) plus extra rows to flatten above the visible window.
    ///
    /// Sent by the GUI when the user scrolls up/down on the primary screen, or
    /// when command-block folds in the visible window change. The PTY thread
    /// resolves `target` against the buffer as it is when the event arrives,
    /// and uses the result and `extra_rows` when building the next snapshot so
    /// the flattened window covers `term_height + extra_rows` rows (the extra
    /// rows sit above the normal visible window).
    ///
    /// `extra_rows` is `0` in the common case (no folds in view). It only
    /// moves the top of the flatten window; the live bottom, `show_cursor`,
    /// and scroll position are unaffected.
    ScrollView {
        target: ScrollTarget,
        extra_rows: usize,
    },
    /// The user selected a new color theme in the Settings Modal.
    ///
    /// The PTY thread updates `handler.set_theme()` so subsequent snapshots
    /// carry the new palette. Carrying it never copies the palette.
    ThemeChange(SharedTheme),
    /// The terminal's effective colour scheme (the configured `[theme] mode`,
    /// or the OS preference when that mode is `auto`).
    ///
    /// Sent when a pane starts and whenever the effective scheme may have
    /// changed.  The PTY thread answers `CSI ? 996 n` from it and, when the
    /// application has set `?2031`, reports an actual change unprompted.
    ColorSchemeUpdate(ColorScheme),
    /// Request the full buffer content (scrollback + visible) for search.
    ///
    /// The PTY thread concatenates `scrollback_chars` and `visible_chars`
    /// into a single `Vec<TChar>` and sends it back through the dedicated
    /// search buffer response channel.  The GUI caches this and runs search
    /// across the complete history rather than just the visible window.
    RequestSearchBuffer,
    /// Enable or disable auto-detection of plain URLs in terminal output.
    ///
    /// Sent by the Settings Modal when the user toggles `auto_detect_urls`
    /// in the UI tab.  The PTY thread forwards this to the buffer via
    /// `Buffer::set_url_detection`, which invalidates the row flatten
    /// cache so subsequent snapshots carry the updated detection state.
    AutoDetectUrls(UrlDetection),
    /// Replace the rule a double-click uses to decide which characters belong
    /// to a word.
    ///
    /// Sent when a pane starts and when Settings Apply or a config reload
    /// changes `[selection] word_characters` or `word_characters_forward`. The
    /// PTY thread stores it in the buffer through
    /// `Buffer::set_word_characters`; the next snapshot publishes the same
    /// `Arc`, so the GUI's walk inside its window applies the rule the
    /// buffer's whole-word walk does.
    WordCharactersChange(Arc<WordCharacters>),
    /// Request text extraction from the full buffer for clipboard copy.
    ///
    /// Rows are stable logical [`RowNumber`]s and columns are
    /// 0-indexed, so the request names the same text however many rows were
    /// evicted between the GUI forming it and the PTY thread serving it. The
    /// PTY thread resolves the rows against its buffer (a start row that has
    /// been evicted clamps to the oldest retained row) and sends the extracted
    /// text back through a dedicated clipboard response channel.
    ExtractSelection {
        start_row: RowNumber,
        start_col: usize,
        end_row: RowNumber,
        end_col: usize,
        /// The reflow generation the request's row numbers are in. The PTY
        /// thread translates them through any later reflows before
        /// extracting, so a resize that lands between the GUI forming the
        /// request and the PTY thread serving it does not change the text.
        reflow: ReflowGeneration,
        /// With [`SelectionShape::Block`] the selection is a rectangular
        /// block: every row from `start_row` to `end_row` is extracted between
        /// `start_col` and `end_col` (the same column range on each row).
        shape: SelectionShape,
    },
    /// Resolve a double or triple click's unit over the whole buffer.
    ///
    /// The GUI sends it when the unit it computed inside the snapshot window
    /// reaches the window's edge across a soft wrap, so rows it does not hold
    /// (scrollback above, rows below a scrolled-back view) are part of it. The
    /// PTY thread carries the cell through any reflow since `reflow`, resolves
    /// the unit, and the next snapshot carries the answer in
    /// [`TerminalSnapshot::resolved_units`](crate::snapshot::TerminalSnapshot::resolved_units),
    /// in the answer of `slot`.
    ResolveSelectionUnit {
        /// Names the request; the answer carries it back.
        request: UnitRequestId,
        /// The answer this request replaces: only the newest answer of each
        /// slot is kept.
        slot: UnitRequestSlot,
        /// Resolve a word or a whole line.
        kind: SelectionUnitKind,
        /// The clicked cell's stable row number.
        row: RowNumber,
        /// The clicked cell's column (0-indexed).
        col: usize,
        /// The reflow generation `row` is numbered in.
        reflow: ReflowGeneration,
    },
    /// Erase the scrollback buffer. The screen's text stays, except a sized-text
    /// block reaching from the scrollback onto it, which is erased whole.
    ///
    /// Triggered by the `ClearScrollback` `KeyAction`. The PTY thread calls
    /// `TerminalEmulator::clear_scrollback`, which erases the scrollback,
    /// resets the requested scroll offset to 0 and advances the output
    /// generation, so that whoever holds a copy of the buffer's text knows it
    /// is out of date. The GUI must also reset its local
    /// `ViewState::scroll_offset` so the next frame renders from the live view:
    /// the scrollback it was scrolled into is gone.
    ClearScrollback,
    /// Reset the terminal to its power-on state.
    ///
    /// Triggered by the `ResetTerminal` `KeyAction` and its menu entry. The
    /// PTY thread handles it exactly as if the child had sent `ESC c` (RIS),
    /// so every mode and screen is reset the way an in-band reset resets it.
    /// Nothing is written back to the child.
    ResetTerminal,
    /// Keep the pane open although its program has ended and it was to close.
    ///
    /// Sent when the user declines to close the window along with its last
    /// pane. The PTY thread shows how the program ended, as it does at once
    /// for a pane started with `--hold`. It does so once: a pane that already
    /// shows it, or whose program still runs, ignores this.
    KeepEndedPane,
    /// The user changed the cursor shape/blink Settings while a pane was
    /// already running.
    ///
    /// Sent by the Settings Modal when `cursor.shape` / `cursor.blink`
    /// change on Apply (or a config reload). The PTY thread calls
    /// `handler.set_configured_cursor_visual_style()`, exactly like the
    /// initial seed applied at pane-spawn time: it sets the current style and
    /// the configured baseline RIS and DECSTR restore. A program's own
    /// subsequent DECSCUSR / `XTCBlink` request still takes over the current
    /// style normally afterward.
    CursorConfigChange(freminal_common::cursor::CursorVisualStyle),
    /// The host-dependent capability facts changed while a pane was already
    /// running.
    ///
    /// Sent by the GUI when a config change alters what the host can do (for
    /// example the OSC 99 routing). The PTY thread calls
    /// `handler.set_host_capabilities()`, exactly like the initial seed applied
    /// at pane-spawn time. It changes nothing visible, so it requests no
    /// repaint.
    HostCapabilitiesChange(freminal_common::host_capabilities::HostCapabilities),
    /// The background transparency settings (the window `background_opacity`
    /// and the configured transparent background colours) changed while a pane
    /// was already running.
    ///
    /// Sent by the GUI on a Settings preview, on Apply and on a config reload.
    /// The PTY thread calls `handler.set_background_transparency()`, exactly
    /// like the initial seed applied at pane-spawn time. The handler uses them
    /// to answer an `OSC 21` query of a transparent background colour (one
    /// whose opacity follows the window reports the window opacity, and a slot
    /// a program has not changed reports the configured colour), and to resolve
    /// the transparent colours the next snapshot carries to the renderer. The
    /// resolved list can change what is drawn, so this event requests a repaint
    /// to wake the pane. A NaN opacity is ignored and any other is clamped to
    /// `0.0..=1.0`. Boxed because the colour list alone is larger than the
    /// size every other variant fits in.
    BackgroundTransparencyChange(Box<freminal_common::colors::BackgroundTransparency>),
    /// The password that lets a file transfer skip its confirmation prompt
    /// changed (or was cleared, `None`) while a pane was already running.
    ///
    /// Sent by the GUI when a config change alters
    /// `[security] kitty_file_transfer_password`. The PTY thread calls
    /// `handler.set_file_transfer_password()`, exactly like the initial seed
    /// applied at pane-spawn time. It is kept out of
    /// [`InputEvent::HostCapabilitiesChange`] because that value is `Copy` and
    /// logged; the password's `Debug` output is redacted. It changes nothing
    /// visible, so it requests no repaint.
    FileTransferBypassChange(Option<freminal_common::config::FileTransferPassword>),
    /// A reply only the GUI can produce (window geometry, title, clipboard,
    /// OSC 99 reports), carried as data so the PTY thread frames it in the
    /// application's S8C1T mode.
    ///
    /// The PTY thread serialises it with `TerminalEmulator::write_gui_reply`.
    /// It writes only to the child fd, so it requests no repaint, and it is not
    /// recorded to FREC.
    Reply(GuiReply),
    /// The GUI has translated its row anchors through every reflow up to and
    /// including this generation; the PTY thread drops those entries from the
    /// reflow log.
    ///
    /// Sent on the same input channel as [`InputEvent::Resize`], so it is
    /// ordered with resizes: the resize coalescer collapses only a run of
    /// consecutive resizes and never moves another event across one. It is
    /// emulator bookkeeping rather than a write to the child, so it is handled
    /// even after the child has ended, and it changes nothing visible, so it
    /// requests no repaint.
    ReflowApplied(ReflowGeneration),
    /// The answer to a protocol consent request the emulator made
    /// ([`WindowManipulation::RequestConsent`]), keyed by the request's id: the
    /// user's decision, or the reason no prompt was shown.
    ///
    /// Sent on the requesting pane's channel only. The PTY thread hands it to
    /// the emulator, which ignores (and logs) an id it is not waiting for. It
    /// changes nothing visible, so it requests no repaint.
    ///
    /// [`WindowManipulation::RequestConsent`]: freminal_common::buffer_states::window_manipulation::WindowManipulation::RequestConsent
    Consent {
        /// The id of the request being answered.
        id: freminal_common::buffer_states::consent::ConsentId,
        /// How the request was settled.
        answer: freminal_common::buffer_states::consent::ConsentAnswer,
    },
}

// `InputEvent` travels on the per-keystroke input channel, so it must not grow.
const _: () = assert!(size_of::<InputEvent>() <= 56);

/// The full buffer as one `TChar` corpus, tagged with the rows it was cut from.
///
/// The PTY thread's reply to [`InputEvent::RequestSearchBuffer`].
///
/// Corpus row `i` (the `i`th `NewLine`-separated row) is buffer row
/// `extent.row_base + i`. The GUI uses that to store matches as stable
/// logical row numbers, and compares `extent` with the live snapshot's
/// [`crate::snapshot::TerminalSnapshot::extent`] to tell a stale reply from a
/// current one.
#[derive(Debug, Clone)]
pub struct SearchCorpus {
    /// The buffer rows this corpus covers.
    pub extent: BufferExtent,
    /// The buffer's output generation when the corpus was cut.
    pub output_generation: OutputGeneration,
    /// How long the PTY thread took to cut it, which paces the next request.
    pub cut_cost: std::time::Duration,
    /// The newest reflow generation at the moment the corpus was cut.
    ///
    /// Row numbers in the corpus are those of the buffer after that reflow
    /// (or a splice that renumbered rows). A consumer that has already applied
    /// a newer generation holds anchors numbered from after a renumbering this
    /// corpus predates, and must not accept it.
    pub reflow: ReflowGeneration,
    /// Scrollback followed by the visible window, rows separated by
    /// [`TChar::NewLine`].
    pub chars: Vec<TChar>,
    /// One column span per entry of `chars`: 1 for a narrow cell, 2 for a
    /// wide cell head, and 0 at each [`TChar::NewLine`].
    ///
    /// Continuation cells are not entries of `chars`, so they have no entry
    /// here either.
    pub widths: Vec<u8>,
    /// Resolves the `TChar::Cluster` cells in `chars` to text.
    ///
    /// Taken in the same call that cut `chars`, so it resolves every id in the
    /// corpus however far the live table has since moved on.
    pub clusters: freminal_common::buffer_states::cluster_table::ClusterTableView,
}

/// Commands sent from the PTY processing thread to the GUI thread.
///
/// The PTY thread sends these through a `crossbeam_channel::Sender<WindowCommand>`
/// when the terminal program requests window-level operations.  The GUI drains
/// them at the start of each `update()` call via non-blocking `try_recv()`.
///
/// No call sites are wired up yet — this is a type definition only.
#[derive(Debug, Clone)]
pub enum WindowCommand {
    /// A viewport-level command that the GUI should execute via
    /// `ctx.send_viewport_cmd(…)`.
    Viewport(freminal_common::buffer_states::window_manipulation::WindowManipulation),
    /// A query that requires the GUI to read viewport geometry and write a
    /// reply back to the PTY thread as an `InputEvent::Reply` carrying a
    /// [`GuiReply`] (sent on the pane's `input_tx`).
    Report(freminal_common::buffer_states::window_manipulation::WindowManipulation),
}

#[cfg(test)]
mod tests {
    use super::InputEvent;
    use freminal_common::config::FileTransferPassword;

    #[test]
    fn file_transfer_bypass_change_debug_never_shows_the_password() {
        let event = InputEvent::FileTransferBypassChange(FileTransferPassword::new(
            "marker-pw-1234".to_owned(),
        ));
        let rendered = format!("{event:?}");
        assert!(!rendered.contains("marker-pw-1234"), "leaked: {rendered}");
        assert!(rendered.contains("<redacted>"));

        let cleared = format!("{:?}", InputEvent::FileTransferBypassChange(None));
        assert!(cleared.contains("None"));
    }
}
