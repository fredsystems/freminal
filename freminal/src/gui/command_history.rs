// Copyright (C) 2026 Fred Clausen
//
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Quick Command History Palette.
//!
//! A modal overlay anchored inside the focused pane that presents a
//! filter-and-select list over the union of:
//!
//! - The **shell-history seed** (bash / zsh / fish) loaded once per pane
//!   spawn by [`crate::gui::shell_history`].  Capped at
//!   [`crate::gui::shell_history::HISTORY_SEED_CAP`] entries.
//! - The **live recent commands** captured via OSC 133
//!   (`Pane::recent_commands`), together with the GUI-side text cache
//!   (`Pane::command_texts`) populated at finish time.
//!
//! On Enter, the selected entry's command text is sent to the pane as
//! keyboard input via the existing `InputEvent::Key` channel.  The text
//! is sent **without** a trailing `\n` so the user reviews and presses
//! Enter themselves -- matching the wezterm / iTerm2 Recall convention.
//!
//! ## The list
//!
//! The filter field, the highlight, the keys and the rows are
//! `select_list`'s, shared with the layout picker and the preset list: the
//! filter is a case-insensitive substring match, and the highlight and a
//! pointer click stay with their command when the list changes under them.
//! The palette supplies the overlay it sits in and what a row holds.
//!
//! An entry is known by its text, which is unique because [`merge_entries`]
//! drops repeated commands.
//!
//! ## Live-entry text extraction
//!
//! The PTY thread owns the buffer and only publishes a visible-window
//! snapshot to the GUI.  Live `CommandBlock`s reference buffer-absolute
//! rows that may have scrolled into scrollback, so the GUI cannot
//! synchronously read arbitrary command text on demand.
//!
//! The chosen approach: at command-finish
//! time the GUI extracts the command text from the **then-current
//! snapshot** -- the block just finished, so its rows are still in the
//! visible window with overwhelming probability -- and caches the
//! result in `Pane::command_texts`.  Blocks whose text cannot be
//! extracted (rare race: the command produced enough output to scroll
//! its own input row out of the visible window before the GUI drained
//! the event) are simply absent from the palette's live half; seed
//! entries continue to surface normally.

use std::collections::HashMap;
use std::collections::VecDeque;
use std::ffi::OsString;

use crossbeam_channel::Sender;
use egui::{self, Align2, Area, Frame, Order, Pos2, Rect, Ui};
use freminal_common::buffer_states::cluster_table::ClusterLookup;
use freminal_common::buffer_states::command_block::{CommandBlock, CommandBlockId, CommandStatus};
use freminal_common::buffer_states::tchar::TChar;
use freminal_terminal_emulator::io::InputEvent;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use tracing::{debug, error, trace, warn};

use super::command_blocks::BlockRows;
use super::panes::{Pane, PaneId, PaneInputGate};
use super::select_list::{
    ListInput, ListItem, ListOutcome, ListWindow, RowKey, RowLimit, show_list_content,
};
use super::view_state::CommandHistoryState;
use super::window_overlay::PaneSurface;

/// Cap on the number of entries listed.
///
/// The cap is applied after the filter: the user refines the query to reach
/// further matches.
pub const MAX_VISIBLE_ENTRIES: usize = 200;

/// The palette's list.
const LIST: ListWindow = ListWindow {
    title: "Command history",
    list_id: "command_history_list",
    footer: "Enter: insert (no Enter sent)   Esc: close   ↑/↓: navigate",
    notes: &[],
    row_limit: RowLimit::Capped(MAX_VISIBLE_ENTRIES),
};

/// What the palette's entries are made from. See [`merge_entries`].
#[derive(Debug, Clone, Copy)]
pub struct HistorySources<'a> {
    /// The shell-history seed, oldest first, if one has loaded.
    pub seed: Option<&'a Vec<String>>,
    /// The pane's finished commands, oldest first.
    pub recent: &'a VecDeque<CommandBlock>,
    /// The text of each of those commands that could be read.
    pub texts: &'a HashMap<CommandBlockId, String>,
}

/// One row in the palette's list.
///
/// `text` is the canonical command string, used for display, for filtering,
/// as the entry's identity and as what is sent to the pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    /// The command text that will be sent to the pane on Enter.
    pub text: String,
    /// Provenance + per-entry metadata used for rendering.
    pub kind: EntryKind,
}

/// Where a `PaletteEntry` came from, plus render-time metadata.
///
/// Seed entries render plain (text only).  Live entries render with
/// the exit-code status badge so the user can tell at a glance whether
/// the previous invocation succeeded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    /// Entry came from the shell-history seed file.  No status / timestamp.
    Seed,
    /// Entry came from a live OSC 133 `CommandBlock`.  Carries the
    /// block's stable id (for future cross-frame correlation) and the
    /// derived [`CommandStatus`] for rendering.
    Live {
        /// Stable block id.  Useful for commit 3 polish (e.g. jump
        /// from a palette entry to its on-screen position).
        id: CommandBlockId,
        /// Derived exit-code status.
        status: CommandStatus,
    },
}

/// Action returned by [`show_command_history_palette`] each frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    /// No user action this frame.
    None,
    /// The user pressed Escape or clicked the close button.  The caller
    /// should close the modal.
    Close,
    /// The user selected an entry (Enter or click).  The carried
    /// `String` is the command text to send to the pane.
    Submit(String),
}

impl ListItem for PaletteEntry {
    fn label(&self) -> &str {
        &self.text
    }

    fn key(&self) -> RowKey {
        // Unique among the entries: `merge_entries` keeps one per text.
        RowKey::Named(OsString::from(&self.text))
    }
}

// ---------------------------------------------------------------------------
//  Text extraction from a snapshot
// ---------------------------------------------------------------------------

/// Extract the command text for a finished `CommandBlock` from a
/// snapshot's visible window.
///
/// Returns `None` when:
///
/// - the block has no `command_start_row` (OSC 133 B never fired), or
/// - the block has no `output_start_row` (OSC 133 C never fired), or
/// - the row range `[command_start_row, output_start_row)` lies wholly
///   or partially outside the snapshot's visible window (i.e. the rows
///   have already scrolled into scrollback by the time this is called).
///
/// The returned string is trimmed of leading and trailing ASCII
/// whitespace.  Multi-row commands are joined with single spaces in
/// place of internal newlines so the palette displays them compactly.
#[must_use]
pub fn extract_command_text(snap: &TerminalSnapshot, block: &CommandBlock) -> Option<String> {
    // The block stores logical row numbers; resolve them to the snapshot's
    // buffer-absolute indices (a block whose prompt row was evicted is gone).
    let block_rows = BlockRows::resolve(block, snap.row_base)?;
    let cmd_start_buf = block_rows.command_start?;
    let cmd_end_buf = block_rows.output_start?;
    if cmd_end_buf < cmd_start_buf {
        trace!(
            "extract_command_text: degenerate row range {cmd_start_buf}..{cmd_end_buf} -- skipping"
        );
        return None;
    }

    // Compute the buffer-absolute row of screen row 0.
    //
    // visible window covers
    //   [total_rows - height - scroll_offset, total_rows - scroll_offset)
    // in buffer-absolute coordinates.  `saturating_sub` keeps things
    // sensible before any scrollback has accumulated.
    let visible_top_buf = snap
        .total_rows
        .saturating_sub(snap.height)
        .saturating_sub(snap.scroll_offset);
    let visible_bottom_buf = visible_top_buf.saturating_add(snap.height);

    // Both endpoints must be inside the visible window.  We need at
    // least one row of text (cmd_end_buf may equal cmd_start_buf when
    // the user pressed Enter on an empty line; we still want to skip
    // those cleanly via the trim below rather than emit an empty entry).
    if cmd_start_buf < visible_top_buf || cmd_end_buf > visible_bottom_buf {
        return None;
    }

    let screen_start = cmd_start_buf - visible_top_buf;
    let screen_end = cmd_end_buf - visible_top_buf;
    // A zero-length row range yields no text -- skip rather than emit "".
    if screen_start == screen_end {
        return None;
    }

    let mut out = String::new();
    for screen_row in screen_start..screen_end {
        let row_start = *snap.row_offsets.get(screen_row)?;
        let row_end = snap
            .row_offsets
            .get(screen_row + 1)
            .copied()
            .unwrap_or(snap.visible_chars.len());
        if row_end <= row_start || row_end > snap.visible_chars.len() {
            continue;
        }
        // Per-row text first goes into a scratch buffer so we can trim
        // leading/trailing whitespace before joining.  Without this, a
        // continuation row indented for visual alignment would carry
        // its indent into the palette display as extra spaces after
        // the joiner.
        let mut row_text = String::new();
        append_row_text(
            &snap.visible_chars[row_start..row_end],
            &snap.clusters,
            &mut row_text,
        );
        let trimmed_row = row_text.trim();
        if !trimmed_row.is_empty() {
            if !out.is_empty() {
                // Collapse internal newlines to a single space so
                // multi-line commands display compactly in the
                // palette list.
                out.push(' ');
            }
            out.push_str(trimmed_row);
        }
    }

    let trimmed = out.trim().to_owned();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Append the textual content of one snapshot row's `TChar` slice into
/// `out`.  Stops at the first `NewLine` (which terminates the row in
/// the flat buffer) and silently skips invalid UTF-8 cells.
fn append_row_text(row: &[TChar], clusters: &impl ClusterLookup, out: &mut String) {
    for tc in row {
        if matches!(tc, TChar::NewLine) {
            break;
        }
        if let Ok(text) = std::str::from_utf8(tc.as_bytes_with(clusters)) {
            out.push_str(text);
        }
    }
}

// ---------------------------------------------------------------------------
//  Entry merging
// ---------------------------------------------------------------------------

/// Merge the live recent commands with the shell-history seed into a
/// single de-duplicated, **most-recent-first** entry list.
///
/// **Ordering:** the most recently run command appears first.
/// Live OSC 133 entries are emitted newest-first (this session's
/// commands), followed by the shell-history seed newest-first.  This
/// matters for more than aesthetics: the rendered list is capped at
/// [`MAX_VISIBLE_ENTRIES`], and the seed can hold up to
/// [`crate::gui::shell_history::HISTORY_SEED_CAP`] entries.  With the
/// old oldest-first ordering, the cap sliced off the tail where this
/// session's live commands lived, so a command just typed never
/// appeared in the unfiltered list (it surfaced only when searched for,
/// because filtering scans the whole list before the cap is applied).
/// Newest-first puts recent commands at the top, inside the cap, and
/// pairs with the palette opening on its first row.
///
/// **De-duplication:** dedup is global by command text, first
/// occurrence wins.  Because live entries are walked before seed
/// entries, the most-recent (live) variant of a repeated command is the
/// one kept -- it carries the exit-code badge the seed lacks -- and a
/// command that was both run this session and present in the history
/// file appears exactly once, near the top, rather than twice.  This
/// also subsumes the previous `HISTCONTROL=ignoredups`-style collapse of
/// back-to-back duplicates.
///
/// `seed` is the optional shell-history seed (`None` = loader thread
/// has not finished yet, or the shell has no recognised history file);
/// it is stored oldest-first, so it is iterated in reverse here.
/// `recent` is the pane's live `recent_commands` ring buffer (stored
/// oldest-first, also iterated in reverse).  `texts` is the per-pane
/// text cache keyed by [`CommandBlockId`]; live entries without a cache
/// hit are dropped (their text could not be extracted from the snapshot
/// at finish time).
#[must_use]
pub fn merge_entries(
    seed: Option<&Vec<String>>,
    recent: &VecDeque<CommandBlock>,
    texts: &HashMap<CommandBlockId, String>,
) -> Vec<PaletteEntry> {
    let mut out: Vec<PaletteEntry> = Vec::new();
    let mut seen_texts: std::collections::HashSet<String> = std::collections::HashSet::new();

    // Live entries first, newest-first (the ring is stored oldest-first).
    for block in recent.iter().rev() {
        let Some(text) = texts.get(&block.id) else {
            continue;
        };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !seen_texts.insert(trimmed.to_owned()) {
            continue;
        }
        out.push(PaletteEntry {
            text: trimmed.to_owned(),
            kind: EntryKind::Live {
                id: block.id,
                status: block.status(),
            },
        });
    }

    // Then the shell-history seed, newest-first (stored oldest-first).
    if let Some(seed_vec) = seed {
        for cmd in seed_vec.iter().rev() {
            let trimmed = cmd.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !seen_texts.insert(trimmed.to_owned()) {
                continue;
            }
            out.push(PaletteEntry {
                text: trimmed.to_owned(),
                kind: EntryKind::Seed,
            });
        }
    }

    out
}

// ---------------------------------------------------------------------------
//  Send-to-pane helper
// ---------------------------------------------------------------------------

/// Send the selected command text to the pane as keyboard input.
///
/// **No trailing newline:** the user reviews the line and presses Enter
/// themselves.  Matches the wezterm / iTerm2 Recall convention and is a
/// hard locked-in design decision.
///
/// Returns `true` when the send succeeded.  Logs on failure; the caller
/// closes the modal regardless of outcome so the user is never trapped
/// in a broken UI state.
pub fn send_command_text(input_tx: &Sender<InputEvent>, text: &str) -> bool {
    match input_tx.send(InputEvent::Key(text.as_bytes().to_vec())) {
        Ok(()) => true,
        Err(e) => {
            error!(
                "command-history palette: failed to send command text to PTY ({} bytes): {e}",
                text.len()
            );
            false
        }
    }
}

/// What submitting a palette entry to a pane did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandSubmit {
    /// The text was sent to the pane's program.
    Sent,
    /// The send failed (the PTY thread is gone); the failure is logged.
    SendFailed,
    /// The pane is held (its program has ended): nothing was sent and the pane
    /// is marked to close, as for any other input meant for the program.
    ClosedHeldPane,
}

/// Submit the selected command text to `pane`, through the pane's input gate.
///
/// A recalled command is input meant for the program, so a held pane closes
/// instead of receiving it. Otherwise this is [`send_command_text`].
pub fn submit_command_text(pane: &mut Pane, text: &str) -> CommandSubmit {
    if pane.gate_input() == PaneInputGate::CloseHeldPane {
        return CommandSubmit::ClosedHeldPane;
    }
    if send_command_text(&pane.input_tx, text) {
        CommandSubmit::Sent
    } else {
        CommandSubmit::SendFailed
    }
}

// ---------------------------------------------------------------------------
//  Palette UI
// ---------------------------------------------------------------------------

/// Render the Quick Command History Palette modal and return the
/// user's action this frame.
///
/// The palette is anchored to the centre-top of `terminal_rect` so it
/// stays inside the focused pane regardless of where that pane sits in
/// the window.  It mirrors the structural pattern of
/// [`crate::gui::search::show_search_bar`] (an `egui::Area` overlay in
/// `Order::Foreground` with a `Frame::popup` body) so behaviour is
/// consistent across modal surfaces.
///
/// Every pane with an open palette draws it, but `input` says whether this one
/// takes the keyboard: only the focused pane's does, and only with no dialog
/// or menu over it. A palette that leaves it still answers the pointer.
pub fn show_command_history_palette(
    ui: &Ui,
    state: &mut CommandHistoryState,
    terminal_rect: Rect,
    pane_id: PaneId,
    input: ListInput,
    history: HistorySources<'_>,
) -> PaletteAction {
    let merged = merge_entries(history.seed, history.recent, history.texts);

    let anchor_pos = Pos2::new(terminal_rect.center().x, terminal_rect.top() + 24.0);

    let mut action = PaletteAction::None;

    Area::new(PaneSurface::CommandHistory.area_id(pane_id))
        .order(Order::Foreground)
        .pivot(Align2::CENTER_TOP)
        .fixed_pos(anchor_pos)
        .interactable(true)
        .show(ui.ctx(), |ui| {
            Frame::popup(ui.style())
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_min_width(420.0);
                    ui.set_max_width(720.0);

                    // ── Title row ────────────────────────────────────
                    ui.horizontal(|ui| {
                        ui.label(LIST.title);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("X").on_hover_text("Close (Esc)").clicked() {
                                action = PaletteAction::Close;
                            }
                        });
                    });

                    ui.separator();

                    let outcome = show_list_content(
                        ui,
                        LIST,
                        input,
                        &mut state.list,
                        &merged,
                        || "No command history available.".to_owned(),
                        entry_row,
                    );
                    match outcome {
                        ListOutcome::Idle => {}
                        ListOutcome::Chosen(index) => {
                            if let Some(entry) = merged.get(index) {
                                action = PaletteAction::Submit(entry.text.clone());
                            }
                        }
                        ListOutcome::Closed => action = PaletteAction::Close,
                    }
                });
        });

    action
}

/// Draw what one entry's row holds.
fn entry_row(ui: &mut Ui, entry: &PaletteEntry) {
    ui.horizontal(|ui| {
        // Status badge -- live entries only.
        ui.label(entry_badge(&entry.kind));
        // Truncate with ellipsis so a single very long history
        // entry (e.g. a one-line megabyte JSON payload from a
        // real `.zsh_history`) cannot expand the row's
        // horizontal layout past the popup's max width and push
        // every other entry off-screen to the right.
        ui.add(egui::Label::new(&entry.text).truncate());
    });
}

/// Short ASCII badge prefix for the entry kind.
///
/// Plain text, so the palette needs no icon font.
const fn entry_badge(kind: &EntryKind) -> &'static str {
    match kind {
        EntryKind::Seed => "  ",
        EntryKind::Live {
            status: CommandStatus::Success,
            ..
        } => "OK",
        EntryKind::Live {
            status: CommandStatus::Failure(_) | CommandStatus::FailedWithoutCode,
            ..
        } => "ER",
        EntryKind::Live {
            status: CommandStatus::Running,
            ..
        } => "..",
        EntryKind::Live {
            status: CommandStatus::Unknown,
            ..
        } => "??",
    }
}

// Lightweight diagnostics for the open/close path so flakes are
// debuggable from logs alone.
#[doc(hidden)]
pub fn log_open(pane_id: PaneId, seed_loaded: bool, recent_len: usize, texts_len: usize) {
    debug!(
        "command-history palette opened (pane={pane_id}, seed_loaded={seed_loaded}, \
         recent_len={recent_len}, texts_cached={texts_len})"
    );
}

#[doc(hidden)]
pub fn log_close(pane_id: PaneId) {
    debug!("command-history palette closed (pane={pane_id})");
}

#[doc(hidden)]
pub fn log_submit_failure(pane_id: PaneId, len: usize) {
    warn!("command-history palette: submit failed for {len}-byte command (pane={pane_id})");
}

// ---------------------------------------------------------------------------
//  Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::gui::select_list::{Anchor, ListState, Reveal};
    use egui::Key;
    use freminal_common::buffer_states::row_number::RowNumber;

    // ── Test helpers ────────────────────────────────────────────────

    /// Build a minimal `TerminalSnapshot` whose visible window contains
    /// the given rows (one row per `&str`).  Buffer rows start at
    /// `scrollback_rows` (i.e. there are that many rows above the
    /// visible window).
    fn make_snapshot(rows: &[&str], scrollback_rows: usize) -> TerminalSnapshot {
        let mut chars: Vec<TChar> = Vec::new();
        let mut row_offsets: Vec<usize> = Vec::new();
        for row in rows {
            row_offsets.push(chars.len());
            for b in row.bytes() {
                chars.push(TChar::Ascii(b));
            }
            chars.push(TChar::NewLine);
        }
        row_offsets.push(chars.len());

        let height = rows.len();
        let term_width = rows.iter().map(|r| r.len()).max().unwrap_or(0);

        // Start from `TerminalSnapshot::empty()` so future field
        // additions on `TerminalSnapshot` do not require touching this
        // test helper (every field already has a sensible default).
        let mut snap = TerminalSnapshot::empty();
        snap.visible_chars = Arc::new(chars);
        snap.row_offsets = Arc::new(row_offsets);
        snap.height = height;
        snap.term_width = term_width;
        snap.term_height = height;
        snap.total_rows = scrollback_rows + height;
        snap.max_scroll_offset = scrollback_rows;
        snap
    }

    /// A row number for an index-valued test fixture (base 0, so number ==
    /// index).
    fn rn(n: usize) -> RowNumber {
        RowNumber::new(u64::try_from(n).unwrap())
    }

    fn finished_block(
        prompt_row: usize,
        cmd_start: Option<usize>,
        output_start: Option<usize>,
        exit_code: Option<i32>,
    ) -> CommandBlock {
        CommandBlock {
            id: CommandBlockId::next(),
            key: MarkerKey::freminal("test"),
            prompt_start_row: rn(prompt_row),
            command_start_row: cmd_start.map(rn),
            output_start_row: output_start.map(rn),
            end_row: Some(rn(output_start.unwrap_or(prompt_row) + 1)),
            exit_code,
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: Some(SystemTime::UNIX_EPOCH),
            finished_at: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1)),
            verdict: freminal_common::buffer_states::command_block::FinishVerdict::FromExitCode,
        }
    }

    // ── extract_command_text ────────────────────────────────────────

    #[test]
    fn extract_command_text_single_row_returns_trimmed() {
        // Visible window: 4 rows, no scrollback.  Block's command row
        // is row 1 (buffer-absolute 1), output starts at row 2.
        let snap = make_snapshot(&["$ ", "ls -la   ", "file1", "file2"], 0);
        let block = finished_block(0, Some(1), Some(2), Some(0));
        assert_eq!(
            extract_command_text(&snap, &block),
            Some("ls -la".to_owned())
        );
    }

    #[test]
    fn extract_command_text_multi_row_joins_with_space() {
        // Two-row command (line-continuation).
        let snap = make_snapshot(&["$ ", "echo foo \\", "  bar", "foo bar"], 0);
        let block = finished_block(0, Some(1), Some(3), Some(0));
        assert_eq!(
            extract_command_text(&snap, &block),
            Some("echo foo \\ bar".to_owned())
        );
    }

    #[test]
    fn extract_command_text_returns_none_when_command_start_missing() {
        let snap = make_snapshot(&["$ ", "ls"], 0);
        let block = finished_block(0, None, Some(2), Some(0));
        assert_eq!(extract_command_text(&snap, &block), None);
    }

    #[test]
    fn extract_command_text_returns_none_when_output_start_missing() {
        let snap = make_snapshot(&["$ ", "ls"], 0);
        let block = finished_block(0, Some(1), None, Some(0));
        assert_eq!(extract_command_text(&snap, &block), None);
    }

    #[test]
    fn extract_command_text_returns_none_when_rows_below_visible_window() {
        // Scrollback of 10 rows; visible window is buffer rows 10..14.
        // Block's command row is buffer row 5 (scrolled past).
        let snap = make_snapshot(&["a", "b", "c", "d"], 10);
        let block = finished_block(5, Some(5), Some(6), Some(0));
        assert_eq!(extract_command_text(&snap, &block), None);
    }

    #[test]
    fn extract_command_text_handles_visible_window_with_scrollback() {
        // Scrollback of 10; visible window covers buffer rows 10..14.
        // Block at buffer rows 11 (command) -> 12 (output).
        let snap = make_snapshot(&["$ ", "make test", "running…", "ok"], 10);
        let block = finished_block(10, Some(11), Some(12), Some(0));
        assert_eq!(
            extract_command_text(&snap, &block),
            Some("make test".to_owned())
        );
    }

    #[test]
    fn extract_command_text_returns_none_for_empty_range() {
        let snap = make_snapshot(&["$ "], 0);
        let block = finished_block(0, Some(0), Some(0), Some(0));
        assert_eq!(extract_command_text(&snap, &block), None);
    }

    #[test]
    fn extract_command_text_returns_none_for_inverted_range() {
        let snap = make_snapshot(&["$ ", "x"], 0);
        let block = finished_block(0, Some(2), Some(1), Some(0));
        assert_eq!(extract_command_text(&snap, &block), None);
    }

    // ── merge_entries ───────────────────────────────────────────────

    #[test]
    fn merge_entries_no_seed_no_recent_returns_empty() {
        let recent = VecDeque::new();
        let texts = HashMap::new();
        assert_eq!(merge_entries(None, &recent, &texts), []);
    }

    #[test]
    fn merge_entries_seed_only_is_newest_first() {
        // Seed is stored oldest-first; the palette presents it
        // newest-first.
        let seed = vec!["ls".to_owned(), "pwd".to_owned(), "echo hi".to_owned()];
        let recent = VecDeque::new();
        let texts = HashMap::new();
        let merged = merge_entries(Some(&seed), &recent, &texts);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].text, "echo hi");
        assert_eq!(merged[1].text, "pwd");
        assert_eq!(merged[2].text, "ls");
        assert!(matches!(merged[0].kind, EntryKind::Seed));
    }

    #[test]
    fn merge_entries_collapses_duplicates_in_seed() {
        // Global text dedup keeps the first (newest) occurrence.
        let seed = vec!["ls".to_owned(), "ls".to_owned(), "pwd".to_owned()];
        let recent = VecDeque::new();
        let texts = HashMap::new();
        let merged = merge_entries(Some(&seed), &recent, &texts);
        assert_eq!(merged.len(), 2);
        // Newest-first: pwd (newest) then the single surviving ls.
        assert_eq!(merged[0].text, "pwd");
        assert_eq!(merged[1].text, "ls");
    }

    #[test]
    fn merge_entries_dedups_non_consecutive_duplicates_in_seed() {
        // Old behaviour only collapsed *consecutive* duplicates; the
        // The global dedup also collapses an entry repeated later in
        // history, keeping the most-recent (first-seen, newest-first)
        // occurrence.
        let seed = vec!["ls".to_owned(), "pwd".to_owned(), "ls".to_owned()];
        let recent = VecDeque::new();
        let texts = HashMap::new();
        let merged = merge_entries(Some(&seed), &recent, &texts);
        assert_eq!(merged.len(), 2);
        // Walking newest-first: the trailing "ls" is seen first and kept;
        // "pwd" next; the leading "ls" is a duplicate and dropped.
        assert_eq!(merged[0].text, "ls");
        assert_eq!(merged[1].text, "pwd");
    }

    #[test]
    fn merge_entries_skips_empty_seed_entries() {
        let seed = vec![String::new(), "   ".to_owned(), "ls".to_owned()];
        let recent = VecDeque::new();
        let texts = HashMap::new();
        let merged = merge_entries(Some(&seed), &recent, &texts);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].text, "ls");
    }

    #[test]
    fn merge_entries_includes_live_entries_with_cached_text() {
        let seed: Vec<String> = Vec::new();
        let mut recent = VecDeque::new();
        let block = finished_block(0, Some(1), Some(2), Some(0));
        let id = block.id;
        recent.push_back(block);
        let mut texts = HashMap::new();
        texts.insert(id, "make test".to_owned());

        let merged = merge_entries(Some(&seed), &recent, &texts);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].text, "make test");
        assert!(matches!(
            merged[0].kind,
            EntryKind::Live {
                status: CommandStatus::Success,
                ..
            }
        ));
    }

    #[test]
    fn merge_entries_drops_live_entries_without_cached_text() {
        let mut recent = VecDeque::new();
        recent.push_back(finished_block(0, Some(1), Some(2), Some(0)));
        let texts = HashMap::new();
        let merged = merge_entries(None, &recent, &texts);
        assert_eq!(merged, []);
    }

    #[test]
    fn merge_entries_live_newest_first_then_seed_newest_first() {
        // Live commands (this session) come first, newest-first;
        // then the seed, newest-first.
        let seed = vec!["ls".to_owned()];
        let mut recent = VecDeque::new();
        let mut texts = HashMap::new();
        // Pushed oldest-first into the ring: "pwd" then "make".
        for cmd in ["pwd", "make"] {
            let block = finished_block(0, Some(1), Some(2), Some(0));
            texts.insert(block.id, cmd.to_owned());
            recent.push_back(block);
        }

        let merged = merge_entries(Some(&seed), &recent, &texts);
        assert_eq!(merged.len(), 3);
        // Live newest-first: "make" (most recent), then "pwd".
        assert_eq!(merged[0].text, "make");
        assert!(matches!(merged[0].kind, EntryKind::Live { .. }));
        assert_eq!(merged[1].text, "pwd");
        assert!(matches!(merged[1].kind, EntryKind::Live { .. }));
        // Then the seed.
        assert_eq!(merged[2].text, "ls");
        assert!(matches!(merged[2].kind, EntryKind::Seed));
    }

    #[test]
    fn merge_entries_live_command_also_in_seed_appears_once_as_live() {
        // A command run this session that is also present in the history
        // file must appear exactly once, near the top, as the Live
        // variant (carrying the exit-code badge) -- not twice.
        let seed = vec!["git status".to_owned(), "ls".to_owned()];
        let mut recent = VecDeque::new();
        let block = finished_block(0, Some(1), Some(2), Some(0));
        let id = block.id;
        recent.push_back(block);
        let mut texts = HashMap::new();
        texts.insert(id, "git status".to_owned());

        let merged = merge_entries(Some(&seed), &recent, &texts);
        // "git status" (live, newest), then seed "ls". The seed copy of
        // "git status" is deduplicated away.
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].text, "git status");
        assert!(matches!(merged[0].kind, EntryKind::Live { .. }));
        assert_eq!(merged[1].text, "ls");
        assert!(matches!(merged[1].kind, EntryKind::Seed));
    }

    #[test]
    fn merge_entries_recent_command_is_visible_within_cap_regression() {
        // Regression guard: a command typed this session must be
        // visible in the *unfiltered* list even when the seed is larger
        // than MAX_VISIBLE_ENTRIES. Previously the oldest-first ordering
        // pushed live entries past the cap so they only surfaced when
        // explicitly searched for.
        let seed: Vec<String> = (0..(MAX_VISIBLE_ENTRIES * 3))
            .map(|i| format!("old-cmd-{i}"))
            .collect();
        let mut recent = VecDeque::new();
        let block = finished_block(0, Some(1), Some(2), Some(0));
        let id = block.id;
        recent.push_back(block);
        let mut texts = HashMap::new();
        texts.insert(id, "random command".to_owned());

        let merged = merge_entries(Some(&seed), &recent, &texts);
        // The live command is the very first entry...
        assert_eq!(merged[0].text, "random command");
        // ...so the capped, unfiltered list still includes it.
        let mut live = Live::open(seed);
        live.finish("random command");
        assert!(position_of(&live.idle(2), "random command").is_some());
    }

    #[test]
    fn merge_entries_live_failure_status_propagates() {
        let mut recent = VecDeque::new();
        let block = finished_block(0, Some(1), Some(2), Some(127));
        let id = block.id;
        recent.push_back(block);
        let mut texts = HashMap::new();
        texts.insert(id, "missing-bin".to_owned());

        let merged = merge_entries(None, &recent, &texts);
        assert_eq!(merged.len(), 1);
        assert!(matches!(
            merged[0].kind,
            EntryKind::Live {
                status: CommandStatus::Failure(127),
                ..
            }
        ));
    }

    use crate::gui::test_support::tap;

    // ── CommandHistoryState ─────────────────────────────────────────

    #[test]
    fn opening_and_closing_reset_the_list() {
        let used_list = || ListState {
            query: "ls".to_owned(),
            selected: 3,
            anchor: Anchor::Removed,
            ..ListState::default()
        };
        let mut state = CommandHistoryState {
            is_open: false,
            list: used_list(),
        };
        state.open();
        assert!(state.is_open);
        assert_eq!(
            state.list,
            ListState {
                reveal: Reveal::Pending,
                ..ListState::default()
            }
        );

        state.list = used_list();
        state.close();
        assert!(!state.is_open);
        assert_eq!(state.list, ListState::default());
    }

    // ── the palette in a frame ──────────────────────────────────────

    fn press(key: Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn typed(text: &str) -> egui::Event {
        egui::Event::Text(text.to_owned())
    }

    #[test]
    fn text_and_enter_in_one_frame_choose_from_the_narrowed_list() {
        let mut live = Live::over(&["pwd", "ls"]);
        let events = vec![typed("pw"), press(Key::Enter)];
        assert_eq!(live.frame(events).0, submit("pwd"));
    }

    #[test]
    fn a_selection_past_the_narrowed_list_is_brought_inside_it_at_once() {
        // Listed newest first: top, ls, pwd.
        let mut live = Live::over(&["pwd", "ls", "top"]);
        live.key(Key::ArrowDown);
        live.key(Key::ArrowDown);
        let events = vec![typed("ls"), press(Key::Enter)];
        assert_eq!(live.frame(events).0, submit("ls"));
        assert_eq!(live.state.list.selected, 0);
    }

    #[test]
    fn an_arrow_in_the_frame_of_the_typing_moves_within_the_narrowed_list() {
        // Listed newest first: ls, ping, pwd.
        let mut live = Live::over(&["pwd", "ping", "ls"]);
        live.frame(vec![typed("p"), press(Key::ArrowUp)]);
        // Up from the first of the two matches wraps to the second.
        assert_eq!(live.state.list.selected, 1);
    }

    #[test]
    fn typing_keeps_the_selected_position_while_the_list_still_reaches_it() {
        let mut live = Live::over(&["pwd", "ping", "ls"]);
        live.key(Key::ArrowDown);
        live.frame(vec![typed("p")]);
        assert_eq!(live.state.list.selected, 1);
    }

    #[test]
    fn escape_closes_the_palette_even_with_nothing_listed() {
        let mut live = Live::over(&[]);
        assert_eq!(live.key(Key::Escape), PaletteAction::Close);
    }

    #[test]
    fn the_row_limit_applies_to_the_matches() {
        // Listed newest first: cmd-249 down to cmd-000.
        let mut live = Live::open(numbered(MAX_VISIBLE_ENTRIES + 50));
        live.key(Key::ArrowUp);
        assert_eq!(live.key(Key::Enter), submit("cmd-050"));
        // A command past the limit is found by narrowing to it.
        let mut events = vec![typed("cmd-000")];
        events.extend(tap(Key::Enter));
        assert_eq!(live.frame(events).0, submit("cmd-000"));
    }

    #[test]
    fn an_enter_held_since_before_the_palette_opened_chooses_nothing() {
        let mut live = Live::over(&["pwd", "ls"]);
        live.state.close();
        // The key goes down while the palette is closed and stays down.
        let raw_input = egui::RawInput {
            events: vec![press(Key::Enter)],
            ..Default::default()
        };
        live.ctx
            .run_ui(raw_input, |_| {})
            .drop_without_applying_deltas();
        live.state.open();

        for _ in 0..3 {
            assert_eq!(live.key(Key::Enter), PaletteAction::None);
            assert!(live.state.is_open);
        }

        assert_eq!(live.frame(tap(Key::Enter)).0, submit("ls"));
    }

    // ── a pane that is not focused ──────────────────────────────────

    #[test]
    fn an_unfocused_palette_leaves_the_keyboard_alone() {
        let mut live = Live::over(&["pwd", "ls"]);
        live.input = ListInput::Leaves;
        live.state.open();
        let events = vec![typed("pw"), press(Key::Enter), press(Key::Escape)];
        live.ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
        live.idle(2);
        assert_eq!(live.ctx.memory(egui::Memory::focused), None);
        assert_eq!(live.frame(events).0, PaletteAction::None);
        assert_eq!(live.state.list.query, "");
        assert_eq!(live.keys_left, [Key::Enter, Key::Escape]);
    }

    #[test]
    fn an_unfocused_palette_is_still_chosen_from_by_a_click() {
        let mut live = Live::over(&["pwd", "ls"]);
        live.input = ListInput::Leaves;
        let at = position_of(&live.idle(1), "pwd").expect("pwd is listed");
        live.frame(vec![egui::Event::PointerMoved(at)]);
        live.frame(vec![pointer(at, true)]);
        assert_eq!(live.frame(vec![pointer(at, false)]).0, submit("pwd"));
    }

    #[test]
    fn keys_go_to_the_focused_pane_when_two_show_a_palette() {
        let ctx = egui::Context::default();
        let seed = vec!["ls".to_owned()];
        let (recent, texts) = (VecDeque::new(), HashMap::new());
        let history = HistorySources {
            seed: Some(&seed),
            recent: &recent,
            texts: &texts,
        };
        // The unfocused pane is drawn first, so it has first sight of the keys.
        let other = PaneId::first();
        let focused = crate::gui::panes::PaneIdGenerator::new(1).next_id();
        let mut states = [
            CommandHistoryState::default(),
            CommandHistoryState::default(),
        ];
        states.iter_mut().for_each(CommandHistoryState::open);
        let mut actions = Vec::new();
        for events in [Vec::new(), Vec::new(), vec![press(Key::Enter)]] {
            actions.clear();
            let raw_input = egui::RawInput {
                events,
                ..Default::default()
            };
            let output = ctx.run_ui(raw_input, |ui| {
                for (state, (pane, input)) in states
                    .iter_mut()
                    .zip([(other, ListInput::Leaves), (focused, ListInput::Takes)])
                {
                    let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
                    actions.push(show_command_history_palette(
                        ui, state, rect, pane, input, history,
                    ));
                }
            });
            output.drop_without_applying_deltas();
        }
        assert_eq!(actions, [PaletteAction::None, submit("ls")]);
    }

    // ── the list changing under an open palette ─────────────────────

    /// A palette over a history that can change between frames.
    struct Live {
        ctx: egui::Context,
        state: CommandHistoryState,
        seed: Vec<String>,
        recent: VecDeque<CommandBlock>,
        texts: HashMap<CommandBlockId, String>,
        time: f64,
        input: ListInput,
        /// The key presses the last frame's palette did not take.
        keys_left: Vec<Key>,
    }

    /// The texts a frame drew inside their clip rectangle, and where.
    type Shown = Vec<(String, Pos2)>;

    fn collect_shown(shape: &egui::Shape, clip: Rect, shown: &mut Shown) {
        match shape {
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_shown(shape, clip, shown);
                }
            }
            egui::Shape::Text(text) => {
                let center = text.galley.rect.translate(text.pos.to_vec2()).center();
                if clip.contains(center) {
                    shown.push((text.galley.text().to_owned(), center));
                }
            }
            _ => {}
        }
    }

    fn position_of(shown: &Shown, text: &str) -> Option<Pos2> {
        shown
            .iter()
            .find(|(drawn, _)| drawn == text)
            .map(|&(_, pos)| pos)
    }

    /// `cmd-00` to `cmd-<count - 1>`, oldest first.
    fn numbered(count: usize) -> Vec<String> {
        (0..count).map(|i| format!("cmd-{i:03}")).collect()
    }

    impl Live {
        /// An open, settled palette over a seed of `history`, newest last.
        fn open(history: Vec<String>) -> Self {
            let mut live = Self {
                ctx: egui::Context::default(),
                state: CommandHistoryState::default(),
                seed: history,
                recent: VecDeque::new(),
                texts: HashMap::new(),
                time: 0.0,
                input: ListInput::Takes,
                keys_left: Vec::new(),
            };
            live.state.open();
            live.idle(2);
            live
        }

        fn over(history: &[&str]) -> Self {
            Self::open(history.iter().map(|&cmd| cmd.to_owned()).collect())
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> (PaletteAction, Shown) {
            self.time += 0.1;
            let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
            let raw_input = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut action = PaletteAction::None;
            let output = self.ctx.run_ui(raw_input, |ui| {
                action = show_command_history_palette(
                    ui,
                    &mut self.state,
                    screen,
                    PaneId::first(),
                    self.input,
                    HistorySources {
                        seed: Some(&self.seed),
                        recent: &self.recent,
                        texts: &self.texts,
                    },
                );
                self.keys_left = ui.input(|i| {
                    i.events
                        .iter()
                        .filter_map(|event| match event {
                            egui::Event::Key { key, .. } => Some(*key),
                            _ => None,
                        })
                        .collect()
                });
            });
            let mut shown = Shown::new();
            for clipped in &output.shapes {
                collect_shown(&clipped.shape, clipped.clip_rect, &mut shown);
            }
            output.drop_without_applying_deltas();
            (action, shown)
        }

        /// Draw `frames` frames without input and return the last one's texts.
        fn idle(&mut self, frames: usize) -> Shown {
            let mut shown = Shown::new();
            for _ in 0..frames {
                shown = self.frame(Vec::new()).1;
            }
            shown
        }

        fn key(&mut self, key: Key) -> PaletteAction {
            self.frame(vec![press(key)]).0
        }

        /// A command finishes while the palette is open.
        fn finish(&mut self, command: &str) {
            let block = finished_block(0, Some(1), Some(2), Some(0));
            self.texts.insert(block.id, command.to_owned());
            self.recent.push_back(block);
        }
    }

    fn pointer(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn submit(text: &str) -> PaletteAction {
        PaletteAction::Submit(text.to_owned())
    }

    #[test]
    fn the_highlight_follows_its_command_when_one_is_added_above() {
        // Listed newest first: top, ls, pwd.
        let mut live = Live::over(&["pwd", "ls", "top"]);
        live.key(Key::ArrowDown);
        live.finish("make");
        live.idle(1);
        assert_eq!(live.key(Key::Enter), submit("ls"));
    }

    #[test]
    fn the_highlight_follows_its_command_when_the_history_is_reloaded() {
        let mut live = Live::over(&["pwd", "ls", "top"]);
        live.key(Key::ArrowDown);
        live.seed.push("make".to_owned());
        assert_eq!(live.key(Key::Enter), submit("ls"));
    }

    #[test]
    fn a_removed_command_leaves_nothing_highlighted_until_the_user_moves() {
        let mut live = Live::over(&["pwd", "ls", "top"]);
        live.key(Key::ArrowDown);
        live.seed.retain(|cmd| cmd != "ls");
        assert_eq!(live.key(Key::Enter), PaletteAction::None);
        assert_eq!(live.frame(tap(Key::Enter)).0, PaletteAction::None);
        live.key(Key::ArrowDown);
        assert_eq!(live.frame(tap(Key::Enter)).0, submit("top"));
    }

    #[test]
    fn typing_brings_a_highlight_back_after_its_command_was_removed() {
        let mut live = Live::over(&["pwd", "ls", "top"]);
        live.key(Key::ArrowDown);
        live.seed.retain(|cmd| cmd != "ls");
        live.idle(1);
        let events = vec![typed("p"), press(Key::Enter)];
        assert!(matches!(live.frame(events).0, PaletteAction::Submit(_)));
    }

    #[test]
    fn a_command_pushed_past_the_row_limit_counts_as_removed() {
        let mut live = Live::open(numbered(MAX_VISIBLE_ENTRIES));
        // Up from the first row wraps to the last one listed, the oldest.
        live.key(Key::ArrowUp);
        live.finish("make");
        assert_eq!(live.key(Key::Enter), PaletteAction::None);
    }

    // egui credits a click to the widget that was pressed, wherever it is by
    // the release, so the rows must be known to it by their commands.
    #[test]
    fn a_release_after_the_list_shifted_chooses_the_command_that_was_pressed() {
        let mut live = Live::over(&["pwd", "ls", "top"]);
        let shown = live.idle(1);
        let at = position_of(&shown, "ls").expect("ls is listed");
        live.frame(vec![egui::Event::PointerMoved(at)]);
        assert_eq!(live.frame(vec![pointer(at, true)]).0, PaletteAction::None);
        live.finish("make");
        live.idle(1);
        assert_eq!(live.frame(vec![pointer(at, false)]).0, submit("ls"));
    }

    #[test]
    fn a_release_after_the_pressed_command_was_removed_chooses_nothing() {
        let mut live = Live::over(&["pwd", "ls", "top"]);
        let shown = live.idle(1);
        let at = position_of(&shown, "ls").expect("ls is listed");
        live.frame(vec![egui::Event::PointerMoved(at)]);
        live.frame(vec![pointer(at, true)]);
        live.seed.retain(|cmd| cmd != "ls");
        live.idle(1);
        assert_eq!(live.frame(vec![pointer(at, false)]).0, PaletteAction::None);
    }

    #[test]
    fn a_click_on_a_command_chooses_it() {
        let mut live = Live::over(&["pwd", "ls", "top"]);
        let shown = live.idle(1);
        let at = position_of(&shown, "ls").expect("ls is listed");
        live.frame(vec![egui::Event::PointerMoved(at)]);
        live.frame(vec![pointer(at, true)]);
        assert_eq!(live.frame(vec![pointer(at, false)]).0, submit("ls"));
    }

    #[test]
    fn the_arrows_scroll_the_highlighted_command_into_view() {
        // Listed newest first: cmd-059 down to cmd-000.
        let mut live = Live::open(numbered(60));
        assert!(position_of(&live.idle(1), "cmd-029").is_none());
        for _ in 0..30 {
            live.key(Key::ArrowDown);
        }
        assert!(position_of(&live.idle(30), "cmd-029").is_some());
    }

    #[test]
    fn a_reopened_palette_shows_the_row_it_highlights() {
        let mut live = Live::open(numbered(60));
        for _ in 0..30 {
            live.key(Key::ArrowDown);
        }
        live.idle(30);
        live.state.close();
        live.idle(2);
        live.state.open();
        assert!(position_of(&live.idle(30), "cmd-059").is_some());
    }

    #[test]
    fn a_click_or_an_idle_frame_does_not_scroll_back_to_the_highlight() {
        let mut live = Live::open(numbered(60));
        let shown = live.idle(1);
        let over = position_of(&shown, "cmd-055").expect("near the top");
        live.frame(vec![egui::Event::PointerMoved(over)]);
        live.frame(vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -600.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        }]);
        let shown = live.idle(30);
        assert!(position_of(&shown, "cmd-059").is_none(), "scrolled away");
        let (row, at) = shown
            .iter()
            .filter(|(text, _)| text.starts_with("cmd-"))
            .nth(3)
            .cloned()
            .expect("rows are listed");
        live.frame(vec![egui::Event::PointerMoved(at)]);
        live.frame(vec![pointer(at, true)]);
        assert_eq!(live.frame(vec![pointer(at, false)]).0, submit(&row));
        let after = live.idle(30);
        assert!(position_of(&after, "cmd-059").is_none(), "stayed put");
        assert_eq!(position_of(&after, &row), Some(at));
    }

    #[test]
    fn keys_with_a_modifier_are_not_the_palettes() {
        let mut live = Live::over(&["pwd", "ls"]);
        for modifiers in [
            egui::Modifiers::CTRL,
            egui::Modifiers::ALT,
            egui::Modifiers::SHIFT,
        ] {
            for key in [Key::Enter, Key::Escape, Key::ArrowDown, Key::ArrowUp] {
                let event = egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers,
                };
                // The release of the tap, then the modified press.
                let events = tap(key).into_iter().take(1).chain([event]).collect();
                assert_eq!(
                    live.frame(events).0,
                    PaletteAction::None,
                    "{modifiers:?} {key:?}"
                );
                // The next plain Enter still takes the first row.
                assert_eq!(
                    live.frame(tap(Key::Enter)).0,
                    submit("ls"),
                    "{modifiers:?} {key:?}"
                );
            }
        }
    }

    // ── send_command_text ───────────────────────────────────────────

    #[test]
    fn send_command_text_emits_key_event_without_newline() {
        let (tx, rx) = crossbeam_channel::unbounded::<InputEvent>();
        assert!(send_command_text(&tx, "ls -la"));
        let evt = rx.try_recv().unwrap();
        match evt {
            InputEvent::Key(bytes) => assert_eq!(bytes, b"ls -la".to_vec()),
            other => panic!("expected Key event, got {other:?}"),
        }
        // No trailing newline -- the user reviews and presses Enter.
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn send_command_text_returns_false_on_closed_channel() {
        let (tx, rx) = crossbeam_channel::unbounded::<InputEvent>();
        drop(rx);
        assert!(!send_command_text(&tx, "ls"));
    }

    // ── submit_command_text ─────────────────────────────────────────

    /// Run `submit_command_text` against the only pane of a one-pane window in
    /// `life`; return the outcome, what reached the pane's PTY thread, and the
    /// pane's life afterwards.
    fn submit_to_pane(
        life: crate::gui::panes::PaneLife,
    ) -> (CommandSubmit, Vec<InputEvent>, crate::gui::panes::PaneLife) {
        use crate::gui::test_support::gui_with_windows;
        let (mut gui, panes) = gui_with_windows(&freminal_common::config::Config::default(), &[1]);
        let window_id = freminal_windowing::WindowId::for_test(1);
        let (_pane_id, input_rx) = &panes[0][0];
        let win = gui.windows.get_mut(&window_id).expect("window 1 exists");
        let pane = win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("active pane");
        pane.life = life;

        let outcome = submit_command_text(pane, "ls -la");
        (outcome, input_rx.try_iter().collect(), pane.life)
    }

    #[test]
    fn submitting_to_a_running_pane_sends_the_text() {
        let (outcome, sent, life) = submit_to_pane(crate::gui::panes::PaneLife::Running);
        assert_eq!(outcome, CommandSubmit::Sent);
        assert!(matches!(sent.as_slice(), [InputEvent::Key(b)] if b == b"ls -la"));
        assert_eq!(life, crate::gui::panes::PaneLife::Running);
    }

    #[test]
    fn submitting_to_a_held_pane_closes_it_and_sends_nothing() {
        let (outcome, sent, life) = submit_to_pane(crate::gui::panes::PaneLife::Held);
        assert_eq!(outcome, CommandSubmit::ClosedHeldPane);
        assert!(sent.is_empty(), "nothing is sent: {sent:?}");
        assert_eq!(life, crate::gui::panes::PaneLife::CloseRequested);
    }

    // ── EntryKind status badges (regression guard for commit 3 polish) ──

    #[test]
    fn entry_badge_distinguishes_seed_and_live_kinds() {
        assert_eq!(entry_badge(&EntryKind::Seed), "  ");
        assert_eq!(
            entry_badge(&EntryKind::Live {
                id: CommandBlockId::next(),
                status: CommandStatus::Success,
            }),
            "OK"
        );
        assert_eq!(
            entry_badge(&EntryKind::Live {
                id: CommandBlockId::next(),
                status: CommandStatus::Failure(1),
            }),
            "ER"
        );
        assert_eq!(
            entry_badge(&EntryKind::Live {
                id: CommandBlockId::next(),
                status: CommandStatus::Running,
            }),
            ".."
        );
        assert_eq!(
            entry_badge(&EntryKind::Live {
                id: CommandBlockId::next(),
                status: CommandStatus::Unknown,
            }),
            "??"
        );
    }

    #[test]
    fn entry_badge_marks_a_failure_without_a_code_as_failed() {
        assert_eq!(
            entry_badge(&EntryKind::Live {
                id: CommandBlockId::next(),
                status: CommandStatus::FailedWithoutCode,
            }),
            "ER"
        );
    }
}
