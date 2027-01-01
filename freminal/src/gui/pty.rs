// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! PTY tab spawning and consumer thread.
//!
//! Provides [`spawn_pty_tab`] which creates a new `TerminalEmulator`,
//! wires all channels, spawns the PTY consumer thread, and returns the
//! GUI-side channel endpoints as a [`TabChannels`].

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use anyhow::Result;
use arc_swap::ArcSwap;
use crossbeam_channel::{Receiver, RecvError, Sender, TryRecvError, unbounded};
use freminal_common::args::Args;
use freminal_common::buffer_states::command_block::CommandBlock;
use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentId, ConsentNotAsked};
use freminal_common::buffer_states::modes::sync_updates::SynchronizedUpdates;
use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::buffer_states::progress::ProgressReport;
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_common::buffer_states::url_detection::UrlDetection;
use freminal_common::buffer_states::window_manipulation::WindowManipulation;
use freminal_common::buffer_states::word_characters::WordCharacters;
use freminal_common::config::ShellIntegrationConfig;
use freminal_common::pty_write::FreminalTerminalSize;
use freminal_common::send_or_log;
use freminal_common::term_name::TermName;
use freminal_terminal_emulator::HistoryWrap;
use freminal_terminal_emulator::interface::{TerminalEmulator, ViewMove};
use freminal_terminal_emulator::io::{
    ChildExitStatus, GuiReply, InputEvent, KittyClipboardReadOutcome, KittyClipboardStatus,
    PaneProgram, PaneSpawnEnv, PtyRead, SearchCorpus, SudoTerminfo, TermProgramEnv, WindowCommand,
};
use freminal_terminal_emulator::recording::{
    EventPayload, PtyEchoState, RecordingSwap, redact_input_for_echo,
};
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use freminal_terminal_emulator::state::ResumedOutput;
use freminal_terminal_emulator::terminal_handler::{
    ClusterSweep, ConsentReceipt, InputHold, PumpTrigger, ReclaimTrigger, TerminalHandler,
};
use freminal_windowing::{RepaintProxy, WindowId};

use super::pane_exit::{
    ChildInput, HELD_STATUS_WAIT, PaneDeath, PaneExitPolicy, UnshownExit, held_exit_bytes,
};
use super::pane_spawn_site::PaneSpawnChoice;
use super::pane_visibility::{PaneVisibility, PaneVisibilityHandle};
use super::panes::RECENT_COMMANDS_CAP;
use super::search_reply::{SearchReplySender, search_reply_channel};

mod command_text_budget;
mod exit_drain;
use exit_drain::{ExitDrain, exit_drain_timer};
mod history_wrap;
use history_wrap::{Expiry, HistoryWrapTimer, OutputQueue};
mod read_batch;

pub use command_text_budget::CommandText;
use command_text_budget::{CommandTextBudget, MAX_COMMAND_TEXT_BYTES_IN_FLIGHT};
use read_batch::{READ_BATCH_TIME_LIMIT, drain_pty_reads, input_waiting_after_batch};

/// Ask the system allocator to release free heap pages back to the OS.
///
/// After idle scrollback compaction frees a large number of small
/// allocations (`Vec<Cell>` / `RowCacheEntry`), the glibc allocator keeps
/// those pages in its per-arena free lists rather than `munmap`-ing them, so
/// process RSS stays high even though the freed memory is no longer live. A
/// one-shot `malloc_trim(0)` at the point the compaction backlog has fully
/// drained returns the freed pages to the OS (empirically ~820 MB → ~380 MB
/// after catting a 100k-line file into a pane). On non-glibc platforms this is
/// a no-op: other allocators (macOS libmalloc, Windows) manage return-to-OS
/// themselves and expose no equivalent portable call.
// On non-glibc targets the body is empty, so clippy sees a trivially-const fn
// and fires `missing_const_for_fn`; on glibc it makes a non-const FFI call and
// cannot be const. The signature must be uniform across targets, so suppress
// the conditional lint rather than split the definition.
#[allow(clippy::missing_const_for_fn)]
fn release_freed_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: `malloc_trim` is a glibc entry point with no preconditions;
        // it only consolidates and releases already-free heap and returns
        // non-zero if any memory was released. It cannot affect live
        // allocations or Rust's memory safety.
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> core::ffi::c_int;
        }
        unsafe {
            let _ = malloc_trim(0);
        }
    }
}

/// A finished-command event delivered from a PTY consumer thread to the GUI.
///
/// Produced when the terminal handler sees an `OSC 133 D` marker,
/// queued onto the handler's `pending_command_events` vector, and drained by
/// the PTY consumer thread after each batch. One event per
/// completed shell command. The GUI uses these to populate per-pane recent
/// command history and to set the unfocused-tab pending-event indicator
/// (the tab bar renders the indicator).
///
/// `pane_id` is the `recording_pane_id` (`PaneId.raw() as u32`) of the
/// originating pane, which the GUI maps back to its [`super::panes::PaneId`]
/// to locate the receiving pane.
#[derive(Debug)]
pub struct CommandFinishedEvent {
    /// The originating pane's `recording_pane_id` (`PaneId.raw() as u32`).
    pub pane_id: u32,
    /// The completed command block produced by the terminal handler.
    pub block: CommandBlock,
    /// The command's text, when it could be read within the limits (see
    /// [`TerminalEmulator::command_text`] and `CommandTextBudget`). A newer
    /// command's text can still take its place while it waits.
    pub command_text: Option<CommandText>,
}

/// The text of each of `blocks`, in order, counted against `budget`. Only as
/// many as the GUI keeps ([`RECENT_COMMANDS_CAP`]) are read, and the newest of
/// them are the ones that stay.
fn command_texts(
    blocks: &[CommandBlock],
    emulator: &TerminalEmulator,
    budget: &mut CommandTextBudget,
) -> Vec<Option<CommandText>> {
    emulator
        .command_texts(
            blocks,
            RECENT_COMMANDS_CAP,
            MAX_COMMAND_TEXT_BYTES_IN_FLIGHT,
        )
        .into_iter()
        .map(|text| budget.take(text?))
        .collect()
}

/// Wrap each `CommandBlock` in a [`CommandFinishedEvent`] tagged with
/// `pane_id`, with its command text read from `emulator`, and forward it on
/// `tx`.
///
/// Extracted from the PTY consumer thread's `post_event` closure
/// so the transport contract — "drained blocks become events tagged with the
/// originating pane" — is unit-testable without spinning up a real shell.
///
/// Send failures are logged but not propagated; a closed receiver indicates
/// the GUI has already shut down, which is a benign race with the consumer
/// thread's own shutdown path.
pub(crate) fn forward_command_events(
    blocks: Vec<CommandBlock>,
    emulator: &TerminalEmulator,
    budget: &mut CommandTextBudget,
    pane_id: u32,
    tx: &Sender<CommandFinishedEvent>,
) {
    let texts = command_texts(&blocks, emulator, budget);
    for (block, command_text) in blocks.into_iter().zip(texts) {
        send_or_log!(
            tx,
            CommandFinishedEvent {
                pane_id,
                block,
                command_text
            },
            "Failed to send command-finished event to GUI"
        );
    }
}

/// The channel carrying `ExtractSelection` replies to the GUI.
///
/// Unbounded on purpose. The PTY thread answers every request, in order, and
/// the GUI tells the replies of abandoned requests apart from the current one
/// by counting them (see `panes::copy_request`), which only works if no reply
/// is ever dropped. A bounded channel would force a choice between blocking
/// the PTY thread when it is full and dropping a reply, and the PTY thread
/// must never block on the GUI. The queue length is bounded by the number of
/// copy requests the user has made, and the GUI empties it on every frame its
/// pane is shown.
fn clipboard_channel() -> (
    crossbeam_channel::Sender<String>,
    crossbeam_channel::Receiver<String>,
) {
    unbounded::<String>()
}

/// Send an `ExtractSelection` reply to the GUI. Never blocks (the channel is
/// unbounded). A send error means the GUI dropped the pane, in which case
/// nobody wants the text.
fn send_clipboard_reply(clipboard_tx: &crossbeam_channel::Sender<String>, text: String) {
    let _ = clipboard_tx.send(text);
}

/// Outcome of processing one [`InputEvent`] on the PTY consumer thread.
/// Distinguishes "this input changed something the GUI must render"
/// ([`InputOutcome::Repaint`]) from "this input changed nothing visible"
/// ([`InputOutcome::NoRepaint`] — a pure child-fd write or a handler-only
/// update), so the trailing `post_event` can skip the wasteful GUI wake-up for
/// the latter.
/// [`InputOutcome::Closed`] means the input channel dropped (pane teardown).
///
/// Classification (verified by review):
///
/// - `NoRepaint`: `Key`, `PointerInput`, `FocusChange` (child-fd writes only, no
///   emulator state change — the echo arrives later via `pty_read_rx`, which
///   requests its own repaint; a `Key` that returns a scrolled-back view to the
///   live bottom is promoted to `Repaint` by the handler);
///   `HostCapabilitiesChange` (updates a handler field no snapshot carries);
///   `FileTransferBypassChange` (likewise a handler field no snapshot
///   carries); `Reply` (a GUI-originated reply serialised to the child fd; no
///   emulator state change); `ColorSchemeUpdate` (updates a mode field no
///   snapshot carries, and may write a report to the child fd);
///   `ReflowApplied` (prunes the reflow log, which nothing on screen depends
///   on).
/// - `Repaint`: `Resize`, `ScrollView`, `ThemeChange`, `CursorConfigChange`,
///   `AutoDetectUrls`, `WordCharactersChange`, `ClearScrollback` (all mutate
///   snapshot-visible state), `ResolveSelectionUnit` (it stores the answer the
///   next snapshot publishes), and `RequestSearchBuffer` / `ExtractSelection`
///   (read-only, but the GUI POLLS `search_buffer_rx` / `clipboard_rx` on a
///   LATER frame, so each needs a guaranteed wake or the result can stall while
///   the terminal is idle and the cursor-blink wake is suppressed).
enum InputOutcome {
    Repaint,
    NoRepaint,
    Closed,
}

/// Whether processing this [`InputEvent`] changes something the GUI must
/// render, and therefore whether the PTY consumer thread should request a GUI
/// wake-up after handling it.
///
/// Pure and total (no wildcard arm) so a future `InputEvent` variant forces an
/// explicit classification decision at compile time, and so the classification
/// is unit-testable without spinning up a real PTY. Kept in lock-step with the
/// side-effecting arms of `handle_input` — those arms return
/// [`InputOutcome::Repaint`]/[`InputOutcome::NoRepaint`] according to exactly
/// this predicate.
///
/// `false` (no repaint needed):
/// - `Key` / `PointerInput` / `FocusChange`: pure child-fd writes; they mutate
///   no emulator state. The visible change (the echo) arrives later via
///   `pty_read_rx`, which requests its own repaint. The one exception, a `Key`
///   that returns a scrolled-back view to the live bottom, is decided by the
///   handler from the view move, which this pure predicate cannot see.
/// - `HostCapabilitiesChange`: updates a handler field that no snapshot
///   carries; it only changes how later protocol queries are answered.
/// - `FileTransferBypassChange`: stores the file-transfer bypass password in a
///   handler field no snapshot carries.
/// - `Reply`: a GUI-originated reply written to the child fd; no emulator
///   state change, nothing for the GUI to render.
/// - `Consent`: the user's answer to a protocol request; emulator bookkeeping
///   that no snapshot carries.
/// - `ColorSchemeUpdate`: updates a mode field no snapshot carries; at most it
///   writes a `?2031` report to the child fd.
/// - `ReflowApplied`: prunes the reflow log, which no pixel depends on; the
///   GUI has already applied what it acknowledges.
///
/// `true` (repaint needed):
/// - `Resize`, `ScrollView`, `ThemeChange`, `CursorConfigChange`,
///   `AutoDetectUrls`, `WordCharactersChange`, `ClearScrollback`,
///   `ResetTerminal`: all mutate snapshot-visible state. A new word-character
///   rule changes a field the snapshot publishes, and the GUI needs a snapshot
///   that carries it before the next double-click.
/// - `KeepEndedPane`: writes the line that says how the program ended.
/// - `BackgroundTransparencyChange`: the configured transparent colours feed
///   the resolved list the snapshot carries, so the pane must be woken to draw
///   the new list.
/// - `RequestSearchBuffer` / `ExtractSelection`: read-only, BUT the GUI POLLS
///   `search_buffer_rx` / `clipboard_rx` on a LATER frame (never a blocking
///   recv), so each needs a guaranteed wake or the result can stall while the
///   terminal is idle and the cursor-blink wake is suppressed. For
///   `ExtractSelection` the wake is sent after the reply, so the frame it
///   causes finds the reply waiting.
const fn input_event_needs_repaint(event: &InputEvent) -> bool {
    match event {
        InputEvent::Key(_)
        | InputEvent::KeyReport(_)
        | InputEvent::PointerInput(_)
        | InputEvent::FocusChange(_)
        | InputEvent::HostCapabilitiesChange(_)
        | InputEvent::FileTransferBypassChange(_)
        | InputEvent::Reply(_)
        | InputEvent::ColorSchemeUpdate(_)
        | InputEvent::Consent { .. }
        | InputEvent::ReflowApplied(_) => false,
        InputEvent::BackgroundTransparencyChange(_)
        | InputEvent::Resize(..)
        | InputEvent::ScrollView { .. }
        | InputEvent::ThemeChange(_)
        | InputEvent::RequestSearchBuffer
        | InputEvent::ExtractSelection { .. }
        | InputEvent::ResolveSelectionUnit { .. }
        | InputEvent::AutoDetectUrls(_)
        | InputEvent::WordCharactersChange(_)
        | InputEvent::ClearScrollback
        // A held pane ignores the reset (`reset_terminal`), but this
        // classifier is pure and does not know the child's life, and one
        // extra repaint is harmless.
        | InputEvent::ResetTerminal
        | InputEvent::KeepEndedPane
        | InputEvent::CursorConfigChange(_) => true,
    }
}

/// What an input event does to a scrolled-back view before the thread handles
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputViewEffect {
    /// The event is typing: the view returns to the live bottom, where the
    /// cursor is, before the bytes reach the child.
    ReturnToBottom,
    /// The event leaves the view where it is.
    Keep,
}

/// How an input event treats a scrolled-back view.
///
/// Only typed keys and pasted or inserted text ([`InputEvent::Key`]) return the
/// view to the live bottom, and so does a paste reported to a program as a
/// paste event (a [`GuiReply::KittyPasteEvent`] reply, which stands in for the
/// text a plain paste would have sent). Everything else keeps it:
/// pointer-produced bytes, key releases and modifier keys on their own
/// ([`InputEvent::KeyReport`]), focus reports and terminal-generated replies
/// are not typing, and the events that move the view do so by their own effect
/// (`ClearScrollback` and `ResetTerminal` end at the live bottom already;
/// `ScrollView` is the view request itself).
///
/// A broadcast key is an `InputEvent::Key` on every receiving pane's own
/// input channel, so each pane's thread applies this to itself.
///
/// Total (no wildcard arm over `InputEvent` or `GuiReply`), so a future
/// variant of either forces an explicit decision here.
const fn input_event_view_effect(event: &InputEvent) -> InputViewEffect {
    match event {
        InputEvent::Key(_) => InputViewEffect::ReturnToBottom,
        InputEvent::Reply(reply) => gui_reply_view_effect(reply),
        InputEvent::KeyReport(_)
        | InputEvent::PointerInput(_)
        | InputEvent::Resize(..)
        | InputEvent::FocusChange(_)
        | InputEvent::ScrollView { .. }
        | InputEvent::ThemeChange(_)
        | InputEvent::CursorConfigChange(_)
        | InputEvent::HostCapabilitiesChange(_)
        | InputEvent::FileTransferBypassChange(_)
        | InputEvent::AutoDetectUrls(_)
        | InputEvent::WordCharactersChange(_)
        | InputEvent::ColorSchemeUpdate(_)
        | InputEvent::BackgroundTransparencyChange(_)
        | InputEvent::ExtractSelection { .. }
        | InputEvent::ResolveSelectionUnit { .. }
        | InputEvent::Consent { .. }
        | InputEvent::ReflowApplied(_)
        | InputEvent::RequestSearchBuffer
        | InputEvent::ClearScrollback
        | InputEvent::ResetTerminal
        | InputEvent::KeepEndedPane => InputViewEffect::Keep,
    }
}

/// How a GUI reply treats a scrolled-back view.
///
/// A paste reported as a paste event is the user's paste, so it returns the
/// view like the text it replaces. Every other reply answers a query or reports
/// a GUI state change: the user did not type it.
///
/// Total (no wildcard arm), so a new reply kind must be classified here.
const fn gui_reply_view_effect(reply: &GuiReply) -> InputViewEffect {
    match reply {
        GuiReply::KittyPasteEvent { .. } => InputViewEffect::ReturnToBottom,
        GuiReply::WindowState(_)
        | GuiReply::WindowPosition { .. }
        | GuiReply::WindowSizePixels { .. }
        | GuiReply::ScreenSizePixels { .. }
        | GuiReply::IconLabel(_)
        | GuiReply::WindowTitle(_)
        | GuiReply::Clipboard { .. }
        | GuiReply::Osc99Activation { .. }
        | GuiReply::Osc99Closed { .. }
        | GuiReply::Osc99Alive { .. }
        | GuiReply::KittyClipboardWrite { .. }
        | GuiReply::KittyClipboardData { .. } => InputViewEffect::Keep,
    }
}

/// Apply [`input_event_view_effect`] to the emulator's view, and decide
/// whether the event needs a repaint.
///
/// A key the ended child will never read is dropped by the handler, so it
/// leaves the view alone. A view move leaves the published snapshot out of
/// date, and [`input_event_needs_repaint`] cannot see it (it is pure over the
/// event), so a move requests the repaint here: with the echo off, or no echo
/// at all, nothing else would publish the new view. Typing at the live bottom
/// (the common case) moves nothing and keeps the classifier's answer.
fn input_outcome(
    emulator: &mut TerminalEmulator,
    event: &InputEvent,
    child_life: ChildLife,
) -> InputOutcome {
    let moved = match (child_life, input_event_view_effect(event)) {
        (ChildLife::Running, InputViewEffect::ReturnToBottom) => emulator.return_to_live_bottom(),
        (ChildLife::Ended, InputViewEffect::ReturnToBottom) | (_, InputViewEffect::Keep) => {
            ViewMove::Unchanged
        }
    };
    if moved == ViewMove::Moved || input_event_needs_repaint(event) {
        InputOutcome::Repaint
    } else {
        InputOutcome::NoRepaint
    }
}

/// The bytes [`reset_terminal`] feeds the parser: two CANs, `ESC <`, then RIS
/// (`ESC c`).
///
/// A program that died leaves the parser mid-sequence, and RIS alone does not
/// get through every state:
///
/// - In VT52 mode `ESC c` is not a reset (the VT52 escape table ignores it),
///   and `ESC Y` consumes the next two bytes as a cursor address.
/// - A bare ESC ends an open OSC, DCS or APC and **dispatches** what it had
///   collected, so a reset that began with ESC would run a truncated OSC 52
///   (a clipboard write), a truncated DECRQSS (a reply to the child) and the
///   like. That is the one thing a reset must not do with a dead program's
///   leftovers.
///
/// So the reset first drops whatever is in flight, then leaves VT52, then
/// resets:
///
/// 1. CAN (`0x18`) cancels a control string in progress with nothing
///    dispatched (ECMA-48; the DEC VT500 and xterm state machines, and the
///    same in the tmux passthrough wrapper). It also ends a part-received
///    ESC, `ESC (`-style or VT52 sequence. In ground state it does nothing.
///    A CSI in progress executes it as a C0 control and continues, but the
///    ESC that follows aborts a CSI without dispatching it.
/// 2. The second CAN is for VT52's `ESC Y`: while it waits for its row and
///    column bytes it takes the next two bytes as data whatever they are, so
///    with a single CAN the ESC of `ESC <` would be swallowed as the column
///    and the `<` printed. Two CANs finish the address from any point in it
///    (a stray cursor move, which RIS undoes) and leave the parser in ground
///    state; anywhere else the second CAN is ignored.
/// 3. `ESC <` leaves VT52 mode for ANSI mode (VT52 / VT100 DECANM). In ANSI
///    mode it is an unrecognised escape, which the parser discards.
/// 4. `ESC c` is RIS, in ANSI mode, from ground state: exactly the in-band
///    reset a well-behaved program would have sent.
///
/// Nothing the first three steps do survives step 4, which clears the
/// screen and the modes.
const RESET_TERMINAL_BYTES: &[u8] = b"\x18\x18\x1b<\x1bc";

/// What a "Reset Terminal" request did to the pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
enum TerminalResetOutcome {
    /// The terminal was reset.
    Reset,
    /// Nothing changed: the pane's child has ended.
    IgnoredChildEnded,
}

/// Reset `emulator` to its power-on state, as the user's "Reset Terminal"
/// action asks.
///
/// The reset is fed through the same parser path as output from the child
/// ([`RESET_TERMINAL_BYTES`], which ends in `ESC c`, RIS, after bytes that
/// leave whatever state the parser was in). That keeps one reset path: both
/// halves of the state (the handler's reset table and the mode flags the
/// emulator state owns) are cleared by the code an in-band RIS already runs,
/// and in the same stream order, so nothing the child wrote earlier survives
/// it and nothing is special-cased for the action. RIS is not a query, so
/// nothing is written back to the child.
///
/// A pane whose child has ended (`ChildLife::Ended`) is not reset. In a held
/// pane RIS would erase the notice that says how the child ended, leaving a
/// blank pane whose next key closes it, and there is nothing stale to clear: a
/// dead child's modes are already treated as off when the GUI encodes input and
/// reports the mouse. While the last of its output is still being applied,
/// RIS would fall in the middle of that output.
///
/// An open shell prompt (OSC 133 `A` seen, `C` not) is put back at the top
/// of the cleared screen after the reset, with the cursor in place, so the
/// shell's line editor carries on from where it was. The reset itself is
/// unchanged, and nothing is written to the child.
fn reset_terminal(emulator: &mut TerminalEmulator, child_life: ChildLife) -> TerminalResetOutcome {
    if child_life == ChildLife::Ended {
        tracing::debug!("Reset Terminal ignored: the pane's child has ended");
        return TerminalResetOutcome::IgnoredChildEnded;
    }
    let prompt = emulator.capture_prompt_for_reset();
    emulator.handle_incoming_data(RESET_TERMINAL_BYTES);
    if let Some(prompt) = prompt {
        emulator.restore_prompt_after_reset(prompt);
    }
    TerminalResetOutcome::Reset
}

/// Whether the PTY consumer thread asks the GUI to wake after publishing a
/// snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepaintRequest {
    /// Wake the GUI: what the snapshot carries needs rendering.
    Requested,
    /// Publish the snapshot but do not wake the GUI.
    NotRequested,
    /// The snapshot was published because the child produced output. Wake the
    /// GUI unless the pane is not on screen and nothing else needs a frame
    /// (see [`resolve_pty_output_wake`]).
    PtyOutput,
}

/// What caused a publish at the bottom of the consumer loop. The loop keeps the
/// last one, to give input a turn after a batch of reads (see
/// [`input_waiting_after_batch`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PublishCause {
    /// Output from the child arrived on the PTY read channel.
    PtyRead,
    /// A GUI input event was handled and classified as needing a repaint
    /// (a resize answer is one).
    Input,
}

/// The wake the trailing publish asks for, by what caused it.
///
/// Only plain PTY output may be dropped for a pane that is not on screen. An
/// input event that needs a repaint keeps its wake whatever the pane's
/// visibility: a resize answer for a hidden tab's sizing, a search or copy
/// reply the GUI polls for.
const fn trailing_repaint_request(cause: PublishCause) -> RepaintRequest {
    match cause {
        PublishCause::PtyRead => RepaintRequest::PtyOutput,
        PublishCause::Input => RepaintRequest::Requested,
    }
}

/// Whether the drains of one publish found window commands or finished-command
/// events, which the GUI only handles in a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrainedOutput {
    /// At least one window command or command event was drained.
    Produced,
    /// Neither was drained.
    Absent,
}

/// Whether the child's echo state differs from the one seen at the previous
/// PTY-output publish. The tab bar draws a lock for each tab's pane from the
/// live echo flag, so a change has to reach a frame even for a hidden pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EchoTransition {
    /// Echo went on or off since the previous PTY-output publish.
    Changed,
    /// Echo is as it was.
    Unchanged,
}

impl EchoTransition {
    fn between(previous: PtyEchoState, current: PtyEchoState) -> Self {
        if previous == current {
            Self::Unchanged
        } else {
            Self::Changed
        }
    }
}

/// Whether the pane's program-status records differ from those seen at the
/// previous PTY-output publish. The tab bar draws a badge for each tab's pane
/// from them, background tabs included, so a change has to reach a frame even
/// for a hidden pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProgramStatusTransition {
    /// A report was applied or a record removed since the previous
    /// PTY-output publish.
    Changed,
    /// The records are as they were.
    Unchanged,
}

impl ProgramStatusTransition {
    /// Compare two record generations.
    const fn between(previous: u64, current: u64) -> Self {
        if previous == current {
            Self::Unchanged
        } else {
            Self::Changed
        }
    }
}

/// Resolve a [`RepaintRequest::PtyOutput`] into a definite request. Every other
/// request is returned as it is, so a caller that asked for a wake keeps it
/// whatever the pane's visibility.
///
/// A pane in a background tab is not drawn, so a frame woken only by its plain
/// output runs the whole egui pass and presents nothing. Output is therefore
/// not woken for when the pane is [`PaneVisibility::Hidden`] and the publish
/// also drained no window commands or events, saw no echo change and no
/// program-status change. The snapshot is stored either way, so the frame that
/// shows the pane later loads the latest one. Time-driven snapshot changes are
/// not decided here: [`effective_repaint_request`] runs first and turns them
/// into a definite request, which this function leaves alone.
const fn resolve_pty_output_wake(
    requested: RepaintRequest,
    visibility: PaneVisibility,
    drained: DrainedOutput,
    echo: EchoTransition,
    program_status: ProgramStatusTransition,
) -> RepaintRequest {
    match requested {
        RepaintRequest::PtyOutput => match (visibility, drained, echo, program_status) {
            (
                PaneVisibility::Hidden,
                DrainedOutput::Absent,
                EchoTransition::Unchanged,
                ProgramStatusTransition::Unchanged,
            ) => RepaintRequest::NotRequested,
            _ => RepaintRequest::Requested,
        },
        RepaintRequest::Requested => RepaintRequest::Requested,
        RepaintRequest::NotRequested => RepaintRequest::NotRequested,
    }
}

/// Display-affecting state that changes with the passage of time rather than
/// in response to input: `?2026` synchronized updates auto-resume after their
/// timeout, an OSC 9;4 progress report expires when it goes stale, and a
/// chunked graphics transfer hold is released when its limit passes. All three
/// are applied inside `build_snapshot`, so a snapshot built for any event can
/// change what the GUI draws even when the event itself changed nothing.
///
/// The graphics hold is tracked by its monotonic expiry count rather than by
/// whether a hold is active: a transfer that completes normally ends its hold
/// without changing the count, so it adds no wake.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TimeDrivenState {
    synchronized_updates: SynchronizedUpdates,
    progress: ProgressReport,
    graphics_hold_expiries: u64,
}

impl TimeDrivenState {
    /// Read the time-driven state without mutating the emulator.
    fn capture(emulator: &TerminalEmulator) -> Self {
        Self {
            synchronized_updates: emulator.internal.modes.synchronized_updates.clone(),
            progress: emulator.internal.handler.progress(),
            graphics_hold_expiries: emulator.graphics_hold_expiries(),
        }
    }
}

/// The wake decision for a snapshot build: a caller that asked for no wake still
/// gets one if the build changed time-driven state (`before` differs from
/// `after`), because the GUI would otherwise keep showing the old frame until
/// unrelated activity. A caller that asked for a wake always gets it.
///
/// A [`RepaintRequest::PtyOutput`] that the build did not upgrade stays
/// `PtyOutput`: it is still conditional on the pane's visibility, which is read
/// only after the snapshot is stored (see [`publish_then_resolve_wake`]).
fn effective_repaint_request(
    requested: RepaintRequest,
    before: &TimeDrivenState,
    after: &TimeDrivenState,
) -> RepaintRequest {
    match requested {
        RepaintRequest::Requested => RepaintRequest::Requested,
        RepaintRequest::PtyOutput | RepaintRequest::NotRequested if before != after => {
            RepaintRequest::Requested
        }
        RepaintRequest::PtyOutput => RepaintRequest::PtyOutput,
        RepaintRequest::NotRequested => RepaintRequest::NotRequested,
    }
}

/// What the consumer thread reads to resolve a [`RepaintRequest::PtyOutput`]:
/// the pane's visibility, its echo flag and its program-status record
/// generation, with the echo state and generation seen by the previous
/// PTY-output publish.
struct PtyOutputWake {
    visibility: PaneVisibilityHandle,
    echo_off: Arc<AtomicBool>,
    last_echo: std::cell::Cell<PtyEchoState>,
    last_program_status: std::cell::Cell<u64>,
}

impl PtyOutputWake {
    fn new(visibility: PaneVisibilityHandle, echo_off: Arc<AtomicBool>) -> Self {
        let last_echo = std::cell::Cell::new(PtyEchoState::from_echo_off_flag(&echo_off));
        Self {
            visibility,
            echo_off,
            last_echo,
            // A pane starts with no records, whose generation is zero.
            last_program_status: std::cell::Cell::new(0),
        }
    }

    /// Resolve `requested`. The echo state and the program-status generation
    /// are recorded only when a PTY-output wake is being decided, so a change
    /// seen by a publish that decides no wake (a key echo, a child exit) is
    /// still seen by the next one.
    ///
    /// A publish whose build upgraded the request to `Requested` (a time-driven
    /// change) arrives here as `Requested`, so it skips the updates too. The
    /// cost is at most one spurious wake at the next PTY-output publish, which
    /// then reports a change that the upgraded wake already delivered; a
    /// change is never lost.
    fn resolve(
        &self,
        requested: RepaintRequest,
        drained: DrainedOutput,
        program_status_generation: u64,
    ) -> RepaintRequest {
        if requested != RepaintRequest::PtyOutput {
            return requested;
        }
        let now = PtyEchoState::from_echo_off_flag(&self.echo_off);
        let echo = EchoTransition::between(self.last_echo.replace(now), now);
        let program_status = ProgramStatusTransition::between(
            self.last_program_status.replace(program_status_generation),
            program_status_generation,
        );
        resolve_pty_output_wake(
            requested,
            self.visibility.get(),
            drained,
            echo,
            program_status,
        )
    }
}

/// Build a snapshot, publish it, and return the wake the publish asks for (see
/// [`effective_repaint_request`]). A [`RepaintRequest::PtyOutput`] comes back
/// unresolved unless the build upgraded it; resolve it with
/// [`publish_then_resolve_wake`], never before the snapshot is stored.
fn publish_snapshot(
    emulator: &mut TerminalEmulator,
    arc_swap: &ArcSwap<TerminalSnapshot>,
    requested: RepaintRequest,
) -> RepaintRequest {
    let before = TimeDrivenState::capture(emulator);
    let snap = emulator.build_snapshot();
    arc_swap.store(Arc::new(snap));
    effective_repaint_request(requested, &before, &TimeDrivenState::capture(emulator))
}

/// Publish the snapshot, then let `resolve` settle any conditional wake.
///
/// The order is the consumer's half of the handshake described in
/// [`super::pane_visibility`]: `resolve` reads the pane's visibility, and it
/// must do so after the new snapshot is stored. Read first, a pane that is
/// `Hidden` at the read but shown by a frame that loads the old snapshot just
/// before the store would keep the old content with no wake pending.
///
/// Only a [`RepaintRequest::PtyOutput`] is conditional. A definite request, and
/// one the build itself upgraded (synchronized-update resume, progress expiry),
/// reaches `resolve` as `Requested` and keeps its wake.
fn publish_then_resolve_wake(
    emulator: &mut TerminalEmulator,
    arc_swap: &ArcSwap<TerminalSnapshot>,
    requested: RepaintRequest,
    resolve: impl FnOnce(RepaintRequest) -> RepaintRequest,
) -> RepaintRequest {
    resolve(publish_snapshot(emulator, arc_swap, requested))
}

/// Whether the scrollback compaction/compression backlog still has work, which
/// decides if the idle arm re-arms at the compaction cadence or may disarm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompactionBacklog {
    Pending,
    Drained,
}

/// How long the PTY consumer's idle arm should sleep before its next wake, or
/// `None` to disarm it entirely (zero idle wakes).
///
/// The wake is the earliest of the compaction cadence (only while a backlog
/// remains) and the exact remaining time of each pending time-driven deadline:
/// OSC 9;4 progress staleness, the `?2026` synchronized-update timeout, the
/// chunked graphics transfer hold's limit and the time a waiting image-file
/// request has left to be answered. `None` for a deadline means "nothing
/// pending", never "fire now".
fn idle_wake_delay(
    backlog: CompactionBacklog,
    compaction_interval: std::time::Duration,
    progress_deadline: Option<std::time::Duration>,
    sync_deadline: Option<std::time::Duration>,
    graphics_deadline: Option<std::time::Duration>,
    image_consent_deadline: Option<std::time::Duration>,
) -> Option<std::time::Duration> {
    let time_driven = [
        progress_deadline,
        sync_deadline,
        graphics_deadline,
        image_consent_deadline,
    ]
    .into_iter()
    .flatten()
    .min();
    match backlog {
        CompactionBacklog::Pending => Some(time_driven.map_or(compaction_interval, |deadline| {
            deadline.min(compaction_interval)
        })),
        CompactionBacklog::Drained => time_driven,
    }
}

/// The backlog the idle arm acts on: `backlog`, or `Pending` while the cluster
/// table has a sweep due.
///
/// A program that redraws in place never changes the scrollback extent, so
/// without this the tick would stay disarmed while the table fills with dead
/// text and the sweep it exists for would never run. Armed this way the tick
/// re-arms at the compaction cadence until it sweeps; a sweep resets what
/// [`TerminalHandler::cluster_sweep_due`] reads, so it does not spin.
const fn backlog_with_cluster_sweep(
    backlog: CompactionBacklog,
    sweep: ClusterSweep,
) -> CompactionBacklog {
    match sweep {
        ClusterSweep::Due => CompactionBacklog::Pending,
        ClusterSweep::NotDue => backlog,
    }
}

/// The idle-arm timer for the emulator's current state: [`idle_wake_delay`]
/// applied to the live progress, synchronized-update, graphics-hold and
/// image-consent deadlines, with the backlog raised by [`backlog_with_cluster_sweep`].
fn idle_deadline_for(
    emulator: &TerminalEmulator,
    backlog: CompactionBacklog,
    compaction_interval: std::time::Duration,
) -> Receiver<std::time::Instant> {
    idle_wake_delay(
        backlog_with_cluster_sweep(backlog, emulator.internal.handler.cluster_sweep_due()),
        compaction_interval,
        emulator.internal.handler.time_until_progress_stale(),
        emulator.time_until_sync_updates_timeout(),
        emulator.time_until_graphics_hold_expires(),
        emulator.time_until_image_consent_expires(),
    )
    .map_or_else(crossbeam_channel::never, crossbeam_channel::after)
}

/// The paced-reply retry timer for the emulator's current state.
///
/// Armed at the delay [`TerminalEmulator::time_until_paced_retry`] reports
/// while a stream has a chunk staged or yielded (`ZERO` after a yield, which
/// fires at once), and `never()` otherwise, so a pane with no stream, or whose
/// streams all wait for input, takes no wake. It has its own select arm rather
/// than sharing the idle one: a retry writes replies only, so it must not also
/// run the idle arm's scrollback compaction and tick bookkeeping.
fn paced_deadline_for(emulator: &TerminalEmulator) -> Receiver<std::time::Instant> {
    emulator
        .time_until_paced_retry()
        .map_or_else(crossbeam_channel::never, crossbeam_channel::after)
}

/// What a paced retry left for the consumer to publish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PacedRetryOutcome {
    /// The pump wrote replies only; nothing is published.
    RepliesOnly,
    /// The pump queued window commands (a session ended and took its consent
    /// prompt back), which the GUI only learns of when they are forwarded.
    WindowCommandsQueued,
    /// The pump finished a file-transfer packet that had held the program's
    /// output back, and acted on that output: the screen changed without any
    /// input having been handed in, so a snapshot is published.
    OutputResumed,
}

/// Run the pump the paced retry timer asked for and return the timer to wait
/// on next, with what the pump left to publish.
///
/// A pump normally writes replies only: it changes nothing the GUI draws, so no
/// snapshot is published. It can also expire an idle file-transfer session,
/// which withdraws that session's consent prompt; the caller forwards that
/// command. And it can finish the packet that was holding output back, which
/// acts on that output.
fn run_paced_retry(
    emulator: &mut TerminalEmulator,
) -> (Receiver<std::time::Instant>, PacedRetryOutcome) {
    let _progress = emulator.pump_paced_replies(PumpTrigger::Timer);
    let outcome = if emulator.take_resumed_output() == ResumedOutput::Applied {
        PacedRetryOutcome::OutputResumed
    } else if emulator.internal.window_commands.is_empty() {
        PacedRetryOutcome::RepliesOnly
    } else {
        PacedRetryOutcome::WindowCommandsQueued
    };
    (paced_deadline_for(emulator), outcome)
}

/// The receiver the PTY-read arm of the consumer loop waits on.
///
/// While a file-transfer packet is partly applied, or an image-file request
/// waits for the user, the loop does not read the program's output (it would
/// only be kept back), so the pump's next step and the GUI's input are served
/// first; `idle` is a receiver that never yields. Not receiving is what
/// stalls the program: the reader thread's channel is bounded, so it fills, the
/// reader blocks in `send`, the kernel's buffer fills and the program blocks in
/// `write`. The pane's close must therefore drop `reads` (it is dropped when
/// the consumer thread ends), which is what ends a reader blocked that way.
fn read_arm_for<'a>(
    emulator: &TerminalEmulator,
    reads: &'a Receiver<PtyRead>,
    idle: &'a Receiver<PtyRead>,
) -> &'a Receiver<PtyRead> {
    match emulator.internal.handler.input_hold() {
        InputHold::Held => idle,
        InputHold::Flowing => reads,
    }
}

/// When a pane's program has ended: end its file transfers (the held packet
/// fails and its staged file is deleted) and act on the output that was
/// waiting behind it with OSC 5113 ignored, so its last words reach the
/// snapshot instead of being dropped with the pane. Calling it again is
/// harmless. Output read afterwards is applied directly, unless a change of the
/// image-file policy served later lets an image-file request ask the user
/// again and hold it; the drain of an ended program calls this again then.
fn finish_before_pane_ends(emulator: &mut TerminalEmulator) {
    emulator.finish_deferred_output();
}

/// Forward every window command the emulator has queued to the GUI, and say
/// whether there were any.
fn forward_queued_window_commands(
    emulator: &mut TerminalEmulator,
    budget: &WindowCommandBudget,
    admitted: &mut AdmittedConsents,
    window_cmd_tx: &Sender<WindowCommand>,
    dropped_reports: &AtomicU64,
    dropped_viewport: &AtomicU64,
) -> DrainedOutput {
    let cmds = std::mem::take(&mut emulator.internal.window_commands);
    let drained = if cmds.is_empty() {
        DrainedOutput::Absent
    } else {
        DrainedOutput::Produced
    };
    for cmd in cmds {
        let _receipt = forward_window_command(
            emulator,
            budget,
            admitted,
            cmd,
            window_cmd_tx,
            dropped_reports,
            dropped_viewport,
        );
    }
    drained
}

/// What the activity pump of one batch left that the GUI has to be told of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PumpWork {
    /// Whether window commands were forwarded.
    drained: DrainedOutput,
    /// Whether output that had waited behind a file-transfer packet was acted
    /// on.
    resumed: ResumedOutput,
}

/// The wake for a batch whose caller asked for none, once the pump has run:
/// a window command the GUI only handles in a frame, or output acted on with
/// no input to announce it, still needs one. Every other request is returned
/// as it is, so an input that already repaints is unchanged.
///
/// This is an upgrade to a definite [`RepaintRequest::Requested`], made before
/// the publish, so it passes through [`PtyOutputWake::resolve`] untouched.
const fn repaint_after_pump(requested: RepaintRequest, work: PumpWork) -> RepaintRequest {
    match (requested, work.drained, work.resumed) {
        (RepaintRequest::NotRequested, DrainedOutput::Produced, _)
        | (RepaintRequest::NotRequested, _, ResumedOutput::Applied) => RepaintRequest::Requested,
        _ => requested,
    }
}

/// Re-arm the idle tick and the paced-reply retry after a publish, as every
/// batch of input or output does: the scrollback backlog and the idle
/// deadline (`?2026` timeout, progress staleness) are worked out from the
/// state the publish left, and a `?2026` clock only starts inside the build.
fn rearm_after_publish(
    arming: &mut IdleTickArming,
    touch: ScrollbackTouch,
    emulator: &TerminalEmulator,
    compaction_interval: std::time::Duration,
) -> (Receiver<std::time::Instant>, Receiver<std::time::Instant>) {
    let backlog = arming.after_event(touch, emulator);
    (
        idle_deadline_for(emulator, backlog, compaction_interval),
        paced_deadline_for(emulator),
    )
}

/// What the trailing step of every batch of input or output needs besides the
/// emulator and the channels it publishes to.
struct BatchPublisher<'a> {
    budget: &'a WindowCommandBudget,
    admitted: &'a std::cell::RefCell<AdmittedConsents>,
    dropped_reports: &'a AtomicU64,
    dropped_viewport: &'a AtomicU64,
    recording_pane_id: u32,
    /// The command text in flight to the GUI.
    command_text_budget: &'a std::cell::RefCell<CommandTextBudget>,
    command_event_tx: &'a Sender<CommandFinishedEvent>,
    output_wake: &'a PtyOutputWake,
}

impl BatchPublisher<'_> {
    /// End a batch: give the paced reply streams their turn, forward the
    /// window commands and finished-command events that produced, publish a
    /// snapshot, and return whether the GUI is to be woken.
    ///
    /// `requested` is what the caller knows of the batch. It is raised to a
    /// wake when the pump itself changed what the GUI draws (see
    /// [`repaint_after_pump`]), and a PTY-output wake is then settled against
    /// the pane's visibility after the snapshot is stored (see
    /// [`publish_then_resolve_wake`]). The consumer thread asks the GUI for a
    /// frame when the result is [`RepaintRequest::Requested`].
    fn publish(
        &self,
        emulator: &mut TerminalEmulator,
        window_cmd_tx: &Sender<WindowCommand>,
        arc_swap: &ArcSwap<TerminalSnapshot>,
        requested: RepaintRequest,
    ) -> RepaintRequest {
        // Every batch of input and PTY reads ends here, so this is where
        // paced reply streams get their turn. The pump writes replies, and
        // can also end an idle or disabled file-transfer session, which
        // queues the withdrawal of its consent prompt; those are forwarded
        // with the commands the input itself produced.
        let pump_work = pump_and_forward_window_commands(
            emulator,
            self.budget,
            &mut self.admitted.borrow_mut(),
            window_cmd_tx,
            self.dropped_reports,
            self.dropped_viewport,
        );

        // Finished-command events queued by the FTCS OSC 133 D handler go to
        // the GUI tagged with this pane's id.
        let events = emulator.internal.handler.drain_command_events();
        let drained = if pump_work.drained == DrainedOutput::Produced || !events.is_empty() {
            DrainedOutput::Produced
        } else {
            DrainedOutput::Absent
        };
        forward_command_events(
            events,
            emulator,
            &mut self.command_text_budget.borrow_mut(),
            self.recording_pane_id,
            self.command_event_tx,
        );

        let program_status_generation = emulator.internal.handler.program_status().generation();
        let requested = repaint_after_pump(requested, pump_work);
        publish_then_resolve_wake(emulator, arc_swap, requested, |published| {
            self.output_wake
                .resolve(published, drained, program_status_generation)
        })
    }
}

/// What the loop arms again after a paced retry.
struct PacedRetryRearm {
    /// The next paced retry.
    paced: Receiver<std::time::Instant>,
    /// The idle tick, when the retry published output and the arm was worked
    /// out again; `None` leaves the idle tick as it was.
    idle: Option<Receiver<std::time::Instant>>,
}

/// Run a paced retry and what follows it.
///
/// A retry that only wrote replies changes nothing but the next retry. One
/// that queued window commands or acted on output that had waited behind a
/// file-transfer packet is handed to `publish`, which forwards and publishes
/// it and wakes the GUI; the publish can have started a `?2026` clock or
/// touched scrollback, so the idle arm is then worked out again, as after any
/// other output.
fn after_paced_retry(
    emulator: &mut TerminalEmulator,
    arming: &mut IdleTickArming,
    compaction_interval: std::time::Duration,
    publish: impl FnOnce(&mut TerminalEmulator),
) -> PacedRetryRearm {
    let (paced, outcome) = run_paced_retry(emulator);
    if outcome == PacedRetryOutcome::RepliesOnly {
        return PacedRetryRearm { paced, idle: None };
    }
    publish(emulator);
    let (idle, paced) = rearm_after_publish(
        arming,
        ScrollbackTouch::Untouched,
        emulator,
        compaction_interval,
    );
    PacedRetryRearm {
        paced,
        idle: Some(idle),
    }
}

/// Give the paced reply streams their turn and forward the window commands the
/// pump or the input before it queued.
fn pump_and_forward_window_commands(
    emulator: &mut TerminalEmulator,
    budget: &WindowCommandBudget,
    admitted: &mut AdmittedConsents,
    window_cmd_tx: &Sender<WindowCommand>,
    dropped_reports: &AtomicU64,
    dropped_viewport: &AtomicU64,
) -> PumpWork {
    let _progress = emulator.pump_paced_replies(PumpTrigger::Activity);
    // The caller publishes a snapshot next, so output this pump acted on is
    // published with it and need not be signalled again by a later retry; the
    // signal is handed back so the caller can wake the GUI for it.
    let resumed = emulator.take_resumed_output();
    let drained = forward_queued_window_commands(
        emulator,
        budget,
        admitted,
        window_cmd_tx,
        dropped_reports,
        dropped_viewport,
    );
    PumpWork { drained, resumed }
}

/// Classify one window command the emulator produced, admit it against
/// `budget`, and send it to the GUI.
///
/// A command dropped over its class cap is counted and, when it is a consent
/// request, answered "not asked" to its owner instead of being sent; that
/// answer's receipt is returned. The result is `None` when the command was
/// sent, or was dropped and was not a consent request.
#[must_use]
fn forward_window_command(
    emulator: &mut TerminalEmulator,
    budget: &WindowCommandBudget,
    admitted: &mut AdmittedConsents,
    cmd: WindowManipulation,
    window_cmd_tx: &Sender<WindowCommand>,
    dropped_reports: &AtomicU64,
    dropped_viewport: &AtomicU64,
) -> Option<ConsentReceipt> {
    let wc = classify_window_command(cmd);
    // Both classes are capped.  Reports because each one makes the GUI answer
    // through `input_tx`; Viewport commands because they can carry large
    // payloads (clipboard writes, notifications) and a GUI that is not
    // draining must not let them pile up.  Admission counts the command; if
    // the send then fails the pane is gone and the count no longer matters.
    if admit_window_command(budget, admitted, &wc) == CommandAdmission::Dropped {
        let counter = match CommandClass::of(&wc) {
            CommandClass::Report | CommandClass::KittyClipboardWrite => dropped_reports,
            CommandClass::Viewport => dropped_viewport,
        };
        return refuse_dropped_command(emulator, &wc, counter);
    }
    send_or_log!(window_cmd_tx, wc, "Failed to send window command to GUI");
    None
}

/// What an input event did to the scrollback rows the idle tick maintains.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScrollbackTouch {
    /// The event left every scrollback row as it was. A search corpus is
    /// such an event: it reads compacted and compressed rows without
    /// restoring them.
    Untouched,
    /// The event resized the window or erased the scrollback. A resize can
    /// rebuild every scrollback row as uncompacted (a reflow) and moves the
    /// first visible row backwards when the window grows, so it is never
    /// judged by the scrollback extent alone.
    Reshaped,
    /// The event read scrollback rows. A read decompacts rows and warms the
    /// per-row caches that the idle tick releases again.
    Read,
}

/// How an input event touches scrollback, for [`IdleTickArming::after_event`].
///
/// Total (no wildcard arm), so a future `InputEvent` variant forces an
/// explicit decision here.
const fn input_event_scrollback_touch(event: &InputEvent) -> ScrollbackTouch {
    match event {
        InputEvent::Key(_)
        | InputEvent::KeyReport(_)
        | InputEvent::PointerInput(_)
        | InputEvent::FocusChange(_)
        | InputEvent::HostCapabilitiesChange(_)
        | InputEvent::BackgroundTransparencyChange(_)
        | InputEvent::FileTransferBypassChange(_)
        | InputEvent::Reply(_)
        | InputEvent::ReflowApplied(_)
        | InputEvent::ThemeChange(_)
        | InputEvent::ColorSchemeUpdate(_)
        | InputEvent::AutoDetectUrls(_)
        | InputEvent::WordCharactersChange(_)
        | InputEvent::Consent { .. }
        | InputEvent::RequestSearchBuffer
        // Its line can push a row into scrollback, which the extent shows.
        | InputEvent::KeepEndedPane
        | InputEvent::CursorConfigChange(_) => ScrollbackTouch::Untouched,
        // A reset clears the screen and can discard scrollback, like an
        // erase, so the tick must look again.
        InputEvent::Resize(..) | InputEvent::ClearScrollback | InputEvent::ResetTerminal => {
            ScrollbackTouch::Reshaped
        }
        InputEvent::ScrollView { .. }
        | InputEvent::ExtractSelection { .. }
        | InputEvent::ResolveSelectionUnit { .. } => ScrollbackTouch::Read,
    }
}

/// Decides, after each event, whether the idle compaction tick is armed.
///
/// The tick only has work when scrollback rows exist that are not yet
/// compacted or compressed, or when a read left caches to release. Re-arming it
/// after every event cost a wake and two scans of the scrollback per update even
/// when nothing had entered scrollback. The tick is armed when any of these
/// holds, and stays armed until a tick finds nothing to do:
///
/// - the last tick left a backlog;
/// - the scrollback extent changed: rows left the visible window, were
///   evicted or erased, or the active screen switched;
/// - the event resized the window, erased scrollback or read it
///   ([`ScrollbackTouch`]).
///
/// Only a scroll offset change and a selection extraction or lookup count as
/// reads of scrollback. A search corpus restores nothing. A snapshot build while the view is
/// scrolled back, and output that rewrites rows already in view, also read
/// scrollback rows (decompacting them and warming their caches) but arm
/// nothing. The cost is bounded by the window height: at most one window's
/// worth of rows stays decompressed until something arms the tick again.
#[derive(Debug, Clone, PartialEq, Eq)]
struct IdleTickArming {
    backlog: CompactionBacklog,
    extent: Option<(RowNumber, RowNumber)>,
}

impl IdleTickArming {
    /// Starts armed: nothing is known about the scrollback yet.
    fn new(emulator: &TerminalEmulator) -> Self {
        Self {
            backlog: CompactionBacklog::Pending,
            extent: emulator.internal.handler.buffer().scrollback_extent(),
        }
    }

    /// The backlog to arm the idle tick with after `touch` and whatever the
    /// emulator did with it. The extent is compared for inequality, not for
    /// advance: it moves backwards when a taller window pulls rows back into
    /// view.
    fn after_event(
        &mut self,
        touch: ScrollbackTouch,
        emulator: &TerminalEmulator,
    ) -> CompactionBacklog {
        let extent = emulator.internal.handler.buffer().scrollback_extent();
        if touch != ScrollbackTouch::Untouched || extent != self.extent {
            self.backlog = CompactionBacklog::Pending;
        }
        self.extent = extent;
        self.backlog
    }

    /// Arm the tick regardless of what changed (a pane whose child ended).
    fn force_pending(&mut self, emulator: &TerminalEmulator) -> CompactionBacklog {
        self.extent = emulator.internal.handler.buffer().scrollback_extent();
        self.backlog = CompactionBacklog::Pending;
        self.backlog
    }

    /// Record what a tick left behind.
    const fn ticked(&mut self, backlog: CompactionBacklog) {
        self.backlog = backlog;
    }
}

/// The outcome of [`coalesce_queued_resizes`]: the input to process now, and
/// the event (if any) that ended the run of queued resizes and must be
/// processed immediately after it.
struct CoalescedInput {
    /// The input to process now: the LAST of a run of queued resizes, or the
    /// received message unchanged when it was not a resize.
    now: Result<InputEvent, RecvError>,
    /// The message the drain took off the channel that was not a resize: a
    /// non-resize event, or `Err` when the drain found the channel closed.
    /// `None` when the drain stopped on an empty queue (or never ran).
    next: Option<Result<InputEvent, RecvError>>,
}

/// Collapse a run of queued `InputEvent::Resize`s into its last member.
///
/// The GUI sends one `Resize` per frame in which a pane's cell grid changes,
/// so a drag queues one per frame. A width change reflows the whole
/// scrollback (tens of milliseconds at the default depth), and before this
/// every queued size was reflowed in full, in order, with no snapshot
/// published in between: the view caught up with the pointer only after the
/// backlog drained. Only the last size of a run matters, so when `first` is a
/// `Resize` this drains any further queued input non-blockingly (`try_recv`)
/// and keeps only the latest `Resize`.
///
/// Ordering rule: a `Resize` is dropped only when a LATER `Resize` supersedes
/// it. The first non-resize message ends the drain and is returned in
/// [`CoalescedInput::next`] for the caller to process right after the
/// coalesced resize, so no key, paste, mouse report, focus change or any
/// other event is ever reordered across a resize. A non-`Resize` `first` is
/// returned untouched without touching the channel.
///
/// The skipped sizes never reach the emulator, the child process
/// (`TIOCSWINSZ`) or a FREC recording.
fn coalesce_queued_resizes(
    first: Result<InputEvent, RecvError>,
    rx: &Receiver<InputEvent>,
) -> CoalescedInput {
    if !matches!(first, Ok(InputEvent::Resize(..))) {
        return CoalescedInput {
            now: first,
            next: None,
        };
    }

    let mut latest = first;
    loop {
        match rx.try_recv() {
            Ok(resize @ InputEvent::Resize(..)) => latest = Ok(resize),
            Ok(other) => {
                return CoalescedInput {
                    now: latest,
                    next: Some(Ok(other)),
                };
            }
            Err(TryRecvError::Empty) => {
                return CoalescedInput {
                    now: latest,
                    next: None,
                };
            }
            Err(TryRecvError::Disconnected) => {
                return CoalescedInput {
                    now: latest,
                    next: Some(Err(RecvError)),
                };
            }
        }
    }
}

/// The GUI-side endpoints needed to communicate with a single PTY tab.
///
/// Returned by [`spawn_pty_tab`] after the PTY consumer thread has been
/// launched.  All fields are consumed by `gui::tabs::Tab` (or by `gui::run()`
/// for the initial single-tab path).
pub struct TabChannels {
    /// Lock-free snapshot handle published by the PTY consumer thread.
    pub arc_swap: Arc<ArcSwap<TerminalSnapshot>>,

    /// Sender for input events (key, resize, focus) to the PTY thread.
    ///
    /// Unbounded on purpose: it carries keystrokes, which must never be
    /// dropped.  The replies the GUI sends on it are bounded at the source
    /// instead, by the per-pane `window_cmd_budget` report cap.
    pub input_tx: Sender<InputEvent>,

    /// Receiver for window commands from the PTY thread.
    pub window_cmd_rx: Receiver<WindowCommand>,

    /// Receiver for clipboard text extraction responses from the PTY thread.
    pub clipboard_rx: Receiver<String>,

    /// Receiver for full-buffer search content from the PTY thread.
    ///
    /// When the GUI sends `InputEvent::RequestSearchBuffer`, the PTY thread
    /// concatenates scrollback + visible `TChar` data and sends it here.
    /// The reply carries the buffer extent (row base + row count) at the time
    /// the corpus was captured, used by the GUI to detect stale responses and
    /// to number matches.
    pub search_buffer_rx: Receiver<SearchCorpus>,

    /// Signals that the PTY process has exited.
    ///
    /// The PTY consumer thread sends a [`PaneDeath`] on this channel when the
    /// child process exits or the PTY read channel closes.  The GUI polls this
    /// to close the pane ([`PaneDeath::Closed`]) or to keep it open showing
    /// the child's last output ([`PaneDeath::Held`]).  Either way the thread
    /// serves the pane until the pane is dropped.
    pub pty_dead_rx: Receiver<PaneDeath>,

    /// Receiver for [`CommandFinishedEvent`]s produced by OSC 133 D markers.
    ///
    /// The PTY consumer thread drains `TerminalHandler::drain_command_events`
    /// after each batch and forwards every finished `CommandBlock` here,
    /// tagged with this pane's `recording_pane_id`. The GUI uses this to
    /// populate per-pane recent-command history and ultimately
    /// to drive notifications and visual indicators.
    pub command_event_rx: Receiver<CommandFinishedEvent>,

    /// Shared atomic flag reflecting whether the PTY slave currently has
    /// `ECHO` disabled (i.e. a password prompt is active).
    ///
    /// The GUI reads this directly every frame (via `Relaxed` atomic load)
    /// instead of going through `TerminalSnapshot`, because snapshots are
    /// only published on PTY output — if the shell is idle waiting for a
    /// password, the snapshot would be stale.
    pub echo_off: Arc<AtomicBool>,

    /// Per-pane budget for [`WindowCommand`]s the PTY thread has sent on
    /// `window_cmd_rx` that the GUI has not drained yet.
    ///
    /// The PTY thread admits a command only while its class is below its cap
    /// (see `WindowCommandBudget::admit`); the GUI releases one per command
    /// it drains (see `WindowCommandBudget::release`).  It bounds the
    /// `window_cmd_rx` backlog, and so the replies the GUI can send back on
    /// `input_tx`, while the GUI is not draining (for example a minimised
    /// window that is not redrawing).
    pub window_cmd_budget: WindowCommandBudget,

    /// Whether this pane's tab is the one its window shows. The GUI writes it
    /// each frame; the PTY consumer thread reads it to decide whether plain
    /// output is worth a frame. See [`PaneVisibilityHandle`].
    pub visibility: PaneVisibilityHandle,

    /// OS process ID of the PTY child shell.
    ///
    /// Used for CWD discovery via `crate::gui::platform::read_cwd` when
    /// saving layouts or building recording topology snapshots.
    /// `None` on platforms where `portable_pty` cannot report the PID.
    pub child_pid: Option<u32>,

    /// Per-pane shell-history seed populated asynchronously by
    /// [`crate::gui::shell_history::spawn_loader`] at spawn time.
    ///
    /// `OnceLock` is empty until the loader thread reads and parses the
    /// shell's history file; thereafter it holds at most
    /// [`crate::gui::shell_history::HISTORY_SEED_CAP`] entries.  Consumed
    /// by the Quick Command History Palette to surface
    /// historical commands alongside the live `recent_commands` ring.
    /// Empty for non-shell programs and for shells freminal does not
    /// recognise.
    pub history_seed: crate::gui::shell_history::SharedSeededHistory,

    /// Resolved shell program (if any), used by the GUI to re-trigger the
    /// shell-history loader when `OSC 1338 ; HISTFILE=<path>` arrives so
    /// the right parser is selected.  `None` when a positional `command`
    /// was specified or when no shell could be resolved.
    pub shell_program: Option<std::path::PathBuf>,

    /// The grid `(columns, rows)` the PTY and the terminal model were created
    /// at.
    ///
    /// Both start at this grid, so it has in effect already been sent to the
    /// pane.  [`crate::gui::panes::Pane::from_channels`] seeds the pane's
    /// last-sent size from it, so a pane spawned at its real size is not sent a
    /// redundant `Resize` (and the child no redundant `SIGWINCH`) on its first
    /// frame.  `(0, 0)` means "nothing sent yet" and forces a resend.
    pub spawn_grid: (usize, usize),

    /// The pixel size `(width, height)` of one cell the pane was spawned at.
    ///
    /// The cell size the spawn was measured at, not a quotient of the PTY's
    /// pixel size: it is the very value the frame loop compares against, so a
    /// pane spawned at its real cell size is not sent a `Resize` for a rounding
    /// difference. [`crate::gui::panes::Pane::from_channels`] seeds the pane's
    /// last-sent cell size from it. `(0, 0)` when `spawn_grid` is `(0, 0)`.
    pub spawn_cell_px: (usize, usize),
}

/// What a pane is spawned at: the size its child and model start with, and the
/// cell pixel size that size was measured from.
///
/// The two travel together because the PTY size alone does not say what the
/// cell size was (a pixel size is the grid at the cell size, and is `0` before
/// the font is measured). The GUI measures the cell once per spawn and the
/// frame loop compares against that same measurement.
#[derive(Debug, Clone)]
pub struct SpawnSize {
    /// The size the child process and the terminal model start at.
    pub terminal: FreminalTerminalSize,
    /// The pixel size `(width, height)` of one cell the size was measured at.
    pub cell_px: (usize, usize),
}

/// Most Report-class window commands that may be outstanding (sent by the PTY
/// thread, not yet drained by the GUI) for one pane.
///
/// A report request (`CSI 14 t`, an OSC 52 query, an OSC 99 display, ...) is
/// answered by the GUI, so each one costs a queue entry now and a reply later.
/// The cap is generous: a legitimate application has a handful in flight.
/// Beyond it the request is dropped, and the application sees an unanswered
/// query, exactly as it does when the terminal drops a reply.
///
/// `input_tx`, which carries the answers back to the PTY thread, stays
/// unbounded on purpose: it also carries keystrokes, which must never be
/// dropped.  Its reply traffic is bounded by this cap instead.
pub(crate) const MAX_OUTSTANDING_REPORTS: usize = 256;

/// Most kitty clipboard writes (`OSC 5522`) that may be in the pipeline for one
/// pane, from admission until the PTY thread has taken the answer.
///
/// A write can hold up to 64 MiB, so it is not counted with the other commands
/// and not charged to [`MAX_OUTSTANDING_VIEWPORT_BYTES`]. The slot is taken when
/// the PTY thread forwards the write and freed only when that thread consumes
/// the write's answer (`GuiReply::KittyClipboardWrite`, success, failure or
/// refusal; see [`WindowCommandBudget::release_kitty_write_answer`]), not when
/// the GUI drains the command. So a pane has at most one write queued for the
/// GUI, in flight, or answered and waiting in `input_tx`, which makes the
/// answers waiting in `input_tx` a hard bound of one per pane, independent of
/// how fast the GUI drains or the PTY thread reads. A second write meanwhile is
/// refused (the pane answers `EBUSY` at once, without taking a slot), never
/// queued behind it.
pub(crate) const MAX_OUTSTANDING_KITTY_CLIPBOARD_WRITES: usize = 1;

/// Most Viewport-class window commands that may be outstanding for one pane.
///
/// Viewport commands produce no reply, but they are not small: they include
/// OSC 52 clipboard writes (`SetClipboard`, up to the parser's payload limit),
/// OSC 9 / OSC 777 notifications and window titles, so a GUI that is not
/// draining (a minimised window that is not redrawing) would otherwise let the
/// channel grow without bound.  The cap is far above anything a legitimate
/// application queues between two frames.
///
/// Trade-off: under a flood against a stalled GUI, commands beyond the cap are
/// dropped, including intermediate title updates (`SetTitleBarText`), clipboard
/// writes and notifications.  The newest commands are the ones lost, so a title
/// set during the flood may never show; the first command to be refused is
/// logged at warn level.
pub(crate) const MAX_OUTSTANDING_VIEWPORT_COMMANDS: usize = 4096;

/// Most payload bytes that Viewport-class window commands may hold in flight for
/// one pane.
///
/// [`MAX_OUTSTANDING_VIEWPORT_COMMANDS`] counts messages, and a message can be
/// a clipboard write or notification of up to the parser's payload limit
/// (about 1 MiB), so the message cap alone would let a stalled GUI hold
/// gigabytes.  This bounds the sum of [`payload_bytes`] over the commands
/// queued, of either class (OSC 99 reports carry icons).  A single command larger than the cap is admitted only into an empty
/// byte budget, the same exception the reply budget makes, so one legitimate
/// large clipboard write is never refused outright.
pub(crate) const MAX_OUTSTANDING_VIEWPORT_BYTES: usize = 16 * 1024 * 1024;

/// Heap payload size, in bytes, that a window manipulation holds while queued.
///
/// Counts the variable-length strings of the variants an application controls
/// the size of: OSC 52 clipboard writes (content), OSC 9 / 777
/// notifications (title and body), title-bar text and icon names.  Every other variant is
/// fixed-size and counts as 0.
pub(crate) fn payload_bytes(manipulation: &WindowManipulation) -> usize {
    match manipulation {
        WindowManipulation::SetClipboard(_, content) => content.len(),
        WindowManipulation::Notification { title, body, .. } => title
            .as_ref()
            .map_or(0, String::len)
            .saturating_add(body.len()),
        WindowManipulation::SetTitleBarText(text) | WindowManipulation::SetIconName(text) => {
            text.len()
        }
        // OSC 99 carries an icon (up to the OSC cap) plus title and body.
        WindowManipulation::Notification99(data) => data
            .title
            .len()
            .saturating_add(data.body.as_ref().map_or(0, String::len))
            .saturating_add(data.icon_data.as_ref().map_or(0, Vec::len)),
        WindowManipulation::Osc99CacheIcon { key, data } => key.len().saturating_add(data.len()),
        // The request's path and name text; the id, kind and flags are fixed-size.
        WindowManipulation::RequestConsent { protocol, .. } => protocol.payload_bytes(),
        // Deliberately not counted: a kitty clipboard write
        // (`SetClipboardContent`) has its own class, one outstanding per pane,
        // so its data (up to the write cap) is bounded without competing with,
        // or being refused by, the viewport byte budget that notifications
        // and OSC 52 writes share.
        _ => 0,
    }
}

/// The consent request to refuse when `cmd` is dropped over budget. Only a
/// request has an emulator waiting on its answer; a dropped withdrawal or any
/// other command implies nothing to refuse.
const fn consent_to_refuse(cmd: &WindowCommand) -> Option<ConsentId> {
    match cmd {
        WindowCommand::Report(WindowManipulation::RequestConsent { id, .. }) => Some(*id),
        WindowCommand::Report(_) | WindowCommand::Viewport(_) => None,
    }
}

/// Which budget class `cmd` is counted against.
///
/// Commands the GUI answers through `input_tx` are Reports; everything else is
/// a Viewport command.
const fn classify_window_command(cmd: WindowManipulation) -> WindowCommand {
    match &cmd {
        WindowManipulation::ReportWindowState
        | WindowManipulation::ReportWindowPositionWholeWindow
        | WindowManipulation::ReportWindowPositionTextArea
        | WindowManipulation::ReportWindowSizeInPixels
        | WindowManipulation::ReportRootWindowSizeInPixels
        | WindowManipulation::ReportIconLabel
        | WindowManipulation::ReportTitle
        | WindowManipulation::QueryClipboard(..)
        // OSC 99 display and control requests drive reverse replies
        // back to the originating pane's input_tx, so they are classified as Report like
        // the other PTY-response-producing variants above. Icon
        // priming (`g=`) is not answered, but it is OSC 99 state
        // for the notifications it serves, not a viewport change,
        // so it travels with them.
        | WindowManipulation::Notification99(_)
        | WindowManipulation::Osc99Control { .. }
        | WindowManipulation::Osc99CacheIcon { .. }
        // A consent request is answered back through `input_tx`, so
        // it is a Report; its withdrawal travels with it so the two
        // reach the GUI in the order they were made.
        // A kitty clipboard write is answered the same way; it is a Report
        // with a class of its own (see `CommandClass::KittyClipboardWrite`).
        | WindowManipulation::SetClipboardContent { .. }
        // A kitty clipboard read is answered through `input_tx` too, so it
        // is an ordinary Report. At most one read per pane is in flight (the
        // handler answers a second `EBUSY`), so it needs no class of its own.
        | WindowManipulation::ReadClipboardContent { .. }
        | WindowManipulation::RequestConsent { .. }
        // The notice that image files were refused is a Report too: it
        // travels in order with the consent requests it follows.
        | WindowManipulation::KittyFileImagesRefused(_)
        | WindowManipulation::WithdrawConsent(_) => {
            WindowCommand::Report(cmd)
        }
        _ => WindowCommand::Viewport(cmd),
    }
}

/// Outcome of asking whether another window command may be queued for the GUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandAdmission {
    /// The command was counted and should be sent.
    Admitted,
    /// The command's class is at its cap; the command must be dropped.
    Dropped,
}

/// Which budget a [`WindowCommand`] is counted against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandClass {
    Report,
    Viewport,
    /// A finished kitty clipboard write (`OSC 5522`): a Report in that the GUI
    /// answers it, but counted apart, one at a time, and outside the viewport
    /// byte budget.
    KittyClipboardWrite,
}

impl CommandClass {
    const fn of(command: &WindowCommand) -> Self {
        match command {
            WindowCommand::Report(WindowManipulation::SetClipboardContent { .. }) => {
                Self::KittyClipboardWrite
            }
            WindowCommand::Report(_) => Self::Report,
            WindowCommand::Viewport(_) => Self::Viewport,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Report => "report",
            Self::Viewport => "viewport",
            Self::KittyClipboardWrite => "kitty clipboard write",
        }
    }

    const fn cap(self) -> usize {
        match self {
            Self::Report => MAX_OUTSTANDING_REPORTS,
            Self::Viewport => MAX_OUTSTANDING_VIEWPORT_COMMANDS,
            Self::KittyClipboardWrite => MAX_OUTSTANDING_KITTY_CLIPBOARD_WRITES,
        }
    }
}

/// The per-pane counters bounding the `window_cmd_rx` backlog.
///
/// One counter covers Report-class commands (`MAX_OUTSTANDING_REPORTS`), one
/// Viewport-class commands (`MAX_OUTSTANDING_VIEWPORT_COMMANDS`) and one the
/// payload bytes those commands hold, of either class
/// (`MAX_OUTSTANDING_VIEWPORT_BYTES`; OSC 99 reports carry icons).
///
/// Shared between the PTY consumer thread, the only caller of
/// `admit` and the only incrementer, and the GUI, which only
/// `release`s.  Plain atomics: no lock is involved.  Cloning
/// shares the same counters.
#[derive(Debug, Clone, Default)]
pub struct WindowCommandBudget {
    pub(crate) reports: Arc<AtomicUsize>,
    pub(crate) viewport: Arc<AtomicUsize>,
    pub(crate) viewport_bytes: Arc<AtomicUsize>,
    pub(crate) kitty_clipboard_writes: Arc<AtomicUsize>,
}

impl WindowCommandBudget {
    const fn counter(&self, class: CommandClass) -> &Arc<AtomicUsize> {
        match class {
            CommandClass::Report => &self.reports,
            CommandClass::Viewport => &self.viewport,
            CommandClass::KittyClipboardWrite => &self.kitty_clipboard_writes,
        }
    }

    /// Bytes `command` counts against [`MAX_OUTSTANDING_VIEWPORT_BYTES`]: its
    /// [`payload_bytes`], for either class (an OSC 99 report can carry an
    /// icon).
    fn counted_bytes(command: &WindowCommand) -> usize {
        match command {
            WindowCommand::Viewport(manipulation) | WindowCommand::Report(manipulation) => {
                payload_bytes(manipulation)
            }
        }
    }

    /// Admit one more outstanding command of `command`'s class, or refuse it at
    /// the cap.
    ///
    /// A command of either class is also refused when its payload would take the bytes
    /// in flight past [`MAX_OUTSTANDING_VIEWPORT_BYTES`], unless the byte budget
    /// is empty (so a single oversized command still gets through).
    ///
    /// Admission counts the command, so the caller sends it when this returns
    /// [`CommandAdmission::Admitted`] and drops it otherwise.  The GUI only
    /// decrements, so the loads below can only be stale in the cautious
    /// direction, and the PTY thread, the only incrementer, makes the check and
    /// the increment without interleaving with another admission.
    pub(crate) fn admit(&self, command: &WindowCommand) -> CommandAdmission {
        let class = CommandClass::of(command);
        let outstanding = self.counter(class);
        if outstanding.load(Ordering::Relaxed) >= class.cap() {
            return CommandAdmission::Dropped;
        }
        let bytes = Self::counted_bytes(command);
        if bytes > 0 {
            let queued = self.viewport_bytes.load(Ordering::Relaxed);
            if queued > 0 && queued.saturating_add(bytes) > MAX_OUTSTANDING_VIEWPORT_BYTES {
                return CommandAdmission::Dropped;
            }
            self.viewport_bytes.fetch_add(bytes, Ordering::Relaxed);
        }
        // Counted before the send, so the GUI cannot release it before it is added.
        outstanding.fetch_add(1, Ordering::Relaxed);
        CommandAdmission::Admitted
    }

    /// Count a withdrawal that cancels an admitted request, without the cap
    /// check.
    ///
    /// The Report counter is still incremented, so the GUI's unconditional
    /// [`release`](Self::release) of the drained withdrawal stays symmetric and
    /// no counter can under-count.  The Report counter can therefore stand above
    /// `MAX_OUTSTANDING_REPORTS` by at most the number of admitted, unanswered
    /// requests, because the caller lets a withdrawal through only once per
    /// such request.  A withdrawal carries no payload bytes.
    fn admit_matched_withdrawal(&self) -> CommandAdmission {
        // Counted before the send, so the GUI cannot release it before it is added.
        self.reports.fetch_add(1, Ordering::Relaxed);
        CommandAdmission::Admitted
    }

    /// Count the notice that image files were refused, without the cap check.
    ///
    /// The emulator raises it once for the pane's whole lifetime and will not
    /// raise it again, so dropping it at the cap would silence it for good: a
    /// program that fills the Report budget first could keep the user from
    /// ever being told. Letting it through is bounded because the Report
    /// counter can stand above `MAX_OUTSTANDING_REPORTS` by at most one per
    /// pane for this. The counter is still incremented, so the GUI's
    /// unconditional [`release`](Self::release) of the drained command stays
    /// symmetric. The notice carries no payload bytes.
    fn admit_latched_notice(&self) -> CommandAdmission {
        // Counted before the send, so the GUI cannot release it before it is added.
        self.reports.fetch_add(1, Ordering::Relaxed);
        CommandAdmission::Admitted
    }

    /// Release one outstanding command of `command`'s class and its payload
    /// bytes; the GUI calls this once per command it drains.  Saturates at zero
    /// so a mismatch can never wrap a counter.
    ///
    /// A kitty clipboard write is the exception: its slot is held until its
    /// answer reaches the PTY thread, so draining the command releases nothing
    /// (it carries no counted bytes either). See
    /// [`Self::release_kitty_write_answer`].
    pub(crate) fn release(&self, command: &WindowCommand) {
        if CommandClass::of(command) == CommandClass::KittyClipboardWrite {
            return;
        }
        // The closures always return `Some`, so the updates cannot fail.
        let _ = self.counter(CommandClass::of(command)).try_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |n| Some(n.saturating_sub(1)),
        );
        let bytes = Self::counted_bytes(command);
        if bytes > 0 {
            let _ = self
                .viewport_bytes
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                    Some(n.saturating_sub(bytes))
                });
        }
    }

    /// Free the kitty clipboard write slot: the PTY thread has consumed the
    /// answer to the one admitted write. Called once per answer; saturates at
    /// zero so a mismatch can never wrap the counter.
    pub(crate) fn release_kitty_write_answer(&self) {
        let _ = self
            .kitty_clipboard_writes
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                Some(n.saturating_sub(1))
            });
    }

    /// Commands of `class` currently counted as outstanding.
    #[cfg(test)]
    fn outstanding(&self, class: CommandClass) -> usize {
        self.counter(class).load(Ordering::Relaxed)
    }

    /// Viewport payload bytes currently counted as outstanding.
    #[cfg(test)]
    fn outstanding_bytes(&self) -> usize {
        self.viewport_bytes.load(Ordering::Relaxed)
    }
}

/// The consent requests this pane's budget admitted that have been neither
/// answered nor withdrawn.
///
/// Owned by the PTY consumer thread alone. A withdrawal removes its id from the
/// handler's own registry before the consumer sees the command, so the
/// consumer keeps this record to tell a withdrawal of a prompt the GUI may be
/// showing from one for a request that never reached it.
#[derive(Debug, Default)]
struct AdmittedConsents {
    ids: HashSet<ConsentId>,
}

impl AdmittedConsents {
    fn insert(&mut self, id: ConsentId) {
        self.ids.insert(id);
    }

    /// Forget `id`: its decision has reached the consumer.
    fn forget(&mut self, id: ConsentId) {
        self.ids.remove(&id);
    }

    /// Take `id` out of the record, reporting whether it was there.
    fn take(&mut self, id: ConsentId) -> ConsentHeld {
        if self.ids.remove(&id) {
            ConsentHeld::Held
        } else {
            ConsentHeld::NotHeld
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.ids.len()
    }
}

/// Whether [`AdmittedConsents`] held an id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConsentHeld {
    Held,
    NotHeld,
}

/// Decide whether `wc` may be queued for the GUI, keeping `admitted` current.
///
/// A withdrawal of an admitted, unanswered request is let through without the
/// cap check: dropping it would leave the prompt on screen for a request the
/// emulator has already forgotten. It is still counted (see
/// [`WindowCommandBudget::admit_matched_withdrawal`]). Each admitted request
/// earns one such withdrawal, so withdrawals cannot flood; any other
/// withdrawal takes the capped path like every other command.
///
/// The once-per-pane refusal notice is let through the same way (see
/// [`WindowCommandBudget::admit_latched_notice`]).
fn admit_window_command(
    budget: &WindowCommandBudget,
    admitted: &mut AdmittedConsents,
    wc: &WindowCommand,
) -> CommandAdmission {
    if let WindowCommand::Report(WindowManipulation::WithdrawConsent(id)) = wc
        && admitted.take(*id) == ConsentHeld::Held
    {
        return budget.admit_matched_withdrawal();
    }
    if matches!(
        wc,
        WindowCommand::Report(WindowManipulation::KittyFileImagesRefused(_))
    ) {
        return budget.admit_latched_notice();
    }
    let admission = budget.admit(wc);
    if admission == CommandAdmission::Admitted
        && let WindowCommand::Report(WindowManipulation::RequestConsent { id, .. }) = wc
    {
        admitted.insert(*id);
    }
    admission
}

/// A dropped-command warning is logged for the first drop of each class and
/// then once per this many drops; the rest are logged at debug level.
const DROPPED_COMMAND_WARN_INTERVAL: u64 = 1024;

/// Count a window command dropped at its cap and log it, rate-limited so a
/// flood cannot also flood the log.  `dropped` is the running total for the
/// command's class.  The command itself is not logged: Viewport commands can
/// carry large payloads.
fn note_dropped_command(dropped: &AtomicU64, class: CommandClass) {
    let total = dropped.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    let label = class.label();
    let cap = class.cap();
    if total == 1 || total.is_multiple_of(DROPPED_COMMAND_WARN_INTERVAL) {
        tracing::warn!(
            "{cap} {label} window commands already awaiting the GUI; \
             dropped {label} commands so far: {total}"
        );
    } else {
        tracing::debug!("{label} window command dropped at the outstanding cap (#{total})");
    }
}

/// Write a reply the GUI sent to the application, and free the kitty clipboard
/// write slot when the reply is the answer to the admitted write.
///
/// The answer to an admitted write always arrives here, once: the GUI sends it
/// as a completion that is never dropped. An answer the emulator writes itself
/// (a write refused at the cap) never takes this path, and never took a slot.
fn deliver_gui_reply(
    emulator: &mut TerminalEmulator,
    budget: &WindowCommandBudget,
    reply: &GuiReply,
) {
    emulator.write_gui_reply(reply);
    if matches!(reply, GuiReply::KittyClipboardWrite { .. }) {
        budget.release_kitty_write_answer();
    }
}

/// Handle a window command dropped over the outstanding cap: count it, and
/// refuse it when it is a consent request or a kitty clipboard write or read.
///
/// A dropped write or read is answered `EBUSY` straight away: it never reaches
/// the GUI, so nothing else would tell the program.
///
/// A dropped consent request never reaches the GUI, so no prompt will ever
/// answer it; the emulator that is waiting is told no one was asked
/// ([`ConsentNotAsked::ReportBudgetFull`]), which is not the user's `Denied`.
/// The request's contents are not logged.
fn refuse_dropped_command(
    emulator: &mut TerminalEmulator,
    wc: &WindowCommand,
    dropped: &AtomicU64,
) -> Option<ConsentReceipt> {
    note_dropped_command(dropped, CommandClass::of(wc));
    if let WindowCommand::Report(WindowManipulation::SetClipboardContent { tag, .. }) = wc {
        emulator.write_gui_reply(&GuiReply::KittyClipboardWrite {
            tag: tag.clone(),
            status: KittyClipboardStatus::Ebusy,
        });
        return None;
    }
    // A dropped read never reaches the GUI either, so the program is told the
    // terminal is busy rather than left waiting for an answer.
    if let WindowCommand::Report(WindowManipulation::ReadClipboardContent { tag, .. }) = wc {
        emulator.write_gui_reply(&GuiReply::KittyClipboardData {
            tag: tag.clone(),
            outcome: KittyClipboardReadOutcome::Error(KittyClipboardStatus::Ebusy),
        });
        return None;
    }
    let id = consent_to_refuse(wc)?;
    tracing::debug!("consent request dropped over budget; refusing");
    Some(apply_consent_answer(
        emulator,
        id,
        ConsentAnswer::NotAsked(ConsentNotAsked::ReportBudgetFull),
    ))
}

/// Hand the answer to consent request `id` (the user's decision, or the reason
/// no prompt was shown) to the emulator's registry.
///
/// The registry clears the pending request and returns a receipt naming the
/// request's owner and what it was told, or `Ignored` when the id was not
/// pending. No subsystem consumes the receipt yet, so callers discard it;
/// owners will act on it once they exist.
pub(in crate::gui) fn apply_consent_answer(
    emulator: &mut TerminalEmulator,
    id: ConsentId,
    answer: ConsentAnswer,
) -> ConsentReceipt {
    emulator.receive_consent_answer(id, answer)
}

/// Already-resolved config values applied once, immediately after a new
/// pane's `TerminalHandler` is constructed.
///
/// This seeds the pane's starting state from what the user has configured,
/// rather than always the hardcoded type defaults. Grouped into one struct
/// (rather than more `spawn_pty_tab` parameters) so
/// adding a future per-pane seed value doesn't push the function over
/// clippy's argument-count limit. All fields here mirror an existing live
/// `InputEvent` used to re-apply the same value to an already-running pane
/// when the user changes it in Settings.
pub struct PtyTabInitialState {
    /// Active color theme (`InputEvent::ThemeChange` is the live-apply
    /// equivalent).
    pub theme: freminal_common::themes::SharedTheme,
    /// Auto-detect plain URLs in terminal output
    /// (`InputEvent::AutoDetectUrls` is the live-apply equivalent).
    pub url_detection: UrlDetection,
    /// Cursor shape/blink style, resolved from `config.cursor` via
    /// [`CursorVisualStyle::from_config`](freminal_common::cursor::CursorVisualStyle::from_config)
    /// (`InputEvent::CursorConfigChange` is the live-apply equivalent).
    pub cursor_style: freminal_common::cursor::CursorVisualStyle,
    /// Host-dependent capability facts, resolved from the config via
    /// `host_capabilities::host_capabilities`
    /// (`InputEvent::HostCapabilitiesChange` is the live-apply equivalent).
    pub host_capabilities: freminal_common::host_capabilities::HostCapabilities,
    /// The password that lets a file transfer skip its confirmation prompt,
    /// from `[security] kitty_file_transfer_password`
    /// (`InputEvent::FileTransferBypassChange` is the live-apply equivalent).
    /// Kept apart from [`Self::host_capabilities`], which is `Copy` and logged.
    pub file_transfer_password: Option<freminal_common::config::FileTransferPassword>,
    /// The background transparency settings: the window opacity from
    /// `[ui] background_opacity` and the configured transparent colours
    /// (`InputEvent::BackgroundTransparencyChange` is the live-apply
    /// equivalent).
    pub background_transparency: freminal_common::colors::BackgroundTransparency,
    /// The effective colour scheme (`InputEvent::ColorSchemeUpdate` is the
    /// live-apply equivalent).
    pub color_scheme: ColorScheme,
    /// The double-click word-character rule, from `[selection]`
    /// (`InputEvent::WordCharactersChange` is the live-apply equivalent).
    pub word_characters: Arc<WordCharacters>,
}

/// Apply `initial_state` to a freshly constructed pane's handler.
///
/// Extracted out of `spawn_pty_tab` so this seeding logic — as opposed to
/// the PTY spawn machinery around it, which needs a real child process — is
/// unit-testable on its own with a bare `TerminalHandler`.
fn apply_initial_state(handler: &mut TerminalHandler, initial_state: PtyTabInitialState) {
    // Apply the configured theme so all snapshots carry the correct palette.
    handler.set_theme(initial_state.theme);

    // Apply the auto URL detection flag so the buffer's flatten cache
    // surfaces auto-detected URLs in `FormatTag.url` entries.
    handler
        .buffer_mut()
        .set_url_detection(initial_state.url_detection);

    // Seed the double-click word rule; the live equivalent replaces it the
    // same way.
    handler
        .buffer_mut()
        .set_word_characters(initial_state.word_characters);

    // Seed the cursor's initial shape/blink from `config.cursor`. Like `theme`, this is only the *starting* state: a running
    // program's own DECSCUSR / XTCBlink request still overrides it
    // normally, exactly as on a real terminal. It is also the baseline RIS
    // and DECSTR restore the cursor style to.
    handler.set_configured_cursor_visual_style(initial_state.cursor_style);

    // Seed the host-dependent capability facts (config + platform) the PTY
    // thread cannot derive by itself.
    handler.set_host_capabilities(initial_state.host_capabilities);

    handler.set_file_transfer_password(initial_state.file_transfer_password);

    // Seed the background transparency so a transparent background colour
    // that follows the window reports its opacity, and a reset slot its
    // configured colour, from the first query.
    handler.set_background_transparency(initial_state.background_transparency);
}

/// Per-pane configuration forwarded to the PTY child process.
///
/// Carries what the pane runs ([`PaneProgram`]), the shell to start, and
/// optional extra environment variables and working directory.
pub struct PtyTabConfig<'a> {
    /// What the child runs and what the pane does when it exits, chosen by
    /// `pane_spawn_choice` for the site that spawns the pane.
    pub spawn: PaneSpawnChoice<'a>,
    /// Working directory for the child process.
    pub cwd: Option<&'a Path>,
    /// The shell to start: the pane's own (layout leaf or preset), else
    /// `--shell`, else `[shell] path`. `None` starts the platform default.
    pub shell_override: Option<&'a str>,
    /// Extra environment variables to set on the child process.
    pub extra_env: Option<&'a std::collections::HashMap<String, String>>,
    /// Shared, hot-swappable FREC v2 recording handle. The pane observes
    /// the current `Option<RecordingHandle>` on every event; turning
    /// recording on or off at runtime requires no rewiring.
    pub recording_swap: RecordingSwap,
    /// Pane ID used in FREC v2 recording event payloads.
    pub recording_pane_id: u32,
    /// Whether the child is told it runs inside freminal (`TERM_PROGRAM`, shell
    /// integration).  Converted from `config.shell_integration.set_term_program`.
    pub term_program: TermProgramEnv,
    /// Whether the shell-integration `sudo` wrapper that preserves `TERMINFO`
    /// is on.  Converted from `config.shell_integration.sudo_preserve_terminfo`.
    pub sudo_terminfo: SudoTerminfo,
    /// The pane's effective `TERM`, computed once at spawn with
    /// [`TermName::resolve`] (a `TERM` in `extra_env` wins over `[shell] term`).
    /// It is the child's `TERM` and what XTGETTCAP `TN` reports.
    pub term: TermName,
}

/// Show in the pane itself how its child ended, and settle what the child had
/// reported about itself.
fn show_child_exit(emulator: &mut TerminalEmulator, status: ChildExitStatus) {
    // Whatever the child reported as running or blocked has ended with it;
    // `done` and `error` records stay for the user.
    emulator.note_child_exited();
    emulator.handle_incoming_data(&held_exit_bytes(status));
}

/// What the PTY consumer thread knows about its pane's child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildLife {
    /// The child may still read what is written to the PTY.
    Running,
    /// The child has ended (the last of its output is being applied, or the
    /// pane is held): writes to the PTY have no reader.
    Ended,
}

/// Convert the `[shell_integration] set_term_program` TOML toggle into the typed
/// value the spawn path carries.
#[must_use]
pub(super) const fn term_program_from_config(
    shell_integration: &ShellIntegrationConfig,
) -> TermProgramEnv {
    if shell_integration.set_term_program {
        TermProgramEnv::Advertise
    } else {
        TermProgramEnv::Omit
    }
}

/// Convert the `[shell_integration] sudo_preserve_terminfo` TOML toggle into the
/// typed value the spawn path carries.
#[must_use]
pub(super) const fn sudo_terminfo_from_config(
    shell_integration: &ShellIntegrationConfig,
) -> SudoTerminfo {
    if shell_integration.sudo_preserve_terminfo {
        SudoTerminfo::Preserve
    } else {
        SudoTerminfo::Unchanged
    }
}

/// What each [`spawn_pty_tab`] call on the current thread was asked to run, for
/// tests that drive a spawn entry point and check which spawn site it passed.
///
/// Compiled only for tests, and per thread, so tests running side by side do
/// not see each other's spawns. [`spawn_pty_tab`] records its call before it
/// starts anything, so a spawn that then fails is still recorded.
#[cfg(test)]
pub(super) mod spawn_recorder {
    use std::cell::RefCell;

    use freminal_terminal_emulator::io::PaneProgram;

    use crate::gui::pane_exit::PaneExitPolicy;
    use crate::gui::pane_spawn_site::PaneSpawnChoice;

    /// What a recorded spawn ran: [`PaneProgram`] with its borrow replaced by
    /// owned data.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(in crate::gui) enum RecordedProgram {
        /// The user's shell.
        Shell,
        /// This program and its arguments.
        Command(Vec<String>),
    }

    /// One recorded [`spawn_pty_tab`](super::spawn_pty_tab) call.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(in crate::gui) struct RecordedSpawn {
        /// What the child ran.
        pub program: RecordedProgram,
        /// What the pane does when the child exits.
        pub exit_policy: PaneExitPolicy,
    }

    thread_local! {
        static SPAWNS: RefCell<Vec<RecordedSpawn>> = const { RefCell::new(Vec::new()) };
    }

    /// Record the spawn choice of one [`spawn_pty_tab`](super::spawn_pty_tab) call.
    pub(super) fn record(choice: &PaneSpawnChoice<'_>) {
        let program = match choice.program {
            PaneProgram::Shell => RecordedProgram::Shell,
            PaneProgram::Command(argv) => RecordedProgram::Command(argv.to_vec()),
        };
        SPAWNS.with_borrow_mut(|spawns| {
            spawns.push(RecordedSpawn {
                program,
                exit_policy: choice.exit_policy,
            });
        });
    }

    /// The spawns recorded on this thread since the last call, in order.
    ///
    /// Only the Unix tests read the record: they spawn a real shell.
    #[cfg(unix)]
    pub(in crate::gui) fn take() -> Vec<RecordedSpawn> {
        SPAWNS.with_borrow_mut(std::mem::take)
    }
}

/// The grid a freshly spawned pane reports as sent to its child, as columns
/// then rows.
///
/// The model falls back to the default grid when either axis of the spawn size
/// is zero, so nothing matching was sent to the child: that case reports
/// `(0, 0)` ("nothing sent") rather than a half-real grid.
const fn reported_spawn_grid(initial_size: &FreminalTerminalSize) -> (usize, usize) {
    if initial_size.width == 0 || initial_size.height == 0 {
        (0, 0)
    } else {
        (initial_size.width, initial_size.height)
    }
}

/// The grid and the cell pixel size a freshly spawned pane reports as sent.
///
/// The cell size is the one the spawn was given. A zero axis means no grid was
/// sent, so no cell size was sent either: both are `(0, 0)`, which forces the
/// first frame to send them.
const fn reported_spawn(spawn_size: &SpawnSize) -> ((usize, usize), (usize, usize)) {
    let grid = reported_spawn_grid(&spawn_size.terminal);
    if grid.0 == 0 {
        ((0, 0), (0, 0))
    } else {
        (grid, spawn_size.cell_px)
    }
}

/// The shell whose history seeds the command palette: an explicit
/// `shell_override` wins, else `--shell`, else `$SHELL`.
fn resolve_history_shell(args: &Args, shell_override: Option<&str>) -> Option<std::path::PathBuf> {
    shell_override
        .map(std::path::PathBuf::from)
        .or_else(|| args.shell.as_deref().map(std::path::PathBuf::from))
        .or_else(|| std::env::var_os("SHELL").map(std::path::PathBuf::from))
}

/// Spawn a new PTY-backed terminal and its consumer thread.
///
/// Creates a `TerminalEmulator`, sets the given theme and initial cursor
/// style, wires all channels, and spawns the PTY consumer thread.  Returns
/// the GUI-side channel endpoints as a [`TabChannels`].
///
/// The `repaint_handle` is shared with the PTY thread so it can request
/// repaints after publishing new snapshots.
///
/// # Errors
///
/// Returns an error if `TerminalEmulator::new` fails (e.g. the shell
/// cannot be started).
pub fn spawn_pty_tab(
    args: &Args,
    scrollback_limit: usize,
    initial_state: PtyTabInitialState,
    repaint_handle: &Arc<OnceLock<(RepaintProxy, WindowId)>>,
    spawn_size: SpawnSize,
    tab_cfg: PtyTabConfig<'_>,
) -> Result<TabChannels> {
    #[cfg(test)]
    spawn_recorder::record(&tab_cfg.spawn);
    let (spawn_grid, spawn_cell_px) = reported_spawn(&spawn_size);
    let (mut terminal, pty_read_rx) = TerminalEmulator::new(
        args,
        Some(scrollback_limit),
        spawn_size.terminal,
        tab_cfg.recording_pane_id,
        PaneSpawnEnv {
            program: tab_cfg.spawn.program,
            cwd: tab_cfg.cwd,
            extra_env: tab_cfg.extra_env,
            shell_override: tab_cfg.shell_override,
            term_program: tab_cfg.term_program,
            sudo_terminfo: tab_cfg.sudo_terminfo,
            term: &tab_cfg.term,
        },
    )?;

    // `?2031` is reset in a fresh terminal, so seeding the scheme reports
    // nothing; it only makes `CSI ? 996 n` correct from the first byte.
    terminal
        .internal
        .set_color_scheme(initial_state.color_scheme);
    apply_initial_state(&mut terminal.internal.handler, initial_state);

    // Shared snapshot (ArcSwap).
    let arc_swap: Arc<ArcSwap<TerminalSnapshot>> =
        Arc::new(ArcSwap::from_pointee(TerminalSnapshot::empty()));
    let arc_swap_gui = Arc::clone(&arc_swap);

    let child_exit_rx = terminal.child_exit_rx();
    let echo_off = terminal
        .echo_off_atomic()
        .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
    let reader_shutdown = terminal
        .reader_shutdown_atomic()
        .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
    let child_pid = terminal.child_pid();

    // `input_tx` is unbounded because it carries keystrokes, which must never
    // be dropped; the GUI's replies on it are bounded by `window_cmd_budget`.
    let (input_tx, input_rx) = unbounded::<InputEvent>();
    let (window_cmd_tx, window_cmd_rx) = unbounded::<WindowCommand>();
    let window_cmd_budget = WindowCommandBudget::default();
    let (clipboard_tx, clipboard_rx) = clipboard_channel();
    let (search_buffer_tx, search_buffer_rx) = search_reply_channel();
    let (pty_dead_tx, pty_dead_rx) = crossbeam_channel::bounded::<PaneDeath>(1);
    let (command_event_tx, command_event_rx) = unbounded::<CommandFinishedEvent>();

    // `Shown` until the GUI has placed the pane: waking as before is the safe
    // answer. The first frame after the pane is added corrects a background
    // tab's pane to `Hidden`.
    let visibility = PaneVisibilityHandle::default();

    // Resolve the shell program (if any) and kick off the asynchronous
    // shell-history loader for the command-history palette.  Mirrors the resolution logic
    // in `freminal_terminal_emulator::io::pty::resolve_command`:
    // an explicit command wins (no shell -> no history), else
    // shell_override, else --shell, else `$SHELL`.  The loader thread
    // writes the parsed history into `history_seed` once; the slot is
    // empty until then and the palette degrades gracefully to
    // "live commands only".
    //
    // The resolved shell program is also forwarded through `TabChannels`
    // so the GUI thread can re-trigger the loader with an explicit
    // `OSC 1338`-supplied HISTFILE path (and pick the right parser).
    let history_seed: crate::gui::shell_history::SharedSeededHistory =
        crate::gui::shell_history::new_seeded_history();
    let shell_program: Option<std::path::PathBuf> = if matches!(
        tab_cfg.spawn.program,
        PaneProgram::Shell | PaneProgram::Command([])
    ) {
        let resolved_shell = resolve_history_shell(args, tab_cfg.shell_override);
        if let Some(program) = resolved_shell.as_ref() {
            // Snapshot the parent process env once for the loader thread
            // so it sees the same HISTFILE / HOME / XDG_DATA_HOME freminal
            // was launched with.  Runtime rc-file overrides inside the
            // spawned child shell are reported via OSC 1338; see
            // `app_impl::draw` for the reload trigger.
            let env_snapshot: std::collections::HashMap<String, String> =
                std::env::vars().collect();
            crate::gui::shell_history::spawn_loader(
                program.clone(),
                env_snapshot,
                Arc::clone(&history_seed),
                crate::gui::shell_history::repaint_wake(Arc::clone(repaint_handle)),
            );
        }
        resolved_shell
    } else {
        None
    };

    spawn_pty_consumer_thread(
        terminal,
        pty_read_rx,
        input_rx,
        window_cmd_tx,
        clipboard_tx,
        search_buffer_tx,
        child_exit_rx,
        arc_swap,
        Arc::clone(repaint_handle),
        pty_dead_tx,
        tab_cfg.recording_swap,
        tab_cfg.recording_pane_id,
        tab_cfg.spawn.exit_policy,
        command_event_tx,
        reader_shutdown,
        Arc::clone(&echo_off),
        window_cmd_budget.clone(),
        visibility.clone(),
        ConsumerTiming::PRODUCTION,
    );

    Ok(TabChannels {
        spawn_grid,
        spawn_cell_px,
        arc_swap: arc_swap_gui,
        input_tx,
        window_cmd_rx,
        clipboard_rx,
        search_buffer_rx,
        pty_dead_rx,
        echo_off,
        window_cmd_budget,
        visibility,
        child_pid,
        command_event_rx,
        history_seed,
        shell_program,
    })
}

/// If a recording is on, record the size `emulator` has now for pane
/// `pane_id`.
///
/// The recording handle is loaded for this one event and dropped again:
/// stopping a recording waits until every handle is gone.
fn record_pane_size(emulator: &mut TerminalEmulator, recording_swap: &RecordingSwap, pane_id: u32) {
    let Some(rec) = recording_swap.load_full() else {
        return;
    };
    let (cols, rows) = emulator.win_size();
    rec.emit(EventPayload::PaneResize {
        pane_id,
        cols: cols.try_into().unwrap_or(u32::MAX),
        rows: rows.try_into().unwrap_or(u32::MAX),
    });
}

/// Record one read of the program's output, if a recording is on, then apply
/// it to `emulator`.
///
/// Every path that takes output off the read channel goes through here, so
/// none can put output on the screen that the recording lacks. As in
/// [`record_pane_size`], the recording handle is held for this one event only.
fn record_and_apply_output(
    emulator: &mut TerminalEmulator,
    read: &PtyRead,
    recording_swap: &RecordingSwap,
    pane_id: u32,
) {
    let data = &read.buf[0..read.read_amount];
    if let Some(rec) = recording_swap.load_full() {
        rec.emit(EventPayload::PtyOutput {
            pane_id,
            data: data.to_vec(),
        });
    }
    emulator.handle_incoming_data(data);
}

/// Idle-driven scrollback compaction and compression:
/// the only place `compact_idle_scrollback` and
/// `compress_idle_scrollback` are ever called from. Fires ~100ms
/// after the last PTY read or GUI input event, compacts a bounded
/// budget of not-yet-compacted scrollback rows, then — once
/// compaction reports nothing left to do this tick — compresses a
/// bounded budget of now-cold compact rows into LZ4 blocks.
/// Re-arms itself while either has work remaining and disarms
/// (via `never()`) once the terminal is fully caught up on both,
/// so a quiescent pane is not woken forever.
///
/// The interval serves double duty: it is both the idle-detection
/// delay (time since last activity before the first slice runs) and
/// the inter-slice delay (gap between successive bounded slices
/// while a backlog drains). At 1024 compaction rows / 100ms that is
/// ~10k rows/sec, so a freshly-dumped very large scrollback (e.g.
/// 100k lines) fully compacts-then-compresses in ~25s of background
/// idle time (see the compaction-then-compression sequencing in the
/// idle arm below) — correct and never blocking; a middle ground
/// between the original 512-row (~40s) trickle and an aggressive
/// 4096-row budget (~2.5s but a much larger per-tick burst).
///
/// TODO: compaction pacing could be made DYNAMIC
/// (larger budget / shorter interval while a large backlog exists,
/// decaying to a gentle cadence once caught up). That is the right
/// way to get fast catch-up without a large fixed per-tick burst on
/// modest hardware; the current fixed budgets are the
/// deliberately-simple stopgap.
const IDLE_COMPACTION_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);

/// The time limits the PTY consumer thread is given.
#[derive(Debug, Clone, Copy)]
struct ConsumerTiming {
    /// How long one batch of PTY reads may run before it is published (see
    /// [`drain_pty_reads`]).
    batch_time_limit: std::time::Duration,
    /// How long the output must pause before a history a column switch left is
    /// wrapped.
    history_wrap_quiet: std::time::Duration,
    /// How long a pane that shows how its child ended waits for the status
    /// when the read channel closed first.
    exit_status_wait: std::time::Duration,
}

impl ConsumerTiming {
    const PRODUCTION: Self = Self {
        batch_time_limit: READ_BATCH_TIME_LIMIT,
        history_wrap_quiet: IDLE_COMPACTION_INTERVAL,
        exit_status_wait: HELD_STATUS_WAIT,
    };
}

/// Spawn the PTY consumer thread that owns a `TerminalEmulator`.
///
/// This thread:
/// - Receives raw PTY output and feeds it to the emulator
/// - Receives input events from the GUI and forwards them
/// - Publishes snapshots via `ArcSwap` after each batch
/// - Sends window commands back to the GUI
///
/// The thread exits when the input channel closes, which is when the GUI drops
/// the pane. Once the PTY read channel has closed, or the child has exited and
/// its last output is applied (see [`ExitDrain`]), it tells the GUI that the
/// pane's program has ended, and goes on serving input. For a pane that closes
/// on exit the GUI normally drops the pane at once. It keeps the pane instead
/// if the user declines to close the window with it
/// ([`InputEvent::KeepEndedPane`]), and only then does such a pane show how the
/// child ended; a held pane shows it at once. Input is served while the last
/// output is applied, too.
// Inherently large: the PTY consumer thread event loop. Each section handles a different
// signal (PTY read, GUI input, child exit) and must remain together for clarity.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
fn spawn_pty_consumer_thread(
    terminal: TerminalEmulator,
    pty_read_rx: Receiver<freminal_terminal_emulator::io::PtyRead>,
    input_rx: Receiver<InputEvent>,
    window_cmd_tx: Sender<WindowCommand>,
    clipboard_tx: Sender<String>,
    search_buffer_tx: SearchReplySender,
    child_exit_rx: Option<Receiver<ChildExitStatus>>,
    arc_swap: Arc<ArcSwap<TerminalSnapshot>>,
    repaint_handle: Arc<OnceLock<(RepaintProxy, WindowId)>>,
    pty_dead_tx: Sender<PaneDeath>,
    recording_swap: RecordingSwap,
    recording_pane_id: u32,
    exit_policy: PaneExitPolicy,
    command_event_tx: Sender<CommandFinishedEvent>,
    reader_shutdown: Arc<AtomicBool>,
    echo_off: Arc<AtomicBool>,
    window_cmd_budget: WindowCommandBudget,
    visibility: PaneVisibilityHandle,
    timing: ConsumerTiming,
) {
    let thread_name = format!("freminal-pty-consumer-{recording_pane_id}");
    if let Err(e) = std::thread::Builder::new()
        .name(thread_name)
        .spawn(move || {
            // Compaction is an in-place RLE Live->Compact conversion. Measured
            // via `bench_idle_compaction_tick`
            // (`freminal-buffer/benches/buffer_row_bench.rs`, which runs at this
            // exact 1024-row budget) at ~1.6ms per tick on the dev machine.
            // That is a ~1.6ms slice per 100ms tick here during a catch-up
            // burst; even on a CPU ~5x slower (~8ms) it stays far under the
            // 100ms interval and leaves the core idle most of the time, so a
            // full-scrollback catch-up never stalls the PTY tick loop or pegs a
            // core. Kept modest (1024, up from an initial 512)
            // rather than aggressive (4096) precisely so the per-tick burst
            // stays small on weak hardware; the price is a slower background
            // catch-up on a pathological all-at-once dump, invisible in normal
            // incremental use.
            const IDLE_COMPACTION_BUDGET: usize = 1024;
            // Compression is a separate idle pass (LZ4 over BLOCK_SIZE-row
            // blocks of already-compacted rows), run only once compaction has
            // caught up for the tick. One full budget's worth (4096 rows = 16
            // blocks of 256) measures ~4.5ms end-to-end on the dev machine
            // (`bench_idle_compression_tick`) — the real
            // `compress_idle_scrollback` path (run-scan + per-block LZ4 +
            // eviction bookkeeping), larger than the ~73µs/block isolated
            // `bench_compressed_block_round_trip` figure but still well under
            // the 100ms interval (and under one 16.6ms frame); ~5x slower is
            // ~22ms, still within one interval. Left at 4096 (vs compaction's
            // 1024) because compression's per-row cost is lower and it only
            // runs after compaction settles, so the larger budget drains the
            // compress backlog without a large burst.
            const IDLE_COMPRESSION_BUDGET: usize = 4096;

            // OSC 9;4 progress staleness cadence.
            // `TerminalHandler::expire_stale_progress` enforces a 15s
            // timeout, but before this arm existed it was only ever invoked
            // from `build_snapshot()` — i.e. only in response to PTY or GUI
            // activity — so a program that died mid-progress with no
            // further activity left the bar on screen forever, exactly the
            // failure the timeout exists to prevent. Once both compaction
            // backlogs are drained this arm would otherwise disarm to
            // `never()`; while progress is still active it instead re-arms
            // for the EXACT remaining time until staleness
            // (`TerminalHandler::time_until_progress_stale`), so the wake
            // count for a long-running progress report is O(number of OSC
            // 9;4 updates) rather than O(duration / poll interval).
            //
            // A fixed-interval poll (originally 1s) was considered and
            // rejected: this repo treats idle wakes as regressions, and a
            // progress-reporting program that updates less often than the
            // compaction cadence — a large download or build running for
            // minutes to hours — would otherwise keep the
            // PTY thread waking once per second for the entire operation
            // just to re-check a timeout that, absent a new update, cannot
            // trip any sooner than the exact deadline already known.

            let mut emulator = terminal;

            // The size the pane starts at, ahead of anything it is sent or
            // prints.
            record_pane_size(&mut emulator, &recording_swap, recording_pane_id);

            // `child_exit` is replaced by `never()` once the child has ended,
            // and `pty_read_rx` once its output has, so the loop
            // keeps serving `input_rx` without spinning on exhausted channels.
            let mut pty_read_rx = pty_read_rx;
            let mut child_exit =
                child_exit_rx.unwrap_or_else(crossbeam_channel::never::<ChildExitStatus>);
            let mut child_life = ChildLife::Running;
            // Set from the child's end until its output has ended too.
            let mut exit_drain: Option<ExitDrain> = None;
            // How the child ended, once the read channel has closed.
            let mut read_closed: Option<ChildExitStatus> = None;
            // Read when the child ends. A `Cell` because the input closure sets it
            // and the hold closure reads it.
            let child_input = std::cell::Cell::new(ChildInput::Never);
            // How the child ended, for a pane that was told to close and so
            // does not show it. Set for as long as the pane waits for the GUI to
            // drop it or keep it. A `RefCell` because the input closure takes it
            // and the loop looks at it.
            let unshown_exit = std::cell::RefCell::new(None::<UnshownExit>);

            // Window commands dropped at their class cap; only
            // used to rate-limit the warning, one total per class.
            let dropped_reports = AtomicU64::new(0);
            let dropped_viewport = AtomicU64::new(0);

            // Consent requests admitted and not yet answered or withdrawn. A
            // RefCell because both `post_event` and the decision arm touch it;
            // neither borrow is held across a call to the other.
            let admitted_consents = std::cell::RefCell::new(AdmittedConsents::default());

            // Helper closure: drain window commands and command-finished
            // events, publish snapshot, request repaint.
            // `request_repaint` gates ONLY the GUI wake-up request:
            // the window-command / command-event drains and the snapshot store
            // ALWAYS run (they are cheap and must never be stranded), but the
            // `request_repaint_after` call is skipped when the caller knows the
            // just-processed event changed nothing the GUI would render. This
            // removes the wasteful per-keystroke / per-mouse-report GUI wake that
            // fired even though `InputEvent::Key`/`FocusChange` only write to the
            // child PTY fd (the echo arrives later via `pty_read_rx`, which
            // requests its own, necessary, repaint). Mirrors the existing
            // `idle_deadline` arm's "byte-identical snapshot -> no spurious wake"
            // discipline, applied per-`InputEvent`-variant.
            let output_wake = PtyOutputWake::new(visibility, Arc::clone(&echo_off));

            let command_text_budget = std::cell::RefCell::new(CommandTextBudget::default());
            let publisher = BatchPublisher {
                command_text_budget: &command_text_budget,
                budget: &window_cmd_budget,
                admitted: &admitted_consents,
                dropped_reports: &dropped_reports,
                dropped_viewport: &dropped_viewport,
                recording_pane_id,
                command_event_tx: &command_event_tx,
                output_wake: &output_wake,
            };
            let post_event = |emulator: &mut TerminalEmulator,
                              window_cmd_tx: &crossbeam_channel::Sender<WindowCommand>,
                              arc_swap: &ArcSwap<TerminalSnapshot>,
                              repaint_handle: &OnceLock<(RepaintProxy, WindowId)>,
                              request_repaint: RepaintRequest| {
                let wake = publisher.publish(emulator, window_cmd_tx, arc_swap, request_repaint);
                if wake == RepaintRequest::Requested
                    && let Some((proxy, wid)) = repaint_handle.get()
                {
                    // A zero delay asks for the next frame. The windowing layer
                    // paces it: it floors the wake to one refresh period of the
                    // window's monitor, so a bursty PTY stream cannot drive
                    // the GUI faster than the display refreshes, and it waits
                    // a few milliseconds so the rest of a chunked update is
                    // drawn by the same frame.
                    proxy.request_repaint_after(*wid, std::time::Duration::ZERO);
                }
            };

            // Helper closure: a held pane's child has ended.  Show how it
            // ended, locally, publish that, and tell the GUI to keep the pane.
            let hold_pane = |emulator: &mut TerminalEmulator, status: ChildExitStatus| {
                show_child_exit(emulator, status);
                post_event(
                    emulator,
                    &window_cmd_tx,
                    &arc_swap,
                    &repaint_handle,
                    RepaintRequest::Requested,
                );
                let _ = pty_dead_tx.send(PaneDeath::Held(child_input.get()));
                if let Some((proxy, wid)) = repaint_handle.get() {
                    proxy.request_repaint(*wid);
                }
            };

            // Helper closure: process a single InputEvent.
            let handle_input =
                |emulator: &mut TerminalEmulator,
                 msg: std::result::Result<InputEvent, crossbeam_channel::RecvError>,
                 clipboard_tx: &crossbeam_channel::Sender<String>,
                 search_buffer_tx: &SearchReplySender,
                 child_life: ChildLife|
                 -> InputOutcome {
                    let Ok(event) = msg else {
                        info!("Input channel closed; consumer thread exiting");
                        return InputOutcome::Closed;
                    };

                    // Single source of truth for the repaint decision: the
                    // unit-tested `input_outcome`. The side-effecting arms below
                    // never re-decide it, so they cannot drift from the tested
                    // spec. It also returns a scrolled-back view to the live
                    // bottom for typing, before the bytes below are written, so
                    // the echo lands there.
                    let outcome = input_outcome(emulator, &event, child_life);

                    match event {
                        // The child has ended: nothing reads these, so one
                        // that arrives is dropped without a PTY write or an
                        // error. The GUI closes a held pane on input meant for
                        // the child, but while the last output is still being
                        // applied it takes the pane for a running one and
                        // sends input as usual.
                        InputEvent::Key(_)
                        | InputEvent::KeyReport(_)
                        | InputEvent::PointerInput(_)
                        | InputEvent::Reply(_)
                        | InputEvent::FocusChange(_)
                            if child_life == ChildLife::Ended => {}
                        InputEvent::Resize(w, h, pw, ph) => {
                            // Only ever the last of a run of queued resizes
                            // (`coalesce_queued_resizes`), so superseded sizes
                            // are never recorded. What is recorded is the size
                            // the emulator has afterwards: a width below its
                            // minimum is raised to that minimum.
                            emulator.handle_resize_event(w, h, pw, ph);
                            record_pane_size(emulator, &recording_swap, recording_pane_id);
                        }
                        InputEvent::Key(bytes)
                        | InputEvent::KeyReport(bytes)
                        | InputEvent::PointerInput(bytes) => {
                            child_input.set(ChildInput::Received);
                            // Pure child-fd write: `write_raw_bytes` only enqueues
                            // a `PtyWrite::Write` to the writer thread and mutates
                            // no emulator state. The visible change (the echo)
                            // arrives later via `pty_read_rx`, which requests its
                            // own repaint (classified NoRepaint here).
                            if let Err(e) = emulator.write_raw_bytes(&bytes) {
                                error!("Failed to forward key bytes to PTY: {e}");
                            }
                            if let Some(rec) = recording_swap.load_full() {
                                // Redacted while the pane's echo is off: these
                                // bytes are a typed password.
                                rec.emit(redact_input_for_echo(
                                    EventPayload::PtyInput {
                                        pane_id: recording_pane_id,
                                        data: bytes,
                                    },
                                    PtyEchoState::from_echo_off_flag(&echo_off),
                                ));
                            }
                        }
                        InputEvent::FocusChange(focused) => {
                            // Conditionally writes a focus escape to the child fd
                            // (gated on focus-reporting mode); no emulator state
                            // change, nothing for the GUI to render (NoRepaint).
                            emulator.internal.send_focus_event(focused);
                        }
                        InputEvent::ScrollView { target, extra_rows } => {
                            emulator.set_requested_scroll_target(target, extra_rows);
                        }
                        InputEvent::ThemeChange(theme) => {
                            emulator.internal.handler.set_theme(theme);
                        }
                        InputEvent::CursorConfigChange(style) => {
                            emulator
                                .internal
                                .handler
                                .set_configured_cursor_visual_style(style);
                        }
                        InputEvent::HostCapabilitiesChange(caps) => {
                            emulator.internal.handler.set_host_capabilities(caps);
                        }
                        InputEvent::BackgroundTransparencyChange(transparency) => {
                            emulator
                                .internal
                                .handler
                                .set_background_transparency(*transparency);
                        }
                        InputEvent::FileTransferBypassChange(password) => {
                            emulator
                                .internal
                                .handler
                                .set_file_transfer_password(password);
                        }
                        InputEvent::Reply(reply) => {
                            // Child-fd write only, framed by the handler in the
                            // application's S8C1T mode. Deliberately not recorded
                            // to FREC: the recording captures user input
                            // (`PtyInput`), not terminal-to-application replies.
                            if matches!(reply, GuiReply::KittyPasteEvent { .. }) {
                                // The user's paste, in the form the program
                                // asked for.
                                child_input.set(ChildInput::Received);
                            }
                            deliver_gui_reply(emulator, &window_cmd_budget, &reply);
                        }
                        InputEvent::AutoDetectUrls(detection) => {
                            emulator
                                .internal
                                .handler
                                .buffer_mut()
                                .set_url_detection(detection);
                        }
                        InputEvent::WordCharactersChange(rule) => {
                            emulator
                                .internal
                                .handler
                                .buffer_mut()
                                .set_word_characters(rule);
                        }
                        InputEvent::ColorSchemeUpdate(scheme) => {
                            emulator.internal.set_color_scheme(scheme);
                        }
                        InputEvent::ExtractSelection {
                            start_row,
                            start_col,
                            end_row,
                            end_col,
                            reflow,
                            shape,
                        } => {
                            // Read-only extraction. The reply is sent first, then
                            // the trailing `post_event` wakes the GUI
                            // (classified Repaint), so the frame that wake
                            // causes finds the reply already waiting. The rows
                            // are carried through any reflow that landed after
                            // the GUI numbered them.
                            let text = emulator.extract_selection_text_since(
                                reflow, start_row, start_col, end_row, end_col, shape,
                            );
                            send_clipboard_reply(clipboard_tx, text);
                        }
                        InputEvent::ResolveSelectionUnit {
                            request,
                            slot,
                            kind,
                            row,
                            col,
                            reflow,
                        } => {
                            // Read-only. The answer rides the next snapshot
                            // (published by the trailing `post_event`, which
                            // this event's Repaint classification wakes the
                            // GUI for); the cell is carried through any
                            // reflow that landed after the GUI numbered it.
                            emulator.resolve_selection_unit(request, slot, kind, row, col, reflow);
                        }
                        InputEvent::Consent { id, answer } => {
                            // The answer to a consent request. The handler has
                            // routed it to the request's owner and forgotten
                            // the request; an id that was not pending was
                            // ignored there.
                            let _receipt = apply_consent_answer(emulator, id, answer);
                            // Answered, so a later withdrawal has no prompt to
                            // remove and takes the capped path.
                            admitted_consents.borrow_mut().forget(id);
                        }
                        InputEvent::ReflowApplied(generation) => {
                            // Emulator bookkeeping, not a child write, so it is
                            // handled even once the child has ended (the guard
                            // arm above names only the child-bound events).
                            emulator.acknowledge_reflow(generation);
                        }
                        InputEvent::RequestSearchBuffer => {
                            // Read-only, BUT the GUI POLLS `search_buffer_rx` on a
                            // LATER frame (not a blocking recv), so a repaint MUST
                            // be requested or the search result can stall while the
                            // terminal is otherwise idle and the cursor-blink wake
                            // is suppressed (classified Repaint).
                            // The reply carries the buffer extent it was cut
                            // from (row base + row count), so the GUI can store
                            // matches as stable row numbers and detect a stale
                            // corpus even at scrollback capacity.
                            let corpus = emulator.internal.handler.search_corpus(0);
                            // Never blocks: the GUI may not read this reply for
                            // a long time, or at all.
                            search_buffer_tx.send(corpus);
                        }
                        InputEvent::ClearScrollback => {
                            // Also resets the PTY-side scroll offset, so
                            // snapshots render the live view at once (the GUI
                            // resets its local `ViewState::scroll_offset` in
                            // parallel).
                            emulator.clear_scrollback();
                            // Recorded on the alternate screen and in a held
                            // pane too: the clear happens there as well (it
                            // drops images even on the alternate screen).
                            if let Some(rec) = recording_swap.load_full() {
                                rec.emit(EventPayload::ScrollbackClear {
                                    pane_id: recording_pane_id,
                                });
                            }
                        }
                        InputEvent::ResetTerminal => {
                            match reset_terminal(emulator, child_life) {
                                TerminalResetOutcome::Reset => {
                                    if let Some(rec) = recording_swap.load_full() {
                                        rec.emit(EventPayload::TerminalReset {
                                            pane_id: recording_pane_id,
                                        });
                                    }
                                }
                                TerminalResetOutcome::IgnoredChildEnded => {}
                            }
                        }
                        InputEvent::KeepEndedPane => {
                            let unshown = unshown_exit.take();
                            if let Some(exit) = unshown {
                                info!("Keeping the pane of an ended program");
                                show_child_exit(
                                    emulator,
                                    exit.into_status(timing.exit_status_wait),
                                );
                            }
                        }
                    }

                    outcome
                };

            let mut idle_deadline: crossbeam_channel::Receiver<std::time::Instant> =
                crossbeam_channel::after(IDLE_COMPACTION_INTERVAL);

            // The retry timer of a paced reply stream, kept apart from the idle
            // deadline so a retry never runs scrollback compaction. Re-armed
            // wherever a pump could have changed it.
            let mut paced_deadline: crossbeam_channel::Receiver<std::time::Instant> =
                paced_deadline_for(&emulator);

            // Tracks whether any scrollback rows were compacted or compressed
            // since the last time we released freed heap back to the OS.
            // Compaction frees a large amount of small allocations
            // (`Vec<Cell>` / `RowCacheEntry`); compression additionally frees
            // a `CompactRow`'s bytes into an LZ4 block. Either way, the
            // system allocator (glibc) retains those pages in its arenas
            // rather than returning them, so RSS stays high until we
            // explicitly trim. We trim only once, when both are fully
            // drained (`compacted == 0 && compressed == 0`) AND real work
            // happened since the last trim — never mid-drain (the pages
            // would just be re-faulted by the next slice) and never on a
            // trivial re-arm that did nothing.
            let mut work_since_trim = false;

            // The quiet-period timer for a history a column switch left at
            // another width.
            let mut history_wrap = HistoryWrapTimer::new(timing.history_wrap_quiet);

            // Whether the idle tick is armed after an event; see
            // `IdleTickArming`.
            let mut arming = IdleTickArming::new(&emulator);

            // An input event the resize-coalescing drain had to
            // take off `input_rx` to find the end of a run of queued
            // resizes. It is processed at the top of the next iteration,
            // before `select!` is consulted again, so it keeps its place in
            // the input order: directly after the coalesced resize. `Err`
            // means the drain found the channel closed.
            let mut carried_input: Option<Result<InputEvent, RecvError>> = None;

            // Whether the last pass that took input or output was a batch of
            // reads. Before the first one there is no batch to give input a
            // turn after.
            // A pass that takes neither (paced retry, idle tick, holding the
            // pane) leaves it alone: if it still names a batch, the channel was
            // empty when it was looked at, and taking an event that has arrived
            // since is still no more than one turn for that batch.
            let mut last_publish = PublishCause::Input;

            // Stands in for `pty_read_rx` while the program's output is held
            // back; it never yields.
            let no_reads = crossbeam_channel::never::<PtyRead>();

            // Stands in for the timers of background work on the scrollback
            // while an ended pane waits for the GUI; it never yields.
            let no_timer = crossbeam_channel::never::<std::time::Instant>();

            // Primary loop: service PTY reads, GUI input events, child-exit
            // signals, and the idle scrollback-compaction tick.
            loop {
                // The one place a pane ends: its read channel has closed, or
                // the drain of an ended child's output is over.
                let ended = read_closed.take().or_else(|| {
                    exit_drain.as_ref().and_then(|drain| {
                        drain.status_if_over(std::time::Instant::now(), pty_read_rx.len())
                    })
                });
                if let Some(status) = ended {
                    finish_before_pane_ends(&mut emulator);
                    // The read receiver is about to drop: tell the reader its
                    // failed sends are expected, so it discards a background
                    // job's output until the pane closes. (After a closed read
                    // channel the reader has already ended.)
                    reader_shutdown.store(true, Ordering::Release);
                    match exit_policy {
                        PaneExitPolicy::Close => {
                            info!("PTY output ended; signaling tab death");
                            post_event(&mut emulator, &window_cmd_tx, &arc_swap, &repaint_handle, RepaintRequest::Requested);
                            let _ = pty_dead_tx.send(PaneDeath::Closed(child_input.get()));
                            if let Some((proxy, wid)) = repaint_handle.get() {
                                proxy.request_repaint(*wid);
                            }
                            // The GUI now drops the pane, which closes the
                            // input channel and so ends this thread, unless the
                            // user declines to close the window with it. Until
                            // then the pane is served like a held one.
                            unshown_exit.replace(Some(if exit_drain.is_some() {
                                UnshownExit::Known(status)
                            } else {
                                UnshownExit::Outstanding(child_exit)
                            }));
                        }
                        PaneExitPolicy::Hold => {
                            info!("PTY output ended; holding the pane");
                            hold_pane(&mut emulator, status);
                        }
                    }
                    exit_drain = None;
                    pty_read_rx = crossbeam_channel::never::<PtyRead>();
                    child_exit = crossbeam_channel::never::<ChildExitStatus>();
                    child_life = ChildLife::Ended;
                    let backlog = arming.force_pending(&emulator);
                    idle_deadline =
                        idle_deadline_for(&emulator, backlog, IDLE_COMPACTION_INTERVAL);
                    paced_deadline = paced_deadline_for(&emulator);
                    // The last of the output and the exit message.
                    history_wrap.after_output(&emulator);
                    continue;
                }

                let input_msg = if let Some(carried) = carried_input.take() {
                    Some(carried)
                } else if let Some(waiting) = input_waiting_after_batch(last_publish, &input_rx) {
                    Some(waiting)
                } else {
                    let read_arm = read_arm_for(&emulator, &pty_read_rx, &no_reads);
                    let drain_timer = exit_drain_timer(
                        exit_drain.as_ref(),
                        std::time::Instant::now(),
                        pty_read_rx.len(),
                    );
                    // A pane that is about to be dropped has no use for a
                    // compacted or re-wrapped history, and the work would keep
                    // its thread from ending. The timers stay armed, so they
                    // fire once the pane is kept.
                    let (wrap_arm, idle_arm) = if unshown_exit.borrow().is_some() {
                        (&no_timer, &no_timer)
                    } else {
                        (history_wrap.deadline(), &idle_deadline)
                    };
                    crossbeam_channel::select! {
                        recv(read_arm) -> msg => {
                            if let Ok(read) = msg {
                                // The batch is published once, at the bottom
                                // of the loop. Each read is still recorded on
                                // its own.
                                let batch_started = std::time::Instant::now();
                                let mut reads = 0_usize;
                                drain_pty_reads(
                                    read,
                                    &pty_read_rx,
                                    timing.batch_time_limit,
                                    || batch_started.elapsed(),
                                    |read: PtyRead| {
                                        record_and_apply_output(
                                            &mut emulator,
                                            &read,
                                            &recording_swap,
                                            recording_pane_id,
                                        );
                                        reads += 1;
                                        emulator.internal.handler.input_hold()
                                    },
                                );
                                if let Some(drain) = exit_drain.as_mut() {
                                    drain.finish_batch(
                                        reads,
                                        &pty_read_rx,
                                        // Output of an ended program is never held:
                                        // nobody can be asked about it, and reads
                                        // left unread would be lost.
                                        || {
                                            if emulator.internal.handler.input_hold()
                                                == InputHold::Held
                                            {
                                                finish_before_pane_ends(&mut emulator);
                                            }
                                        },
                                        std::time::Instant::now,
                                    );
                                }
                                // The idle deadline is re-armed after the
                                // trailing `post_event` at the bottom of the loop.
                                None
                            } else {
                                // A held pane says how its child ended. A child
                                // that closed its end of the PTY but keeps
                                // running shows as `[process exited]` once the
                                // bounded wait passes, and its later status is
                                // discarded with the receiver.
                                read_closed = Some(exit_drain.as_ref().map_or_else(
                                    || match exit_policy {
                                        PaneExitPolicy::Close => ChildExitStatus::Unknown,
                                        PaneExitPolicy::Hold => child_exit
                                            .recv_timeout(timing.exit_status_wait)
                                            .unwrap_or(ChildExitStatus::Unknown),
                                    },
                                    ExitDrain::status,
                                ));
                                continue;
                            }
                        }
                        recv(input_rx) -> msg => Some(msg),
                        recv(child_exit) -> status => {
                            info!("Child process exited; draining remaining PTY output");
                            // Let go of anything held, so that what is queued is
                            // applied as it is read instead of piling up behind
                            // it. The read arm does the same for a later hold.
                            finish_before_pane_ends(&mut emulator);
                            // That was output, and this pass publishes nothing.
                            history_wrap.after_output(&emulator);
                            exit_drain = Some(ExitDrain::start(
                                status.unwrap_or(ChildExitStatus::Unknown),
                                pty_read_rx.len(),
                                std::time::Instant::now(),
                            ));
                            child_exit = crossbeam_channel::never::<ChildExitStatus>();
                            child_life = ChildLife::Ended;
                            continue;
                        }
                        // A limit of the drain has passed; the top of the loop
                        // asks it.
                        recv(drain_timer) -> _ => continue,
                        recv(paced_deadline) -> _ => {
                            // A paced reply chunk the reply queue had no room
                            // for, or a pump that yielded at its bound, is
                            // due. The pump writes replies only, so nothing
                            // is published and the idle tick is untouched.
                            let rearm = after_paced_retry(
                                &mut emulator,
                                &mut arming,
                                IDLE_COMPACTION_INTERVAL,
                                |emulator| {
                                    post_event(
                                        emulator,
                                        &window_cmd_tx,
                                        &arc_swap,
                                        &repaint_handle,
                                        RepaintRequest::Requested,
                                    );
                                },
                            );
                            paced_deadline = rearm.paced;
                            // A retry that published may have acted on held
                            // output; taking it as output only delays the wrap.
                            if let Some(idle) = rearm.idle {
                                idle_deadline = idle;
                                history_wrap.after_output(&emulator);
                            } else {
                                history_wrap.after_other(&emulator);
                            }
                            continue;
                        }
                        recv(wrap_arm) -> _ => {
                            // An ended program's output is waited for until
                            // the drain is over, even with none queued.
                            let queue = if pty_read_rx.is_empty() && exit_drain.is_none() {
                                OutputQueue::Empty
                            } else {
                                OutputQueue::Waiting
                            };
                            if Expiry::with(queue) == Expiry::Wrap
                                && emulator.wrap_pending_history() == HistoryWrap::Wrapped
                            {
                                post_event(
                                    &mut emulator,
                                    &window_cmd_tx,
                                    &arc_swap,
                                    &repaint_handle,
                                    RepaintRequest::Requested,
                                );
                                // The re-wrapped rows are live and want
                                // compacting again.
                                let backlog = arming.force_pending(&emulator);
                                idle_deadline = idle_deadline_for(
                                    &emulator,
                                    backlog,
                                    IDLE_COMPACTION_INTERVAL,
                                );
                                paced_deadline = paced_deadline_for(&emulator);
                            }
                            history_wrap.after_output(&emulator);
                            continue;
                        }
                        recv(idle_arm) -> _ => {
                            // Snapshot content is byte-identical after compaction
                            // or compression (both only change the internal
                            // storage representation), so THAT part of this arm
                            // must never call `post_event` on its own — doing so
                            // would be a spurious GUI wake and defeat the
                            // idle/battery goal. `continue` at the bottom still
                            // skips the trailing unconditional `post_event` call.
                            //
                            // Four further, independent reasons for this arm to
                            // fire: OSC 9;4 progress staleness expiry, the
                            // `?2026` synchronized-update timeout, the
                            // chunked graphics transfer hold's limit and an
                            // unanswered image-file request (all
                            // below), which — unlike compaction/compression —
                            // CAN change what the GUI renders (the progress bar
                            // disappearing, drawing resuming), so they are
                            // allowed their own conditional `post_event` call,
                            // gated on `progress_became_inactive` /
                            // `sync_timeout_due` / `graphics_hold_due` so a
                            // tick that finds nothing due stays silent.
                            //
                            // Compact first, compress second: a row must be
                            // compacted before it is a
                            // compression candidate, so only spend the
                            // compression budget once this tick's compaction
                            // pass reports nothing left to compact — otherwise
                            // compression would scan a scrollback full of `Live`
                            // rows and correctly find nothing, wasting the tick.
                            let buffer = emulator.internal.handler.buffer_mut();
                            let compacted = buffer.compact_idle_scrollback(IDLE_COMPACTION_BUDGET);
                            let compressed = if compacted == 0 {
                                buffer.compress_idle_scrollback(IDLE_COMPRESSION_BUDGET)
                            } else {
                                0
                            };

                            // Free cluster-table entries no cell still uses. A
                            // sweep never changes what any cell resolves to, so
                            // like compaction it posts nothing and leaves the
                            // backlog decision below alone. This tick is what
                            // recovers a table that a long-running redraw (a
                            // clock) filled with dead text. It runs even though
                            // such a redraw never changes the scrollback
                            // extent, because `idle_deadline_for` keeps the arm
                            // armed while `cluster_sweep_due` reports a sweep
                            // due. The sweep resets that state, so the arm
                            // disarms again after it.
                            emulator
                                .internal
                                .handler
                                .reclaim_clusters_if_due(ReclaimTrigger::IdleTick);

                            // OSC 9;4 staleness: `expire_stale_progress`
                            // (15s timeout) previously only ran from
                            // `build_snapshot()`, i.e. only in response to real
                            // PTY/GUI activity — so a program that died mid-progress
                            // with no further activity left the bar on screen
                            // forever, the exact failure the timeout exists to
                            // prevent. Checked every tick regardless of the
                            // compaction/compression outcome above.
                            let was_progress_active = emulator.internal.handler.progress().is_active();
                            emulator.internal.handler.expire_stale_progress();
                            let progress_became_inactive = was_progress_active
                                && !emulator.internal.handler.progress().is_active();

                            // `?2026` synchronized updates: the 200 ms
                            // auto-resume is applied only inside
                            // `build_snapshot()`, so a program that set DontDraw
                            // and went silent froze the display until unrelated
                            // activity. `Some(ZERO)` means the deadline has
                            // elapsed but no snapshot has applied it yet.
                            let sync_timeout_due = emulator.time_until_sync_updates_timeout()
                                == Some(std::time::Duration::ZERO);

                            // A chunked graphics transfer hold whose limit has
                            // passed: a program that went silent mid-transfer
                            // would otherwise keep the held frame on screen
                            // until unrelated activity. `Some(ZERO)` means the
                            // limit has elapsed but no snapshot has released
                            // the hold yet.
                            let graphics_hold_due = emulator.time_until_graphics_hold_expires()
                                == Some(std::time::Duration::ZERO);

                            // An image-file request nobody answered in time:
                            // refused like a denial of that request alone, its
                            // prompt taken back and the output held behind it
                            // applied. Both change what the GUI shows, so this
                            // publishes too.
                            let image_consent_due = emulator.time_until_image_consent_expires()
                                == Some(std::time::Duration::ZERO);
                            if image_consent_due {
                                emulator.expire_image_consent();
                            }

                            if progress_became_inactive
                                || sync_timeout_due
                                || graphics_hold_due
                                || image_consent_due
                            {
                                // The cases this arm publishes: staleness expiry,
                                // the synchronized-update timeout or the
                                // graphics hold's limit actually
                                // changes what the GUI would render (the
                                // progress bar disappearing, drawing resuming),
                                // so unlike the byte-identical
                                // compaction/compression case this needs a real
                                // snapshot + repaint, not a silent tick. Done
                                // before re-arming so the deadlines below
                                // reflect the post-resume state.
                                post_event(
                                    &mut emulator,
                                    &window_cmd_tx,
                                    &arc_swap,
                                    &repaint_handle,
                                    RepaintRequest::Requested,
                                );
                            }

                            let backlog = if compacted > 0 || compressed > 0 {
                                // More may remain — keep draining on the next
                                // tick (unless a time-driven deadline falls
                                // sooner, so progress staleness and the sync
                                // timeout are not delayed behind a drain).
                                work_since_trim = true;
                                CompactionBacklog::Pending
                            } else {
                                // Both backlogs fully drained. If we actually did
                                // work since the last trim, release the freed
                                // pages back to the OS now: the transient
                                // allocation churn is over, so the freed heap is
                                // stable and worth returning. Doing this once per
                                // settle (rather than per slice) avoids repeatedly
                                // munmap-ing pages the allocator would re-fault
                                // during an ongoing drain. See `release_freed_heap`.
                                if work_since_trim {
                                    release_freed_heap();
                                    work_since_trim = false;
                                }
                                CompactionBacklog::Drained
                            };

                            // Stay armed at the EXACT remaining time of each
                            // pending time-driven deadline (progress staleness,
                            // `?2026` timeout) — `never()` would permanently
                            // disarm this arm and a stale report on a truly idle
                            // pane (no compaction work, no PTY/GUI activity)
                            // would never be re-checked. With nothing pending
                            // and no backlog it is `never()`: zero idle wakes.
                            arming.ticked(backlog);
                            idle_deadline =
                                idle_deadline_for(&emulator, backlog, IDLE_COMPACTION_INTERVAL);
                            paced_deadline = paced_deadline_for(&emulator);
                            // An expired image request applies the output held
                            // behind it.
                            if image_consent_due {
                                history_wrap.after_output(&emulator);
                            } else {
                                history_wrap.after_other(&emulator);
                            }
                            continue;
                        }
                    }
                };

                let cause = if input_msg.is_some() {
                    PublishCause::Input
                } else {
                    PublishCause::PtyRead
                };
                last_publish = cause;
                let mut touch = ScrollbackTouch::Untouched;
                if let Some(msg) = input_msg {
                    // A resize superseded by a LATER queued resize
                    // is never applied — only the last of a run reaches the
                    // emulator, the child (`TIOCSWINSZ`) and the recording.
                    // A non-resize event that ends the run is carried to the
                    // next iteration so it is processed after the coalesced
                    // resize, in its original order, through this same path.
                    let CoalescedInput { now, next } = coalesce_queued_resizes(msg, &input_rx);
                    carried_input = next;
                    touch = now
                        .as_ref()
                        .map_or(ScrollbackTouch::Untouched, input_event_scrollback_touch);
                    match handle_input(
                        &mut emulator,
                        now,
                        &clipboard_tx,
                        &search_buffer_tx,
                        child_life,
                    ) {
                        InputOutcome::Closed => {
                            // The GUI dropped the pane's input channel — the
                            // pane/tab/window is being torn down while the
                            // child shell may still be alive. Signal the PTY
                            // reader thread so a subsequent failed `send` (the
                            // receiver we own is about to drop) is treated as
                            // an expected teardown, not an error.
                            reader_shutdown.store(true, Ordering::Release);
                            return;
                        }
                        InputOutcome::NoRepaint => {
                            // Nothing visible changed (e.g. a key/mouse-report
                            // byte written to the child fd). Still fall through
                            // to `post_event` so any window-command/command-event
                            // drains and the snapshot store run — but tell it NOT
                            // to request a GUI wake — unless the build itself
                            // resumed synchronized updates or expired progress,
                            // which `post_event` detects and wakes for anyway.
                            post_event(
                                &mut emulator,
                                &window_cmd_tx,
                                &arc_swap,
                                &repaint_handle,
                                RepaintRequest::NotRequested,
                            );
                            (idle_deadline, paced_deadline) =
                                rearm_after_publish(&mut arming, touch, &emulator, IDLE_COMPACTION_INTERVAL);
                            // The publish pumps, which can apply output held
                            // behind a file-transfer packet, and that output
                            // can switch columns.
                            history_wrap.after_other(&emulator);
                            continue;
                        }
                        InputOutcome::Repaint => {
                            // Fall through to the trailing `post_event` (with
                            // `RepaintRequest::Requested`).
                        }
                    }
                }

                // Reached by the `pty_read_rx` arm (real screen change) and the
                // `input_rx` `Repaint` arm. Both need a GUI wake, except plain
                // output from a pane that is not on screen (see
                // `resolve_pty_output_wake`).
                post_event(
                    &mut emulator,
                    &window_cmd_tx,
                    &arc_swap,
                    &repaint_handle,
                    trailing_repaint_request(cause),
                );
                // Re-armed AFTER the snapshot build: a `?2026` DontDraw clock
                // starts inside `build_snapshot`, so its deadline is only
                // knowable now.
                (idle_deadline, paced_deadline) =
                    rearm_after_publish(&mut arming, touch, &emulator, IDLE_COMPACTION_INTERVAL);
                match cause {
                    PublishCause::PtyRead => history_wrap.after_output(&emulator),
                    PublishCause::Input => history_wrap.after_other(&emulator),
                }
            }
        })
    {
        error!("Failed to spawn PTY consumer thread: {e}");
    }
}

/// A pane's channels over a real child, for tests of what the GUI does with one.
#[cfg(unix)]
#[cfg(test)]
pub(super) mod script_pane {
    use freminal_common::host_capabilities::HostCapabilities;

    use super::*;

    /// Run `script` with `/bin/sh -c` in a 124 by 31 pane that closes when it
    /// ends.
    pub(in crate::gui) fn spawn_script(script: &str) -> TabChannels {
        let command = [
            String::from("/bin/sh"),
            String::from("-c"),
            script.to_owned(),
        ];
        let cwd = std::env::temp_dir();
        let args = <Args as clap::Parser>::parse_from(["freminal"]);
        spawn_pty_tab(
            &args,
            10_000,
            PtyTabInitialState {
                theme: (&freminal_common::themes::CATPPUCCIN_MOCHA).into(),
                url_detection: UrlDetection::Disabled,
                cursor_style: freminal_common::cursor::CursorVisualStyle::default(),
                host_capabilities: HostCapabilities::default(),
                file_transfer_password: None,
                color_scheme: ColorScheme::Dark,
                word_characters: Arc::default(),
                background_transparency: freminal_common::colors::BackgroundTransparency::default(),
            },
            &Arc::new(OnceLock::new()),
            SpawnSize {
                terminal: FreminalTerminalSize {
                    width: 124,
                    height: 31,
                    pixel_width: 124 * 7,
                    pixel_height: 31 * 15,
                },
                cell_px: (7, 15),
            },
            PtyTabConfig {
                spawn: PaneSpawnChoice {
                    program: PaneProgram::Command(&command),
                    exit_policy: PaneExitPolicy::Close,
                },
                cwd: Some(&cwd),
                shell_override: None,
                extra_env: None,
                recording_swap: RecordingSwap::default(),
                recording_pane_id: 0,
                term_program: TermProgramEnv::Omit,
                sudo_terminfo: SudoTerminfo::Unchanged,
                term: TermName::default(),
            },
        )
        .expect("spawn a PTY child")
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::script_pane::spawn_script;
    use super::*;
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_common::buffer_states::program_status::ReportedState;
    use freminal_common::buffer_states::progress::ProgressUpdate;
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_common::config::FileTransferPassword;
    use freminal_common::host_capabilities::{
        HostCapabilities, Osc99ActivationReport, Osc99AutoExpiry, Osc99BodySupport,
        Osc99ButtonSupport, Osc99CloseEvents, Osc99Features, Osc99FocusSupport, Osc99IconSupport,
        Osc99SoundNames, Osc99Support, Osc99UrgencySupport,
    };
    use freminal_common::pty_write::PtyWrite;
    use freminal_terminal_emulator::ReflowGeneration;
    use freminal_terminal_emulator::io::{
        ScrollTarget, SelectionShape, SelectionUnitKind, UnitRequestId, UnitRequestSlot,
        WindowStateReport,
    };
    use freminal_terminal_emulator::snapshot::UnitResolution;
    use freminal_terminal_emulator::{UnitCell, UnitExtent, UnitText};

    /// Helper: build a fresh `CommandBlock` with the given aid.
    fn block_with_aid(aid: &str) -> CommandBlock {
        CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal(aid))
    }

    /// An emulator with no PTY, its replies dropped.
    fn headless_emulator() -> TerminalEmulator {
        let (emulator, replies) = TerminalEmulator::new_headless(None);
        drop(replies);
        emulator
    }

    /// The command texts forwarded for the commands `output` finishes on a
    /// `cols` by `rows` screen.
    fn forwarded_texts(cols: usize, rows: usize, output: &str) -> Vec<Option<String>> {
        let mut emulator = headless_emulator();
        emulator.handle_resize_event(cols, rows, 8, 16);
        emulator.handle_incoming_data(output.as_bytes());
        let blocks = emulator.internal.handler.drain_command_events();
        let (tx, rx) = crossbeam_channel::unbounded::<CommandFinishedEvent>();
        forward_command_events(blocks, &emulator, &mut CommandTextBudget::default(), 1, &tx);
        rx.try_iter()
            .map(|event| event.command_text.and_then(CommandText::into_string))
            .collect()
    }

    #[test]
    fn a_finished_command_is_forwarded_with_its_text() {
        let output = "\x1b]133;A\x07\x1b]133;B\x07ls -la\r\n\x1b]133;C\x07file\r\n\x1b]133;D;0\x07";
        assert_eq!(forwarded_texts(40, 6, output), [Some("ls -la".to_owned())]);
    }

    /// One command ends over and over on the same rows of text, which each
    /// ending would copy again.
    #[test]
    fn one_batch_carries_a_bounded_amount_of_command_text() {
        let text = "x".repeat(199 * 40);
        let command =
            format!("\x1b[H\x1b]133;A\x07\x1b]133;B\x07{text}\r\n\x1b]133;C\x07\x1b]133;D;0\x07");
        let texts = forwarded_texts(200, 50, &command.repeat(100));

        assert_eq!(texts.len(), 100);
        let carried: usize = texts.iter().flatten().map(String::len).sum();
        assert!(carried <= MAX_COMMAND_TEXT_BYTES_IN_FLIGHT, "{carried}");
        assert!(
            texts.last().is_some_and(Option::is_some),
            "the newest has its text"
        );
        assert!(texts.first().is_some_and(Option::is_none));
    }

    /// Nothing drains the channel while a window draws no frames.
    #[test]
    fn command_text_waiting_for_the_gui_is_bounded_and_flows_again_once_taken() {
        let mut emulator = headless_emulator();
        emulator.handle_resize_event(200, 50, 8, 16);
        let text = "x".repeat(199 * 40);
        let command =
            format!("\x1b[H\x1b]133;A\x07\x1b]133;B\x07{text}\r\n\x1b]133;C\x07\x1b]133;D;0\x07");
        let mut budget = CommandTextBudget::default();
        let (tx, rx) = crossbeam_channel::unbounded::<CommandFinishedEvent>();
        let mut finish = || {
            emulator.handle_incoming_data(command.as_bytes());
            let blocks = emulator.internal.handler.drain_command_events();
            forward_command_events(blocks, &emulator, &mut budget, 1, &tx);
        };
        for _ in 0..100 {
            finish();
        }

        let waiting: Vec<CommandFinishedEvent> = rx.try_iter().collect();
        let held: usize = waiting
            .iter()
            .filter_map(|event| event.command_text.as_ref()?.waiting_text())
            .map(|text| text.len())
            .sum();
        assert_eq!(waiting.len(), 100);
        assert!(held <= MAX_COMMAND_TEXT_BYTES_IN_FLIGHT, "{held}");
        assert!(
            held + text.len() > MAX_COMMAND_TEXT_BYTES_IN_FLIGHT,
            "the budget is used: {held}"
        );

        // Dropped unread, and taken as the GUI takes it: both make room.
        drop(waiting);
        finish();
        let event = rx.try_recv().expect("the command finished");
        let taken = event.command_text.and_then(CommandText::into_string);
        assert_eq!(taken.as_deref(), Some(text.as_str()));
        assert_eq!(budget.held(), 0);
    }

    /// A window that draws no frames keeps the newest commands, so theirs are
    /// the texts worth holding.
    #[test]
    fn the_newest_command_text_takes_the_place_of_the_oldest_waiting() {
        let mut emulator = headless_emulator();
        emulator.handle_resize_event(200, 50, 8, 16);
        let text = "x".repeat(199 * 40);
        let command =
            format!("\x1b[H\x1b]133;A\x07\x1b]133;B\x07{text}\r\n\x1b]133;C\x07\x1b]133;D;0\x07");
        let mut budget = CommandTextBudget::default();
        let (tx, rx) = crossbeam_channel::unbounded::<CommandFinishedEvent>();
        for _ in 0..100 {
            emulator.handle_incoming_data(command.as_bytes());
            let blocks = emulator.internal.handler.drain_command_events();
            forward_command_events(blocks, &emulator, &mut budget, 1, &tx);
        }

        let texts: Vec<Option<String>> = rx
            .try_iter()
            .map(|event| event.command_text.and_then(CommandText::into_string))
            .collect();

        assert_eq!(texts.len(), 100);
        assert!(texts[99].is_some(), "the newest has its text");
        assert!(texts[0].is_none(), "the oldest made room");
        let held: usize = texts.iter().flatten().map(String::len).sum();
        assert!(held <= MAX_COMMAND_TEXT_BYTES_IN_FLIGHT, "{held}");
    }

    /// Rows of blanks give no text, but reading them costs the same.
    #[test]
    fn one_batch_reads_a_bounded_number_of_cells_for_command_text() {
        let blank = "\x1b[H\x1b]133;A\x07\x1b]133;B\x07\x1b[59B\x1b]133;C\x07\x1b]133;D;0\x07";
        let first = "\x1b[H\x1b]133;A\x07\x1b]133;B\x07ls\r\n\x1b]133;C\x07\x1b]133;D;0\x07\x1b[2J";
        let newest = "\x1b[H\x1b]133;A\x07\x1b]133;B\x07make\r\n\x1b]133;C\x07\x1b]133;D;0\x07";
        let output = format!("{first}{}{newest}", blank.repeat(62));

        let texts = forwarded_texts(1000, 60, &output);

        assert_eq!(texts.len(), 64);
        assert_eq!(texts[63].as_deref(), Some("make"));
        assert_eq!(texts[0], None);
    }

    #[test]
    fn forward_command_events_empty_input_sends_nothing() {
        let (tx, rx) = crossbeam_channel::unbounded::<CommandFinishedEvent>();
        forward_command_events(
            Vec::new(),
            &headless_emulator(),
            &mut CommandTextBudget::default(),
            42,
            &tx,
        );
        assert!(
            rx.try_recv().is_err(),
            "no events should be sent for an empty input"
        );
    }

    #[test]
    fn forward_command_events_preserves_order_and_pane_id() {
        let (tx, rx) = crossbeam_channel::unbounded::<CommandFinishedEvent>();
        let blocks = vec![
            block_with_aid("a"),
            block_with_aid("b"),
            block_with_aid("c"),
        ];
        let original_ids: Vec<_> = blocks.iter().map(|b| b.id).collect();

        forward_command_events(
            blocks,
            &headless_emulator(),
            &mut CommandTextBudget::default(),
            7,
            &tx,
        );

        // All three events must arrive, in order, tagged with pane_id 7.
        for (i, expected_id) in original_ids.iter().enumerate() {
            let ev = rx
                .try_recv()
                .unwrap_or_else(|_| panic!("expected event #{i}"));
            assert_eq!(ev.pane_id, 7, "event #{i} pane_id mismatch");
            assert_eq!(ev.block.id, *expected_id, "event #{i} block id mismatch");
        }
        assert!(rx.try_recv().is_err(), "no extra events should be sent");
    }

    #[test]
    fn forward_command_events_with_closed_receiver_does_not_panic() {
        // The GUI may have shut down before the consumer thread's final
        // drain. A closed receiver must be a benign no-op (logged, not
        // propagated) — this matches the consumer thread's own shutdown
        // semantics.
        let (tx, rx) = crossbeam_channel::unbounded::<CommandFinishedEvent>();
        drop(rx);
        forward_command_events(
            vec![block_with_aid("x")],
            &headless_emulator(),
            &mut CommandTextBudget::default(),
            1,
            &tx,
        );
        // No assertion needed: not panicking is the contract.
    }

    /// Host capabilities with every OSC 99 feature the seed test checks,
    /// the opposite of `HostCapabilities::default()`.
    fn seeded_osc99_host_capabilities() -> HostCapabilities {
        HostCapabilities {
            osc99: Osc99Support::Supported(Osc99Features {
                activation_report: Osc99ActivationReport::Reported,
                close_events: Osc99CloseEvents::Reported,
                activation_focus: Osc99FocusSupport::Unsupported,
                auto_expiry: Osc99AutoExpiry::Supported,
                urgency: Osc99UrgencySupport::Supported,
                sound_names: Osc99SoundNames::SystemAndSilent,
                body: Osc99BodySupport::Supported,
                buttons: Osc99ButtonSupport::Supported,
                icons: Osc99IconSupport::Supported,
            }),
            ..HostCapabilities::default()
        }
    }

    /// A transparency seed with one configured slot, returned with that slot
    /// and its colour so the seed test can check they reach the handler.
    fn seeded_background_transparency() -> (
        freminal_common::colors::TransparentColorIndex,
        freminal_common::colors::TransparentBackgroundColor,
        freminal_common::colors::BackgroundTransparency,
    ) {
        let slot = freminal_common::colors::TransparentColorIndex::new(4).expect("slot 4 exists");
        let color = freminal_common::colors::TransparentBackgroundColor {
            rgb: (1, 2, 3),
            opacity: freminal_common::colors::TransparentOpacity::Window,
        };
        let transparency = freminal_common::colors::BackgroundTransparency {
            window_opacity: 0.8,
            configured: freminal_common::colors::TransparentBackgroundColors::empty()
                .with(slot, Some(color)),
        };
        (slot, color, transparency)
    }

    #[test]
    fn apply_initial_state_seeds_theme_url_detection_cursor_style_and_host_capabilities() {
        // Regression test for cursor-style seeding (and the pre-existing theme /
        // URL detection seeding this PR's cursor_style change follows the
        // shape of): `spawn_pty_tab` cannot be unit-tested directly (it
        // spawns a real child process), but the seeding logic it delegates
        // to can be, against a bare `TerminalHandler`.
        use freminal_common::cursor::CursorVisualStyle;
        use freminal_common::themes::{CATPPUCCIN_MOCHA, DRACULA};

        let mut handler = TerminalHandler::new(80, 24);
        assert_eq!(
            &**handler.theme(),
            &CATPPUCCIN_MOCHA,
            "sanity: TerminalHandler::new defaults to Catppuccin Mocha"
        );
        assert_eq!(handler.cursor_visual_style(), CursorVisualStyle::default());
        // Seed the opposite of whatever the fresh handler's default is, so
        // this test proves `apply_initial_state` actually changed the value
        // rather than happening to match a pre-existing default.
        let seeded_url_detection = UrlDetection::Disabled;
        assert_ne!(handler.buffer_mut().url_detection(), seeded_url_detection);
        assert_eq!(
            handler.host_capabilities(),
            HostCapabilities::default(),
            "sanity: TerminalHandler::new defaults to nothing supported"
        );
        let seeded_host_capabilities = seeded_osc99_host_capabilities();

        let seeded_word_characters = Arc::new(WordCharacters::new(
            freminal_common::buffer_states::word_characters::WordCharacterSet::new(":,"),
            freminal_common::buffer_states::word_characters::WordCharacterSet::empty(),
        ));
        assert_eq!(
            **handler.buffer_mut().word_characters(),
            WordCharacters::default(),
            "sanity: a fresh buffer starts with the default rule"
        );

        let (seeded_slot, seeded_color, seeded_transparency) = seeded_background_transparency();

        apply_initial_state(
            &mut handler,
            PtyTabInitialState {
                theme: (&DRACULA).into(),
                url_detection: seeded_url_detection,
                cursor_style: CursorVisualStyle::VerticalLineCursorBlink,
                host_capabilities: seeded_host_capabilities,
                file_transfer_password: FileTransferPassword::new("seed-pw".to_owned()),
                background_transparency: seeded_transparency,
                color_scheme: ColorScheme::Light,
                word_characters: Arc::clone(&seeded_word_characters),
            },
        );

        assert!(
            (handler.window_background_opacity() - 0.8).abs() < f32::EPSILON,
            "the spawn seed carries the window background opacity"
        );
        assert_eq!(
            handler.transparent_background_colors().get(seeded_slot),
            Some(seeded_color),
            "the spawn seed carries the configured transparent colours"
        );

        assert_eq!(
            handler
                .file_transfer_password()
                .map(FileTransferPassword::expose),
            Some("seed-pw"),
            "the spawn seed reaches the handler"
        );
        assert_eq!(&**handler.theme(), &DRACULA);
        assert!(Arc::ptr_eq(
            handler.buffer_mut().word_characters(),
            &seeded_word_characters
        ));
        assert_eq!(handler.buffer_mut().url_detection(), seeded_url_detection);
        assert_eq!(
            handler.cursor_visual_style(),
            CursorVisualStyle::VerticalLineCursorBlink
        );

        // The seed is also the configured baseline: a program's own DECSCUSR
        // overrides the current style, but RIS restores the seeded one
        // rather than the compiled default.
        handler.process_outputs(&[
            freminal_common::buffer_states::terminal_output::TerminalOutput::CursorVisualStyle(
                CursorVisualStyle::UnderlineCursorSteady,
            ),
        ]);
        assert_eq!(
            handler.cursor_visual_style(),
            CursorVisualStyle::UnderlineCursorSteady
        );
        handler.full_reset();
        assert_eq!(
            handler.cursor_visual_style(),
            CursorVisualStyle::VerticalLineCursorBlink,
            "RIS must restore the configured cursor style, not the compiled default"
        );
        assert_eq!(handler.host_capabilities(), seeded_host_capabilities);
        assert_eq!(
            handler
                .file_transfer_password()
                .map(FileTransferPassword::expose),
            Some("seed-pw"),
            "RIS keeps the configured password"
        );
    }

    /// Table test locking the repaint classification for EVERY
    /// `InputEvent` variant. `input_event_needs_repaint` is the single source
    /// of truth the PTY consumer thread uses to decide whether to wake the GUI
    /// after handling an input; a regression here (e.g. reclassifying
    /// `RequestSearchBuffer` as no-repaint, which the design review caught as a
    /// stall bug, or `ClearScrollback` as no-repaint, which would leave a stale
    /// scrollbar) would silently drop or add GUI wakes. The classifier is
    /// exhaustive (no wildcard), so adding an `InputEvent` variant forces a
    /// compile error until it is classified AND added here.
    #[test]
    fn input_event_repaint_classification() {
        use freminal_common::cursor::CursorVisualStyle;
        use freminal_common::themes::DRACULA;

        // NoRepaint: pure child-fd writes (Key/PointerInput/FocusChange).
        assert!(!input_event_needs_repaint(&InputEvent::Key(vec![b'a'])));
        assert!(!input_event_needs_repaint(&InputEvent::PointerInput(vec![
            b'a'
        ])));
        assert!(!input_event_needs_repaint(&InputEvent::FocusChange(true)));
        assert!(!input_event_needs_repaint(&InputEvent::FocusChange(false)));
        // HostCapabilitiesChange only updates a handler field no snapshot
        // carries.
        assert!(!input_event_needs_repaint(
            &InputEvent::HostCapabilitiesChange(HostCapabilities::default())
        ));
        // FileTransferBypassChange stores a handler field no snapshot carries.
        assert!(!input_event_needs_repaint(
            &InputEvent::FileTransferBypassChange(None)
        ));
        // Reply is a child-fd write only.
        assert!(!input_event_needs_repaint(&InputEvent::Reply(
            GuiReply::WindowState(WindowStateReport::Normal)
        )));
        // ColorSchemeUpdate changes no snapshot-visible state.
        assert!(!input_event_needs_repaint(&InputEvent::ColorSchemeUpdate(
            ColorScheme::Light
        )));

        // Repaint: everything that mutates snapshot-visible state, plus
        // RequestSearchBuffer and ExtractSelection (their replies are polled
        // on a later frame -> need a guaranteed wake).
        assert!(input_event_needs_repaint(&InputEvent::Resize(
            80, 24, 8, 16
        )));
        assert!(input_event_needs_repaint(&InputEvent::ScrollView {
            target: ScrollTarget::LiveBottom,
            extra_rows: 0,
        }));
        assert!(input_event_needs_repaint(&InputEvent::ThemeChange(
            (&DRACULA).into()
        )));
        // The configured transparent colours feed the resolved list the
        // snapshot carries.
        assert!(input_event_needs_repaint(
            &InputEvent::BackgroundTransparencyChange(Box::default())
        ));
        assert!(input_event_needs_repaint(&InputEvent::RequestSearchBuffer));
        assert!(input_event_needs_repaint(
            &InputEvent::ResolveSelectionUnit {
                request: UnitRequestId::FIRST,
                slot: UnitRequestSlot::ClickedUnit,
                kind: SelectionUnitKind::Word,
                row: RowNumber::ZERO,
                col: 0,
                reflow: ReflowGeneration::ZERO,
            }
        ));
        assert!(input_event_needs_repaint(&InputEvent::ExtractSelection {
            start_row: RowNumber::ZERO,
            start_col: 0,
            end_row: RowNumber::new(1),
            end_col: 1,
            reflow: ReflowGeneration::ZERO,
            shape: SelectionShape::Linear,
        }));
        // ReflowApplied only prunes the reflow log; nothing visible changes.
        assert!(!input_event_needs_repaint(&InputEvent::ReflowApplied(
            ReflowGeneration::ZERO.next()
        )));
        assert!(input_event_needs_repaint(&InputEvent::AutoDetectUrls(
            UrlDetection::Enabled
        )));
        assert!(input_event_needs_repaint(
            &InputEvent::WordCharactersChange(Arc::default())
        ));
        assert!(input_event_needs_repaint(&InputEvent::ClearScrollback));
        // A reset rewrites the screen and the modes the snapshot carries.
        assert!(input_event_needs_repaint(&InputEvent::ResetTerminal));
        assert!(input_event_needs_repaint(&InputEvent::KeepEndedPane));
        assert!(input_event_needs_repaint(&InputEvent::CursorConfigChange(
            CursorVisualStyle::VerticalLineCursorBlink,
        )));
    }

    /// Every `InputEvent` variant, one each. The match is exhaustive (no
    /// wildcard), so adding a variant fails to compile here until it is listed,
    /// and so is classified by the tests that use this list.
    fn every_input_event() -> Vec<InputEvent> {
        use freminal_common::cursor::CursorVisualStyle;
        use freminal_common::themes::DRACULA;

        let events = vec![
            InputEvent::Key(b"a".to_vec()),
            InputEvent::KeyReport(b"\x1b[97;1:3u".to_vec()),
            InputEvent::PointerInput(b"\x1b[<0;1;1M".to_vec()),
            InputEvent::Resize(20, 4, 8, 16),
            InputEvent::FocusChange(true),
            InputEvent::ScrollView {
                target: ScrollTarget::LiveBottom,
                extra_rows: 0,
            },
            InputEvent::ThemeChange((&DRACULA).into()),
            InputEvent::CursorConfigChange(CursorVisualStyle::VerticalLineCursorBlink),
            InputEvent::HostCapabilitiesChange(HostCapabilities::default()),
            InputEvent::FileTransferBypassChange(None),
            InputEvent::Reply(GuiReply::WindowState(WindowStateReport::Normal)),
            InputEvent::AutoDetectUrls(UrlDetection::Enabled),
            InputEvent::WordCharactersChange(Arc::default()),
            InputEvent::ColorSchemeUpdate(ColorScheme::Light),
            InputEvent::BackgroundTransparencyChange(Box::default()),
            InputEvent::ExtractSelection {
                start_row: RowNumber::ZERO,
                start_col: 0,
                end_row: RowNumber::new(1),
                end_col: 1,
                reflow: ReflowGeneration::ZERO,
                shape: SelectionShape::Linear,
            },
            InputEvent::ResolveSelectionUnit {
                request: UnitRequestId::FIRST,
                slot: UnitRequestSlot::ClickedUnit,
                kind: SelectionUnitKind::Word,
                row: RowNumber::ZERO,
                col: 0,
                reflow: ReflowGeneration::ZERO,
            },
            InputEvent::Consent {
                id: ConsentId::new(1),
                answer: ConsentAnswer::NotAsked(ConsentNotAsked::ReportBudgetFull),
            },
            InputEvent::ReflowApplied(ReflowGeneration::ZERO.next()),
            InputEvent::RequestSearchBuffer,
            InputEvent::ClearScrollback,
            InputEvent::ResetTerminal,
            InputEvent::KeepEndedPane,
        ];
        for event in &events {
            match event {
                InputEvent::Key(_)
                | InputEvent::KeyReport(_)
                | InputEvent::PointerInput(_)
                | InputEvent::Resize(..)
                | InputEvent::FocusChange(_)
                | InputEvent::ScrollView { .. }
                | InputEvent::ThemeChange(_)
                | InputEvent::CursorConfigChange(_)
                | InputEvent::HostCapabilitiesChange(_)
                | InputEvent::FileTransferBypassChange(_)
                | InputEvent::Reply(_)
                | InputEvent::AutoDetectUrls(_)
                | InputEvent::WordCharactersChange(_)
                | InputEvent::ColorSchemeUpdate(_)
                | InputEvent::BackgroundTransparencyChange(_)
                | InputEvent::ExtractSelection { .. }
                | InputEvent::ResolveSelectionUnit { .. }
                | InputEvent::Consent { .. }
                | InputEvent::ReflowApplied(_)
                | InputEvent::RequestSearchBuffer
                | InputEvent::ClearScrollback
                | InputEvent::ResetTerminal
                | InputEvent::KeepEndedPane => {}
            }
        }
        events
    }

    /// The reply that reports the user's paste as a paste event.
    fn paste_event_reply() -> GuiReply {
        GuiReply::KittyPasteEvent {
            location: freminal_common::buffer_states::kitty_clipboard::ClipboardLocation::Clipboard,
            listing: freminal_terminal_emulator::io::KittyMimeListing::new(vec![
                "text/plain".to_owned(),
            ]),
        }
    }

    /// Every `GuiReply` kind, one each. The match is exhaustive (no wildcard),
    /// so adding a kind fails to compile here until it is listed.
    fn every_gui_reply() -> Vec<GuiReply> {
        use freminal_common::buffer_states::kitty_clipboard::RequestTag;
        use freminal_terminal_emulator::io::Osc99CloseTracking;

        let replies = vec![
            GuiReply::WindowState(WindowStateReport::Normal),
            GuiReply::WindowPosition { x: 1, y: 2 },
            GuiReply::WindowSizePixels {
                height: 3,
                width: 4,
            },
            GuiReply::ScreenSizePixels {
                height: 5,
                width: 6,
            },
            GuiReply::IconLabel("icon".to_owned()),
            GuiReply::WindowTitle("title".to_owned()),
            GuiReply::Clipboard {
                selection: "c".into(),
                base64_payload: String::new(),
                terminator: freminal_common::buffer_states::osc_terminator::OscTerminator::St,
            },
            GuiReply::Osc99Activation {
                id: None,
                button: None,
            },
            GuiReply::Osc99Closed {
                id: None,
                tracking: Osc99CloseTracking::Tracked,
            },
            GuiReply::Osc99Alive {
                request_id: None,
                live_ids: Vec::new(),
            },
            GuiReply::KittyClipboardWrite {
                tag: RequestTag::sanitise(b"w"),
                status: KittyClipboardStatus::Done,
            },
            GuiReply::KittyClipboardData {
                tag: RequestTag::sanitise(b"r"),
                outcome: KittyClipboardReadOutcome::List(Vec::new()),
            },
            paste_event_reply(),
        ];
        for reply in &replies {
            match reply {
                GuiReply::WindowState(_)
                | GuiReply::WindowPosition { .. }
                | GuiReply::WindowSizePixels { .. }
                | GuiReply::ScreenSizePixels { .. }
                | GuiReply::IconLabel(_)
                | GuiReply::WindowTitle(_)
                | GuiReply::Clipboard { .. }
                | GuiReply::Osc99Activation { .. }
                | GuiReply::Osc99Closed { .. }
                | GuiReply::Osc99Alive { .. }
                | GuiReply::KittyClipboardWrite { .. }
                | GuiReply::KittyClipboardData { .. }
                | GuiReply::KittyPasteEvent { .. } => {}
            }
        }
        replies
    }

    /// A paste reported as a paste event returns the view like pasted text
    /// would; every other reply keeps it.
    #[test]
    fn only_the_paste_event_reply_returns_a_scrolled_back_view() {
        for reply in every_gui_reply() {
            let expected = if matches!(reply, GuiReply::KittyPasteEvent { .. }) {
                InputViewEffect::ReturnToBottom
            } else {
                InputViewEffect::Keep
            };
            let event = InputEvent::Reply(reply);
            assert_eq!(input_event_view_effect(&event), expected, "{event:?}");
        }
    }

    #[test]
    fn a_paste_event_returns_a_scrolled_back_view_and_requests_a_repaint() {
        let (mut emu, _write_rx) = scrolled_back_emulator(10);

        let outcome = input_outcome(
            &mut emu,
            &InputEvent::Reply(paste_event_reply()),
            ChildLife::Running,
        );

        assert!(matches!(outcome, InputOutcome::Repaint));
        assert_eq!(emu.build_snapshot().scroll_offset, 0);
    }

    #[test]
    fn every_other_reply_leaves_a_scrolled_back_view_alone() {
        for reply in every_gui_reply() {
            if matches!(reply, GuiReply::KittyPasteEvent { .. }) {
                continue;
            }
            let (mut emu, _write_rx) = scrolled_back_emulator(10);
            let event = InputEvent::Reply(reply);

            let outcome = input_outcome(&mut emu, &event, ChildLife::Running);

            assert!(matches!(outcome, InputOutcome::NoRepaint), "{event:?}");
            assert_eq!(emu.build_snapshot().scroll_offset, 10, "{event:?}");
        }
    }

    /// Releasing a key, or pressing a modifier on its own, is reported to the
    /// program but is not typing: the view stays where the user left it.
    #[test]
    fn a_key_report_leaves_a_scrolled_back_view_alone() {
        let (mut emu, _write_rx) = scrolled_back_emulator(10);

        let outcome = input_outcome(
            &mut emu,
            &InputEvent::KeyReport(b"\x1b[57441;1:3u".to_vec()),
            ChildLife::Running,
        );

        assert!(matches!(outcome, InputOutcome::NoRepaint));
        assert_eq!(emu.build_snapshot().scroll_offset, 10);
    }

    /// Only typed keys and pasted or inserted text return a scrolled-back view
    /// to the live bottom; every other event, pointer bytes, key reports and
    /// terminal-generated replies included, keeps it.
    #[test]
    fn input_event_view_effect_classification() {
        for event in every_input_event() {
            let expected = if matches!(event, InputEvent::Key(_)) {
                InputViewEffect::ReturnToBottom
            } else {
                InputViewEffect::Keep
            };
            assert_eq!(input_event_view_effect(&event), expected, "{event:?}");
        }
    }

    /// A 20x4 emulator whose view sits `offset` rows back in its scrollback.
    fn scrolled_back_emulator(
        offset: usize,
    ) -> (TerminalEmulator, crossbeam_channel::Receiver<PtyWrite>) {
        let (mut emu, _arming, write_rx) = settled_emulator();
        feed_lines(&mut emu, 40);
        emu.set_requested_scroll_offset(offset);
        assert_eq!(emu.build_snapshot().scroll_offset, offset, "setup");
        (emu, write_rx)
    }

    #[test]
    fn a_typed_key_returns_a_scrolled_back_view_and_requests_a_repaint() {
        let (mut emu, _write_rx) = scrolled_back_emulator(10);

        let outcome = input_outcome(
            &mut emu,
            &InputEvent::Key(b"a".to_vec()),
            ChildLife::Running,
        );

        assert!(matches!(outcome, InputOutcome::Repaint));
        assert_eq!(emu.build_snapshot().scroll_offset, 0);
    }

    #[test]
    fn a_typed_key_at_the_live_bottom_requests_no_repaint() {
        let (mut emu, _arming, _write_rx) = settled_emulator();
        feed_lines(&mut emu, 40);

        let outcome = input_outcome(
            &mut emu,
            &InputEvent::Key(b"a".to_vec()),
            ChildLife::Running,
        );

        assert!(matches!(outcome, InputOutcome::NoRepaint));
    }

    /// Everything but a typed key leaves the view where it is, and none of it
    /// asks for a repaint on account of the view.
    #[test]
    fn events_that_are_not_typing_leave_a_scrolled_back_view_alone() {
        for event in every_input_event() {
            if matches!(event, InputEvent::Key(_)) {
                continue;
            }
            let (mut emu, _write_rx) = scrolled_back_emulator(10);
            let wanted = input_event_needs_repaint(&event);

            let outcome = input_outcome(&mut emu, &event, ChildLife::Running);

            assert_eq!(
                matches!(outcome, InputOutcome::Repaint),
                wanted,
                "{event:?}"
            );
            assert_eq!(emu.build_snapshot().scroll_offset, 10, "{event:?}");
        }
    }

    /// Through the real consumer thread: a new word-character rule is stored
    /// in the buffer, and the next snapshot carries the same `Arc`.
    #[test]
    fn a_word_characters_change_reaches_the_buffer_and_the_next_snapshot() {
        use freminal_common::buffer_states::word_characters::{WordCharacterSet, WordCharacters};

        let h = exit_harness(PaneExitPolicy::Close);
        h.input_tx.send(resize(20)).unwrap();
        wait_for_snapshot(&h, |snap| snap.term_width == 20);

        let rule = Arc::new(WordCharacters::new(
            WordCharacterSet::new(":,"),
            WordCharacterSet::empty(),
        ));
        h.input_tx
            .send(InputEvent::WordCharactersChange(Arc::clone(&rule)))
            .unwrap();
        wait_for_snapshot(&h, |snap| Arc::ptr_eq(&snap.word_characters, &rule));
    }

    /// A key the ended child will never read is dropped by the handler, so it
    /// must not move the view either.
    #[test]
    fn a_key_for_an_ended_child_leaves_the_view_alone() {
        let (mut emu, _write_rx) = scrolled_back_emulator(10);

        let outcome = input_outcome(&mut emu, &InputEvent::Key(b"a".to_vec()), ChildLife::Ended);

        assert!(matches!(outcome, InputOutcome::NoRepaint));
        assert_eq!(emu.build_snapshot().scroll_offset, 10);
    }

    /// Through the real consumer thread: a typed key returns the view to the
    /// live bottom and still reaches the child; pointer bytes sent afterwards
    /// are written without moving it. A broadcast key arrives as the same
    /// `Key` on each receiving pane's own channel, so this holds per pane.
    #[test]
    fn the_consumer_thread_returns_a_scrolled_back_view_for_typing() {
        let h = exit_harness(PaneExitPolicy::Close);
        h.input_tx.send(resize(20)).unwrap();
        let output = "line\r\n".repeat(80);
        h.pty_read_tx.send(pty_read(&output)).unwrap();
        let live = wait_for_snapshot(&h, |snap| snap.max_scroll_offset > 10);

        let back = crate::gui::terminal::input::scroll_event(&live, &HashSet::new(), 5);
        h.input_tx.send(back).unwrap();
        let scrolled = wait_for_snapshot(&h, |snap| snap.scroll_offset > 0).scroll_offset;

        let mut written = Vec::new();
        let next_write = |h: &ExitHarness| loop {
            match h.write_rx.recv_timeout(EXIT_WAIT) {
                Ok(PtyWrite::Write(bytes)) => break bytes,
                Ok(_) => {}
                Err(e) => panic!("the bytes never reached the child: {e:?}"),
            }
        };

        h.input_tx
            .send(InputEvent::PointerInput(b"\x1b[<0;1;1M".to_vec()))
            .unwrap();
        // The pointer bytes reaching the child means the thread has handled
        // the event. One more line of output then publishes a snapshot that
        // can only still be scrolled back (one row further) if the pointer
        // event left the view alone: at the live bottom it would stay at 0.
        written.push(next_write(&h));
        h.pty_read_tx.send(pty_read("one more\r\n")).unwrap();
        wait_for_snapshot(&h, |snap| snap.scroll_offset == scrolled + 1);

        h.input_tx.send(InputEvent::Key(b"k".to_vec())).unwrap();
        wait_for_snapshot(&h, |snap| snap.scroll_offset == 0);
        written.push(next_write(&h));

        assert_eq!(
            written,
            vec![b"\x1b[<0;1;1M".to_vec(), b"k".to_vec()],
            "both reach the child, in order"
        );
    }

    /// Through the real consumer thread: clearing the scrollback returns the
    /// view to the live bottom, and a scroll request the GUI built from an
    /// earlier snapshot, arriving after the clear and later output, cannot
    /// put the view back into history that no longer exists.
    #[test]
    fn the_consumer_thread_returns_to_the_bottom_when_the_scrollback_is_cleared() {
        let h = exit_harness(PaneExitPolicy::Close);
        h.input_tx.send(resize(20)).unwrap();
        let output = "line\r\n".repeat(80);
        h.pty_read_tx.send(pty_read(&output)).unwrap();
        let live = wait_for_snapshot(&h, |snap| snap.max_scroll_offset > 10);

        let back = crate::gui::terminal::input::scroll_event(&live, &HashSet::new(), 5);
        h.input_tx.send(back.clone()).unwrap();
        wait_for_snapshot(&h, |snap| snap.scroll_offset > 0);

        h.input_tx.send(InputEvent::ClearScrollback).unwrap();
        let cleared = wait_for_snapshot(&h, |snap| snap.max_scroll_offset == 0);
        assert_eq!(cleared.scroll_offset, 0);

        // The request built before the clear, behind new output.
        h.pty_read_tx.send(pty_read(&output)).unwrap();
        wait_for_snapshot(&h, |snap| snap.max_scroll_offset > 10);
        h.input_tx.send(back).unwrap();
        // A later event the thread handles after the stale request.
        h.input_tx.send(resize(21)).unwrap();
        let after = wait_for_snapshot(&h, |snap| snap.term_width == 21);
        assert_eq!(after.scroll_offset, 0, "the stale request names nothing");
    }

    /// The DECRPM status digit (`1` set, `2` reset) the emulator reports for
    /// the DEC private `mode`, with whatever was already queued discarded.
    fn private_mode_status(
        emu: &mut TerminalEmulator,
        write_rx: &crossbeam_channel::Receiver<PtyWrite>,
        mode: u16,
    ) -> u8 {
        let _ = write_rx.try_iter().count();
        emu.handle_incoming_data(format!("\x1b[?{mode}$p").as_bytes());
        let reply: Vec<u8> = write_rx
            .try_iter()
            .filter_map(|msg| match msg {
                PtyWrite::Write(bytes) => Some(bytes),
                PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => None,
            })
            .flatten()
            .collect();
        let text = String::from_utf8_lossy(&reply).into_owned();
        text.strip_suffix("$y")
            .and_then(|head| head.rsplit(';').next())
            .and_then(|digits| digits.parse::<u8>().ok())
            .unwrap_or_else(|| panic!("no DECRPM reply for ?{mode}: {text:?}"))
    }

    /// The reset action is an in-band RIS: every input-reporting mode a dead
    /// program can leave on is back at its default, in both the state the
    /// emulator owns and the state the handler owns, and nothing is written
    /// to the child.
    #[test]
    fn reset_terminal_returns_every_input_reporting_mode_to_its_default() {
        use freminal_common::buffer_states::modes::{
            application_escape_key::ApplicationEscapeKey, decckm::Decckm, mouse::MouseEncoding,
            mouse::MouseTrack, rl_bracket::RlBracket, xtmsewin::XtMseWin,
        };

        let (mut emu, write_rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(20, 4, 8, 16);
        // Mouse tracking + SGR encoding, focus reporting, bracketed paste,
        // DECCKM, a kitty keyboard flag push on each screen, modifyOtherKeys,
        // in-band resize and application escape key.
        emu.handle_incoming_data(
            b"\x1b[?1003h\x1b[?1006h\x1b[?1004h\x1b[?2004h\x1b[?1h\x1b[>1u\x1b[>4;2m\x1b[?2048h\x1b[?7727h",
        );
        emu.handle_incoming_data(b"\x1b[?1049h\x1b[>1u\x1b[?1049l");

        // Setup really turned them on (the test would prove nothing if not).
        assert_ne!(emu.internal.modes.mouse_tracking, MouseTrack::default());
        assert_ne!(emu.internal.modes.mouse_encoding, MouseEncoding::default());
        assert_ne!(emu.internal.modes.focus_reporting, XtMseWin::default());
        assert_ne!(emu.internal.modes.bracketed_paste, RlBracket::default());
        assert_ne!(emu.internal.modes.cursor_key, Decckm::default());
        assert_eq!(emu.internal.handler.kitty_keyboard_flags(), 1);
        assert_eq!(emu.internal.handler.modify_other_keys_level(), 2);
        assert_ne!(
            emu.internal.handler.application_escape_key(),
            ApplicationEscapeKey::default()
        );
        assert_eq!(private_mode_status(&mut emu, &write_rx, 2048), 1);

        // Nothing queued by setup may be mistaken for a reply to the reset.
        let _ = write_rx.try_iter().count();

        assert_eq!(
            reset_terminal(&mut emu, ChildLife::Running),
            TerminalResetOutcome::Reset
        );

        assert!(
            write_rx.try_recv().is_err(),
            "a reset must write nothing to the child"
        );

        // State the emulator owns.
        assert_eq!(emu.internal.modes.mouse_tracking, MouseTrack::default());
        assert_eq!(emu.internal.modes.mouse_encoding, MouseEncoding::default());
        assert_eq!(emu.internal.modes.focus_reporting, XtMseWin::default());
        assert_eq!(emu.internal.modes.bracketed_paste, RlBracket::default());
        assert_eq!(emu.internal.modes.cursor_key, Decckm::default());
        // State the handler owns.
        assert_eq!(emu.internal.handler.modify_other_keys_level(), 0);
        assert_eq!(
            emu.internal.handler.application_escape_key(),
            ApplicationEscapeKey::default()
        );
        assert_eq!(emu.internal.handler.kitty_keyboard_flags(), 0);
        assert_eq!(private_mode_status(&mut emu, &write_rx, 2048), 2);
        assert_eq!(private_mode_status(&mut emu, &write_rx, 7727), 2);
        // The alternate screen's kitty stack was cleared too.
        emu.handle_incoming_data(b"\x1b[?1049h");
        assert_eq!(emu.internal.handler.kitty_keyboard_flags(), 0);
        emu.handle_incoming_data(b"\x1b[?1049l");

        // The next publish carries the reset state to the GUI.
        let snap = emu.build_snapshot();
        assert_eq!(snap.mouse_tracking, MouseTrack::default());
        assert_eq!(snap.mouse_encoding, MouseEncoding::default());
        assert_eq!(snap.bracketed_paste, RlBracket::default());
        assert_eq!(snap.cursor_key_app_mode, Decckm::default());
        assert_eq!(snap.modify_other_keys, 0);
        assert_eq!(snap.kitty_keyboard_flags, 0);
    }

    /// A held pane keeps what it shows: the exit notice and the state behind
    /// it survive the request, and nothing is written to the child.
    #[test]
    fn reset_terminal_leaves_a_held_pane_alone() {
        use freminal_common::buffer_states::modes::mouse::MouseTrack;

        let (mut emu, write_rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(20, 4, 8, 16);
        emu.handle_incoming_data(b"[process exited]\x1b[?1000h\x1b[?1004h");
        let _ = write_rx.try_iter().count();

        assert_eq!(
            reset_terminal(&mut emu, ChildLife::Ended),
            TerminalResetOutcome::IgnoredChildEnded
        );

        assert!(write_rx.try_recv().is_err(), "nothing is written");
        assert_eq!(visible_text(&emu.build_snapshot()), "[processexited]");
        assert_ne!(emu.internal.modes.mouse_tracking, MouseTrack::default());
        assert_eq!(private_mode_status(&mut emu, &write_rx, 1004), 1);

        // The same request on a live pane does reset both.
        assert_eq!(
            reset_terminal(&mut emu, ChildLife::Running),
            TerminalResetOutcome::Reset
        );
        assert_eq!(visible_text(&emu.build_snapshot()), "");
        assert_eq!(emu.internal.modes.mouse_tracking, MouseTrack::default());
        assert_eq!(private_mode_status(&mut emu, &write_rx, 1004), 2);
    }

    /// A mode the child turns on after the reset is not undone by it: the
    /// reset acts at its place in the stream, not afterwards.
    #[test]
    fn reset_terminal_leaves_later_output_unaffected() {
        let (mut emu, write_rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(20, 4, 8, 16);
        emu.handle_incoming_data(b"\x1b[?1000h");
        assert_eq!(
            reset_terminal(&mut emu, ChildLife::Running),
            TerminalResetOutcome::Reset
        );
        emu.handle_incoming_data(b"\x1b[?1004h");

        assert_eq!(
            emu.internal.modes.mouse_tracking,
            freminal_common::buffer_states::modes::mouse::MouseTrack::default()
        );
        assert_eq!(private_mode_status(&mut emu, &write_rx, 1004), 1);
    }

    /// A headless emulator with focus reporting and mouse tracking on and
    /// then `left_in` fed to it: the state a program that died part-way
    /// through a sequence leaves behind. Everything the setup queued for the
    /// child or the GUI is discarded, so what a test finds afterwards came
    /// from the reset.
    fn emulator_left_in(
        left_in: &[u8],
    ) -> (TerminalEmulator, crossbeam_channel::Receiver<PtyWrite>) {
        let (mut emu, write_rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(20, 4, 8, 16);
        emu.handle_incoming_data(b"\x1b[?1004h\x1b[?1000h");
        emu.handle_incoming_data(left_in);
        let _ = write_rx.try_iter().count();
        emu.internal.window_commands.clear();
        (emu, write_rx)
    }

    /// Everything a reset must achieve whatever the parser was doing before
    /// it: nothing written to the child, nothing handed to the GUI, the
    /// input-reporting modes at their defaults, and the parser back in ANSI
    /// ground state (the DECRQM reply and the text that prints prove that: a
    /// VT52 parser answers neither, and swallows text after a pending escape).
    fn assert_reset_to_ansi_ground(
        emu: &mut TerminalEmulator,
        write_rx: &crossbeam_channel::Receiver<PtyWrite>,
        what: &str,
    ) {
        use freminal_common::buffer_states::modes::{mouse::MouseTrack, xtmsewin::XtMseWin};

        assert!(
            write_rx.try_recv().is_err(),
            "{what}: a reset must write nothing to the child"
        );
        assert!(
            emu.internal.window_commands.is_empty(),
            "{what}: a reset must not act on the half-received sequence: {:?}",
            emu.internal.window_commands
        );
        assert_eq!(
            emu.internal.modes.focus_reporting,
            XtMseWin::default(),
            "{what}: focus reporting"
        );
        assert_eq!(
            emu.internal.modes.mouse_tracking,
            MouseTrack::default(),
            "{what}: mouse tracking"
        );
        assert_eq!(
            private_mode_status(emu, write_rx, 1004),
            2,
            "{what}: the parser must answer an ANSI mode query"
        );
        assert_eq!(visible_text(&emu.build_snapshot()), "", "{what}: screen");
        emu.handle_incoming_data(b"ok");
        assert_eq!(
            visible_text(&emu.build_snapshot()),
            "ok",
            "{what}: text prints again"
        );
    }

    /// A program that dies in VT52 mode (`CSI ? 2 l`) leaves the parser
    /// reading VT52 escapes, where `ESC c` is not a reset, and some VT52
    /// states swallow the bytes that would end them. The reset still returns
    /// the terminal to ANSI mode and its power-on state from each of them.
    #[test]
    fn reset_terminal_leaves_vt52_mode_from_every_vt52_parser_state() {
        let cases: [(&str, &[u8]); 6] = [
            ("VT52 ground", b"\x1b[?2l"),
            ("VT52 after ESC", b"\x1b[?2l\x1b"),
            ("VT52 ESC Y, no address byte", b"\x1b[?2l\x1bY"),
            ("VT52 ESC Y, row byte only", b"\x1b[?2l\x1bY\x25"),
            ("VT52 ESC ( ignored sequence", b"\x1b[?2l\x1b("),
            (
                "VT52 after ESC, a UTF-8 character cut short",
                b"\x1b[?2l\x1b\xe2\x82",
            ),
        ];
        for (what, left_in) in cases {
            let (mut emu, write_rx) = emulator_left_in(left_in);
            assert_eq!(
                reset_terminal(&mut emu, ChildLife::Running),
                TerminalResetOutcome::Reset
            );
            assert_reset_to_ansi_ground(&mut emu, &write_rx, what);
        }
    }

    /// A sequence the program never finished is abandoned, not completed: an
    /// unfinished CSI, escape or character-set designation must not turn into
    /// a mode change or a charset designation, and the reset still happens.
    #[test]
    fn reset_terminal_abandons_an_unfinished_ansi_sequence() {
        let cases: [(&str, &[u8]); 5] = [
            ("ESC", b"\x1b"),
            ("CSI parameters", b"\x1b[?100"),
            ("8-bit CSI parameters", b"\x1b G\x9b?10"),
            ("ESC (", b"\x1b("),
            ("ESC #", b"\x1b#"),
        ];
        for (what, left_in) in cases {
            let (mut emu, write_rx) = emulator_left_in(left_in);
            assert_eq!(
                reset_terminal(&mut emu, ChildLife::Running),
                TerminalResetOutcome::Reset
            );
            assert_reset_to_ansi_ground(&mut emu, &write_rx, what);
        }
    }

    /// A reset must not dispatch a string the program left open. A bare ESC
    /// ends an open OSC, DCS or APC *and dispatches it*, so a reset that
    /// began with ESC would let a truncated OSC 52 write the clipboard, a
    /// truncated DECRQSS query answer the child, or a truncated kitty query
    /// reply. The same holds when the string is wrapped for tmux, and when
    /// the program had switched to 8-bit controls.
    #[test]
    fn reset_terminal_does_not_dispatch_an_open_string() {
        // `aGk=` is base64 for "hi".
        let cases: [(&str, &[u8]); 7] = [
            ("OSC 52", b"\x1b]52;c;aGk="),
            ("OSC 52 ending in ESC", b"\x1b]52;c;aGk=\x1b"),
            ("DCS DECRQSS", b"\x1bP$qm"),
            (
                "DCS tmux passthrough OSC 52",
                b"\x1bPtmux;\x1b\x1b]52;c;aGk=",
            ),
            ("APC kitty graphics query", b"\x1b_Gi=31,a=q;"),
            ("APC ending in ESC", b"\x1b_Gi=31,a=q;\x1b"),
            ("8-bit OSC 52", b"\x1b G\x9d52;c;aGk="),
        ];
        for (what, left_in) in cases {
            let (mut emu, write_rx) = emulator_left_in(left_in);
            assert_eq!(
                reset_terminal(&mut emu, ChildLife::Running),
                TerminalResetOutcome::Reset
            );
            assert_reset_to_ansi_ground(&mut emu, &write_rx, what);
        }
    }

    /// The inputs above only prove the reset holds back if finishing the
    /// strings really would have acted: each one, terminated, writes the
    /// clipboard or answers the child.
    #[test]
    fn the_open_strings_would_have_acted_if_they_were_finished() {
        let (mut emu, write_rx) = emulator_left_in(b"");
        emu.handle_incoming_data(b"\x1b]52;c;aGk=\x07");
        assert_eq!(emu.internal.window_commands.len(), 1);
        emu.internal.window_commands.clear();

        emu.handle_incoming_data(b"\x1bP$qm\x1b\\");
        assert!(write_rx.try_recv().is_ok(), "DECRQSS is answered");
        let _ = write_rx.try_iter().count();

        emu.handle_incoming_data(b"\x1b_Gi=31,a=q;\x1b\\");
        assert!(write_rx.try_recv().is_ok(), "a kitty query is answered");
        let _ = write_rx.try_iter().count();

        emu.handle_incoming_data(b"\x1bPtmux;\x1b\x1b]52;c;aGk=\x07\x1b\\");
        assert_eq!(
            emu.internal.window_commands.len(),
            1,
            "a tmux-wrapped OSC 52 is replayed"
        );
    }

    /// The reply channel has no capacity limit, so replies sent while the GUI
    /// is not receiving (a hidden pane, a stalled frame) never block the PTY
    /// thread, and none is dropped: the GUI's request counting depends on
    /// that. A bounded channel fails the capacity assertion at once instead of
    /// hanging the send loop.
    #[test]
    fn clipboard_replies_never_block_the_pty_thread_or_get_dropped() {
        let (tx, rx) = clipboard_channel();
        assert_eq!(tx.capacity(), None, "the reply channel must be unbounded");

        for i in 0..1_000 {
            send_clipboard_reply(&tx, format!("reply {i}"));
        }

        let received: Vec<String> = rx.try_iter().collect();
        assert_eq!(received.len(), 1_000);
        assert_eq!(received.first().map(String::as_str), Some("reply 0"));
        assert_eq!(received.last().map(String::as_str), Some("reply 999"));
    }

    /// A dropped receiver (pane teardown) makes the reply a silent no-op.
    #[test]
    fn clipboard_reply_to_a_dropped_receiver_is_ignored() {
        let (tx, rx) = clipboard_channel();
        drop(rx);
        send_clipboard_reply(&tx, "orphan".to_owned());
    }

    // ---------------------------------------------------------------
    // Resize coalescing.
    // ---------------------------------------------------------------

    /// `(cols, rows)` of a `Resize`, or `None` for any other message.
    fn resize_dims(msg: &Result<InputEvent, RecvError>) -> Option<(usize, usize)> {
        match msg {
            Ok(InputEvent::Resize(w, h, _, _)) => Some((*w, *h)),
            _ => None,
        }
    }

    fn resize(cols: usize) -> InputEvent {
        InputEvent::Resize(cols, 24, 8, 16)
    }

    #[test]
    fn coalesce_applies_only_the_last_of_n_queued_resizes() {
        let (tx, rx) = unbounded::<InputEvent>();
        for cols in [81, 82, 83, 84] {
            tx.send(resize(cols)).unwrap();
        }

        let out = coalesce_queued_resizes(Ok(resize(80)), &rx);

        assert_eq!(resize_dims(&out.now), Some((84, 24)));
        assert!(out.next.is_none(), "drain stopped on an empty queue");
        assert!(rx.try_recv().is_err(), "every queued resize was consumed");
    }

    #[test]
    fn coalesce_lone_resize_is_returned_unchanged() {
        let (_tx, rx) = unbounded::<InputEvent>();

        let out = coalesce_queued_resizes(Ok(InputEvent::Resize(100, 30, 9, 18)), &rx);

        assert!(matches!(out.now, Ok(InputEvent::Resize(100, 30, 9, 18))));
        assert!(out.next.is_none());
    }

    #[test]
    fn coalesce_stops_at_a_non_resize_and_preserves_order() {
        // resize1, key, resize2 must be processed as exactly that sequence:
        // the key is never moved across either resize.
        let (tx, rx) = unbounded::<InputEvent>();
        tx.send(InputEvent::Key(b"k".to_vec())).unwrap();
        tx.send(resize(90)).unwrap();

        let first = coalesce_queued_resizes(Ok(resize(80)), &rx);
        assert_eq!(resize_dims(&first.now), Some((80, 24)));
        let Some(Ok(InputEvent::Key(bytes))) = first.next else {
            panic!("the key must end the drain and be carried");
        };
        assert_eq!(bytes, b"k");

        // The carried key passes through untouched and leaves the queue
        // alone, so the later resize is still waiting behind it.
        let second = coalesce_queued_resizes(Ok(InputEvent::Key(bytes)), &rx);
        assert!(matches!(second.now, Ok(InputEvent::Key(_))));
        assert!(second.next.is_none());

        let third = coalesce_queued_resizes(Ok(rx.try_recv().unwrap()), &rx);
        assert_eq!(resize_dims(&third.now), Some((90, 24)));
        assert!(third.next.is_none());
    }

    #[test]
    fn coalesce_keeps_resizes_queued_after_a_non_resize() {
        // Only resizes BEFORE the first non-resize are coalesced; a resize
        // queued after it is a separate run.
        let (tx, rx) = unbounded::<InputEvent>();
        tx.send(resize(81)).unwrap();
        tx.send(InputEvent::FocusChange(true)).unwrap();
        tx.send(resize(82)).unwrap();
        tx.send(resize(83)).unwrap();

        let out = coalesce_queued_resizes(Ok(resize(80)), &rx);

        assert_eq!(resize_dims(&out.now), Some((81, 24)));
        assert!(matches!(out.next, Some(Ok(InputEvent::FocusChange(true)))));
        assert_eq!(resize_dims(&Ok(rx.try_recv().unwrap())), Some((82, 24)));
        assert_eq!(resize_dims(&Ok(rx.try_recv().unwrap())), Some((83, 24)));
    }

    #[test]
    fn coalesce_non_resize_first_does_not_touch_the_queue() {
        let (tx, rx) = unbounded::<InputEvent>();
        tx.send(resize(81)).unwrap();

        let out = coalesce_queued_resizes(Ok(InputEvent::ClearScrollback), &rx);

        assert!(matches!(out.now, Ok(InputEvent::ClearScrollback)));
        assert!(out.next.is_none());
        assert_eq!(resize_dims(&Ok(rx.try_recv().unwrap())), Some((81, 24)));
    }

    #[test]
    fn coalesce_reports_a_channel_closed_mid_drain() {
        let (tx, rx) = unbounded::<InputEvent>();
        tx.send(resize(81)).unwrap();
        drop(tx);

        let out = coalesce_queued_resizes(Ok(resize(80)), &rx);

        // The latest resize still applies; the close is carried so the loop
        // tears down right after it, exactly as a later `recv` would have.
        assert_eq!(resize_dims(&out.now), Some((81, 24)));
        assert!(matches!(out.next, Some(Err(RecvError))));
    }

    #[test]
    fn coalesce_closed_first_message_passes_through() {
        let (_tx, rx) = unbounded::<InputEvent>();

        let out = coalesce_queued_resizes(Err(RecvError), &rx);

        assert!(matches!(out.now, Err(RecvError)));
        assert!(out.next.is_none());
    }

    /// What the child process observes: the sequence of `PtyWrite`s the
    /// consumer thread produced, as `Resize(cols)` / `Write(bytes)`.
    #[derive(Debug, PartialEq, Eq)]
    enum ChildSaw {
        Resize(usize),
        Write(Vec<u8>),
    }

    /// Queue `events` on a fresh headless pane's input channel, THEN start
    /// its real PTY consumer thread (so the whole backlog is already queued
    /// when the loop first wakes, as during a drag behind a long reflow),
    /// close the channel, and return what the child saw once the thread has
    /// exited.
    fn run_consumer_over(events: Vec<InputEvent>, recording_swap: RecordingSwap) -> Vec<ChildSaw> {
        run_consumer_over_with_echo(events, recording_swap, Arc::new(AtomicBool::new(false)))
    }

    /// As [`run_consumer_over`], with the pane's shared echo-off flag supplied
    /// by the caller (the real one is set by the PTY reader thread).
    fn run_consumer_over_with_echo(
        events: Vec<InputEvent>,
        recording_swap: RecordingSwap,
        echo_off: Arc<AtomicBool>,
    ) -> Vec<ChildSaw> {
        let (terminal, write_rx) = TerminalEmulator::new_headless(None);
        let (pty_read_tx, pty_read_rx) = freminal_terminal_emulator::io::pty_read_channel();
        let (input_tx, input_rx) = unbounded::<InputEvent>();
        let (window_cmd_tx, _window_cmd_rx) = unbounded::<WindowCommand>();
        let (clipboard_tx, _clipboard_rx) = crossbeam_channel::bounded::<String>(1);
        let (search_buffer_tx, _search_buffer_rx) = search_reply_channel();
        let (pty_dead_tx, _pty_dead_rx) = crossbeam_channel::bounded::<PaneDeath>(1);
        let (command_event_tx, _command_event_rx) = unbounded::<CommandFinishedEvent>();

        for event in events {
            input_tx.send(event).unwrap();
        }
        drop(input_tx);

        spawn_pty_consumer_thread(
            terminal,
            pty_read_rx,
            input_rx,
            window_cmd_tx,
            clipboard_tx,
            search_buffer_tx,
            None,
            Arc::new(ArcSwap::from_pointee(TerminalSnapshot::empty())),
            Arc::new(OnceLock::new()),
            pty_dead_tx,
            recording_swap,
            7,
            PaneExitPolicy::Close,
            command_event_tx,
            Arc::new(AtomicBool::new(false)),
            echo_off,
            WindowCommandBudget::default(),
            PaneVisibilityHandle::default(),
            ConsumerTiming::PRODUCTION,
        );

        // The emulator owns every sender of `write_rx`, so the channel
        // disconnects exactly when the consumer thread has exited.
        let mut saw = Vec::new();
        loop {
            match write_rx.recv_timeout(std::time::Duration::from_secs(30)) {
                Ok(PtyWrite::Resize(size)) => saw.push(ChildSaw::Resize(size.width)),
                Ok(PtyWrite::ApplyPendingResize) => {}
                Ok(PtyWrite::Write(bytes)) => saw.push(ChildSaw::Write(bytes)),
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    panic!("consumer thread did not exit after the input channel closed")
                }
            }
        }
        drop(pty_read_tx);
        saw
    }

    #[test]
    fn consumer_thread_applies_only_the_last_queued_resize() {
        let saw = run_consumer_over(
            vec![resize(70), resize(71), resize(72), resize(73)],
            freminal_terminal_emulator::recording::empty_recording_swap(),
        );
        assert_eq!(saw, vec![ChildSaw::Resize(73)]);
    }

    #[test]
    fn consumer_thread_never_reorders_input_across_a_resize() {
        let saw = run_consumer_over(
            vec![
                resize(70),
                resize(71),
                InputEvent::Key(b"a".to_vec()),
                resize(72),
                resize(73),
                InputEvent::Key(b"b".to_vec()),
                InputEvent::Key(b"c".to_vec()),
                resize(74),
            ],
            freminal_terminal_emulator::recording::empty_recording_swap(),
        );
        assert_eq!(
            saw,
            vec![
                ChildSaw::Resize(71),
                ChildSaw::Write(b"a".to_vec()),
                ChildSaw::Resize(73),
                ChildSaw::Write(b"b".to_vec()),
                ChildSaw::Write(b"c".to_vec()),
                ChildSaw::Resize(74),
            ]
        );
    }

    /// How many reads, and how many keys, [`run_consumer_over_a_backlog`]
    /// queues.
    const BACKLOG_READS: usize = 20;
    const BACKLOG_KEYS: usize = 1000;

    /// One write the child saw from a backlog run.
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum BacklogWrite {
        /// The answer to the DA1 query one read holds.
        Reply,
        Key(Vec<u8>),
    }

    fn backlog_key(number: usize) -> Vec<u8> {
        format!("k{number};").into_bytes()
    }

    /// Queue [`BACKLOG_READS`] reads, each with one DA1 query, and
    /// [`BACKLOG_KEYS`] keys, THEN start the real consumer thread with
    /// `batch_time_limit`, and return what it wrote to the child, in order, once
    /// it has exited.
    ///
    /// The input channel is closed before the thread starts, so it exits when it
    /// has taken every key. With far more keys than reads, it takes every read
    /// before that.
    fn run_consumer_over_a_backlog(batch_time_limit: std::time::Duration) -> Vec<BacklogWrite> {
        let (terminal, write_rx) = TerminalEmulator::new_headless(None);
        let (pty_read_tx, pty_read_rx) = freminal_terminal_emulator::io::pty_read_channel();
        let (input_tx, input_rx) = unbounded::<InputEvent>();
        let (window_cmd_tx, _window_cmd_rx) = unbounded::<WindowCommand>();
        let (clipboard_tx, _clipboard_rx) = crossbeam_channel::bounded::<String>(1);
        let (search_buffer_tx, _search_buffer_rx) = search_reply_channel();
        let (pty_dead_tx, _pty_dead_rx) = crossbeam_channel::bounded::<PaneDeath>(1);
        let (command_event_tx, _command_event_rx) = unbounded::<CommandFinishedEvent>();

        // The text ahead of the query gives each read a cost that no clock can
        // measure as under a nanosecond.
        let read = format!("{}\x1b[c", "x".repeat(2000));
        for _ in 0..BACKLOG_READS {
            pty_read_tx.try_send(pty_read(&read)).unwrap();
        }
        for number in 0..BACKLOG_KEYS {
            input_tx.send(InputEvent::Key(backlog_key(number))).unwrap();
        }
        drop(input_tx);
        assert_eq!(pty_read_rx.len(), BACKLOG_READS);
        assert_eq!(input_rx.len(), BACKLOG_KEYS);

        spawn_pty_consumer_thread(
            terminal,
            pty_read_rx,
            input_rx,
            window_cmd_tx,
            clipboard_tx,
            search_buffer_tx,
            None,
            Arc::new(ArcSwap::from_pointee(TerminalSnapshot::empty())),
            Arc::new(OnceLock::new()),
            pty_dead_tx,
            freminal_terminal_emulator::recording::empty_recording_swap(),
            7,
            PaneExitPolicy::Close,
            command_event_tx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
            WindowCommandBudget::default(),
            PaneVisibilityHandle::default(),
            ConsumerTiming {
                batch_time_limit,
                ..ConsumerTiming::PRODUCTION
            },
        );

        let mut writes = Vec::new();
        loop {
            match write_rx.recv_timeout(EXIT_WAIT) {
                Ok(PtyWrite::Write(bytes)) if bytes.starts_with(b"\x1b[?") => {
                    writes.push(BacklogWrite::Reply);
                }
                Ok(PtyWrite::Write(bytes)) => writes.push(BacklogWrite::Key(bytes)),
                Ok(PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize) => {}
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    panic!("consumer thread did not exit after the input channel closed")
                }
            }
        }
        drop(pty_read_tx);

        let replies = writes
            .iter()
            .filter(|write| **write == BacklogWrite::Reply)
            .count();
        assert_eq!(replies, BACKLOG_READS, "every read was applied");
        let keys: Vec<_> = writes
            .iter()
            .filter_map(|write| match write {
                BacklogWrite::Key(bytes) => Some(bytes.clone()),
                BacklogWrite::Reply => None,
            })
            .collect();
        assert_eq!(
            keys,
            (0..BACKLOG_KEYS).map(backlog_key).collect::<Vec<_>>(),
            "every key reached the child once, in order"
        );
        writes
    }

    /// How many keys the child saw between each reply and the next.
    fn keys_between_replies(writes: &[BacklogWrite]) -> Vec<usize> {
        let replies: Vec<usize> = writes
            .iter()
            .enumerate()
            .filter_map(|(at, write)| (*write == BacklogWrite::Reply).then_some(at))
            .collect();
        replies
            .windows(2)
            .map(|pair| pair[1] - pair[0] - 1)
            .collect()
    }

    /// With no time for a second read in any batch, a waiting key is served
    /// after each one, whichever channel `select!` would have picked.
    #[test]
    fn consumer_thread_serves_a_waiting_key_after_each_batch_of_reads() {
        let gaps = keys_between_replies(&run_consumer_over_a_backlog(std::time::Duration::ZERO));
        assert!(gaps.iter().all(|&keys| keys >= 1), "{gaps:?}");
    }

    /// The limit is measured against the time the batch has really run: a
    /// nanosecond is over after any read, though not before one.
    #[test]
    fn consumer_thread_times_each_batch_from_its_start() {
        let limit = std::time::Duration::from_nanos(1);
        let gaps = keys_between_replies(&run_consumer_over_a_backlog(limit));
        assert!(gaps.iter().all(|&keys| keys >= 1), "{gaps:?}");
    }

    /// Without a time limit the queued reads are one batch, so no key comes
    /// between their replies.
    #[test]
    fn consumer_thread_applies_queued_reads_as_one_batch_within_the_limit() {
        let gaps = keys_between_replies(&run_consumer_over_a_backlog(std::time::Duration::MAX));
        assert_eq!(gaps, vec![0; BACKLOG_READS - 1]);
    }

    /// A recording that is on, written to a file of its own.
    struct TestRecording {
        _dir: freminal_common::test_temp::TempDir,
        path: std::path::PathBuf,
        swap: RecordingSwap,
        join: freminal_terminal_emulator::recording::RecordingJoinHandle,
    }

    fn test_recording() -> TestRecording {
        test_recording_holding(64)
    }

    /// A recording that keeps up to `capacity` events its writer has not yet
    /// taken, and drops the rest.
    fn test_recording_holding(capacity: usize) -> TestRecording {
        use freminal_terminal_emulator::recording::{
            RecordingMetadata, TopologySnapshot, empty_recording_swap, start_recording,
        };

        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("pane.frec");
        let metadata = RecordingMetadata {
            freminal_version: "test".to_string(),
            created_at: 0,
            term: "xterm-256color".to_string(),
            initial_topology: TopologySnapshot { windows: vec![] },
            scrollback_limit: 10_000,
        };
        let (handle, join) = start_recording(&path, metadata, capacity).unwrap();
        let swap = empty_recording_swap();
        swap.store(Some(Arc::new(handle)));
        TestRecording {
            _dir: dir,
            path,
            swap,
            join,
        }
    }

    impl TestRecording {
        /// Stop the recording and read every event back from the file. This
        /// returns only once nothing else holds the recording handle.
        fn finish(mut self) -> Vec<EventPayload> {
            use freminal_terminal_emulator::recording::parse_recording;

            self.swap.store(None);
            self.join.join();
            parse_recording(&self.path)
                .unwrap()
                .events
                .into_iter()
                .map(|event| event.payload)
                .collect()
        }
    }

    /// The `PaneResize` the headless consumer's pane (id 7) records.
    const fn recorded_size(cols: u32, rows: u32) -> EventPayload {
        EventPayload::PaneResize {
            pane_id: 7,
            cols,
            rows,
        }
    }

    /// The `PtyOutput` the headless consumer's pane (id 7) records.
    fn recorded_output(text: &str) -> EventPayload {
        EventPayload::PtyOutput {
            pane_id: 7,
            data: text.as_bytes().to_vec(),
        }
    }

    #[test]
    fn consumer_thread_records_one_pane_resize_for_the_applied_size() {
        let recording = test_recording();

        let saw = run_consumer_over(
            vec![
                InputEvent::Resize(70, 20, 8, 16),
                InputEvent::Resize(71, 21, 8, 16),
                InputEvent::Resize(72, 22, 8, 16),
            ],
            Arc::clone(&recording.swap),
        );
        assert_eq!(saw, vec![ChildSaw::Resize(72)]);

        // The starting size, then only the last of the queued resizes.
        assert_eq!(
            recording.finish(),
            vec![recorded_size(100, 100), recorded_size(72, 22)]
        );
    }

    #[test]
    fn a_resize_below_the_minimum_width_is_recorded_at_the_width_applied() {
        let recording = test_recording();

        let saw = run_consumer_over(
            vec![InputEvent::Resize(1, 20, 8, 16)],
            Arc::clone(&recording.swap),
        );
        assert_eq!(saw, vec![ChildSaw::Resize(2)]);

        assert_eq!(
            recording.finish(),
            vec![recorded_size(100, 100), recorded_size(2, 20)]
        );
    }

    /// `PtyInput` is recorded verbatim while echoing and with its
    /// content blanked while the pane's echo is off; the child still receives
    /// the real bytes in both cases.
    #[test]
    fn consumer_thread_redacts_recorded_pty_input_only_while_echo_is_off() {
        for (echo_off, expected_recorded) in [(false, b"secret".to_vec()), (true, Vec::new())] {
            let recording = test_recording();

            let saw = run_consumer_over_with_echo(
                vec![InputEvent::Key(b"secret".to_vec())],
                Arc::clone(&recording.swap),
                Arc::new(AtomicBool::new(echo_off)),
            );
            assert_eq!(saw, vec![ChildSaw::Write(b"secret".to_vec())]);

            let inputs: Vec<_> = recording
                .finish()
                .into_iter()
                .filter_map(|payload| match payload {
                    EventPayload::PtyInput { pane_id, data } => Some((pane_id, data)),
                    _ => None,
                })
                .collect();
            assert_eq!(inputs, vec![(7, expected_recorded)], "echo_off={echo_off}");
        }
    }

    /// Every endpoint a test needs to drive a headless consumer thread through
    /// a child exit.
    struct ExitHarness {
        input_tx: Sender<InputEvent>,
        pty_read_tx: Sender<PtyRead>,
        child_exit_tx: Sender<ChildExitStatus>,
        arc_swap: Arc<ArcSwap<TerminalSnapshot>>,
        pty_dead_rx: Receiver<PaneDeath>,
        write_rx: Receiver<PtyWrite>,
        visibility: PaneVisibilityHandle,
        reader_shutdown: Arc<AtomicBool>,
        search_buffer_rx: Receiver<SearchCorpus>,
    }

    /// Start a headless consumer thread with a fake child-exit channel.
    fn exit_harness(exit_policy: PaneExitPolicy) -> ExitHarness {
        exit_harness_recording_to(
            exit_policy,
            freminal_terminal_emulator::recording::empty_recording_swap(),
        )
    }

    /// As [`exit_harness`], recording to whatever `recording_swap` holds.
    fn exit_harness_recording_to(
        exit_policy: PaneExitPolicy,
        recording_swap: RecordingSwap,
    ) -> ExitHarness {
        exit_harness_over(
            TerminalEmulator::new_headless(None),
            Prequeued::default(),
            exit_policy,
            recording_swap,
            ConsumerTiming::PRODUCTION,
        )
    }

    /// As [`exit_harness_recording_to`], with the history wrap's quiet
    /// interval.
    fn exit_harness_with(
        exit_policy: PaneExitPolicy,
        recording_swap: RecordingSwap,
        history_wrap_quiet: std::time::Duration,
    ) -> ExitHarness {
        exit_harness_over(
            TerminalEmulator::new_headless(None),
            Prequeued::default(),
            exit_policy,
            recording_swap,
            ConsumerTiming {
                history_wrap_quiet,
                ..ConsumerTiming::PRODUCTION
            },
        )
    }

    /// The production limits, with this one on a batch of reads.
    fn batch_limit(batch_time_limit: std::time::Duration) -> ConsumerTiming {
        ConsumerTiming {
            batch_time_limit,
            ..ConsumerTiming::PRODUCTION
        }
    }

    /// What is on the channels before the consumer thread starts.
    #[derive(Default)]
    struct Prequeued {
        reads: Vec<PtyRead>,
        inputs: Vec<InputEvent>,
        input_channel: InputChannel,
        exit: Option<ChildExitStatus>,
        /// Where finished commands are reported; `None` leaves them unread.
        command_events: Option<Sender<CommandFinishedEvent>>,
    }

    /// What becomes of the input channel once `Prequeued::inputs` are on it.
    #[derive(Default)]
    enum InputChannel {
        #[default]
        Open,
        /// Closed before the thread starts. The harness's `input_tx` then
        /// leads nowhere.
        Closed,
    }

    /// Start a headless consumer thread over `headless`, with `queued` already
    /// on its channels.
    fn exit_harness_over(
        headless: (TerminalEmulator, Receiver<PtyWrite>),
        queued: Prequeued,
        exit_policy: PaneExitPolicy,
        recording_swap: RecordingSwap,
        timing: ConsumerTiming,
    ) -> ExitHarness {
        let (terminal, write_rx) = headless;
        let (pty_read_tx, pty_read_rx) = freminal_terminal_emulator::io::pty_read_channel();
        for read in queued.reads {
            pty_read_tx.try_send(read).unwrap();
        }
        let (input_tx, input_rx) = unbounded::<InputEvent>();
        for event in queued.inputs {
            input_tx.send(event).unwrap();
        }
        let input_tx = match queued.input_channel {
            InputChannel::Open => input_tx,
            InputChannel::Closed => unbounded::<InputEvent>().0,
        };
        let (window_cmd_tx, _window_cmd_rx) = unbounded::<WindowCommand>();
        let (clipboard_tx, _clipboard_rx) = crossbeam_channel::bounded::<String>(1);
        let (search_buffer_tx, search_buffer_rx) = search_reply_channel();
        let (pty_dead_tx, pty_dead_rx) = crossbeam_channel::bounded::<PaneDeath>(1);
        let (command_event_tx, _command_event_rx) = unbounded::<CommandFinishedEvent>();
        let (child_exit_tx, child_exit_rx) = crossbeam_channel::bounded::<ChildExitStatus>(1);
        if let Some(status) = queued.exit {
            child_exit_tx.try_send(status).unwrap();
        }
        let arc_swap = Arc::new(ArcSwap::from_pointee(TerminalSnapshot::empty()));
        let visibility = PaneVisibilityHandle::default();
        let reader_shutdown = Arc::new(AtomicBool::new(false));

        spawn_pty_consumer_thread(
            terminal,
            pty_read_rx,
            input_rx,
            window_cmd_tx,
            clipboard_tx,
            search_buffer_tx,
            Some(child_exit_rx),
            Arc::clone(&arc_swap),
            Arc::new(OnceLock::new()),
            pty_dead_tx,
            recording_swap,
            7,
            exit_policy,
            queued.command_events.unwrap_or(command_event_tx),
            Arc::clone(&reader_shutdown),
            Arc::new(AtomicBool::new(false)),
            WindowCommandBudget::default(),
            visibility.clone(),
            timing,
        );

        ExitHarness {
            input_tx,
            pty_read_tx,
            child_exit_tx,
            arc_swap,
            pty_dead_rx,
            write_rx,
            visibility,
            reader_shutdown,
            search_buffer_rx,
        }
    }

    /// Wait for the pane's death signal, then check the consumer flagged the
    /// reader before it stopped receiving.
    fn assert_death_flagged(h: &ExitHarness, expected: PaneDeath) {
        assert_eq!(h.pty_dead_rx.recv_timeout(EXIT_WAIT), Ok(expected));
        assert!(
            h.reader_shutdown.load(Ordering::Acquire),
            "the consumer stopped receiving without flagging the reader"
        );
    }

    #[test]
    fn a_child_exit_with_close_flags_the_reader_shutdown() {
        let h = exit_harness(PaneExitPolicy::Close);
        h.child_exit_tx.send(ChildExitStatus::Exited(0)).unwrap();
        assert_death_flagged(&h, PaneDeath::Closed(ChildInput::Never));
    }

    #[test]
    fn a_child_exit_with_hold_flags_the_reader_shutdown() {
        let h = exit_harness(PaneExitPolicy::Hold);
        h.child_exit_tx.send(ChildExitStatus::Exited(0)).unwrap();
        assert_death_flagged(&h, PaneDeath::Held(ChildInput::Never));
    }

    /// The end of the program is reported with whether it was ever sent input.
    /// Focus, resizes, its own output and replies other than a paste are not.
    #[test]
    fn a_death_says_whether_the_program_received_input() {
        let inputs = [
            InputEvent::Key(b"x".to_vec()),
            InputEvent::KeyReport(b"x".to_vec()),
            InputEvent::PointerInput(b"x".to_vec()),
            InputEvent::Reply(paste_event_reply()),
        ];
        let not_input = || {
            [
                InputEvent::FocusChange(true),
                resize(100),
                InputEvent::Reply(GuiReply::WindowState(WindowStateReport::Normal)),
            ]
        };
        let cases = inputs
            .into_iter()
            .map(|event| (Some(event), ChildInput::Received))
            .chain([(None, ChildInput::Never)]);
        for (input, expected) in cases {
            let h = exit_harness(PaneExitPolicy::Close);
            h.pty_read_tx.send(pty_read("hello")).unwrap();
            for event in input.into_iter().chain(not_input()) {
                h.input_tx.send(event).unwrap();
            }
            // The child ends only after the thread has taken every event.
            let deadline = std::time::Instant::now() + EXIT_WAIT;
            while !h.input_tx.is_empty() {
                assert!(std::time::Instant::now() < deadline, "input not taken");
                std::thread::yield_now();
            }
            h.child_exit_tx.send(ChildExitStatus::Exited(0)).unwrap();
            assert_eq!(
                h.pty_dead_rx.recv_timeout(EXIT_WAIT),
                Ok(PaneDeath::Closed(expected))
            );
        }
    }

    #[test]
    fn the_read_channel_closing_with_close_flags_the_reader_shutdown() {
        let h = exit_harness(PaneExitPolicy::Close);
        let ExitHarness {
            pty_read_tx,
            pty_dead_rx,
            reader_shutdown,
            ..
        } = h;
        drop(pty_read_tx);
        assert_eq!(
            pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Closed(ChildInput::Never))
        );
        assert!(reader_shutdown.load(Ordering::Acquire));
    }

    #[test]
    fn the_read_channel_closing_with_hold_flags_the_reader_shutdown() {
        let h = exit_harness(PaneExitPolicy::Hold);
        let ExitHarness {
            pty_read_tx,
            pty_dead_rx,
            reader_shutdown,
            ..
        } = h;
        drop(pty_read_tx);
        assert_eq!(
            pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Held(ChildInput::Never))
        );
        assert!(reader_shutdown.load(Ordering::Acquire));
    }

    /// Ask the consumer for a corpus and wait for it.
    fn corpus_from(h: &ExitHarness) -> SearchCorpus {
        h.input_tx.send(InputEvent::RequestSearchBuffer).unwrap();
        h.search_buffer_rx
            .recv_timeout(EXIT_WAIT)
            .expect("a corpus")
    }

    /// Wait until the published snapshot shows exactly `text`.
    fn wait_for_visible_text(h: &ExitHarness, text: &str) {
        let deadline = std::time::Instant::now() + EXIT_WAIT;
        while visible_text(&h.arc_swap.load()) != text {
            assert!(
                std::time::Instant::now() < deadline,
                "the screen never showed {text:?}"
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn the_starting_size_is_recorded_before_any_output() {
        let recording = test_recording();
        let h = exit_harness_recording_to(PaneExitPolicy::Close, Arc::clone(&recording.swap));

        h.pty_read_tx.send(pty_read("A")).unwrap();
        wait_for_visible_text(&h, "A");

        assert_eq!(
            recording.finish(),
            vec![recorded_size(100, 100), recorded_output("A")]
        );
    }

    #[test]
    fn a_terminal_reset_is_recorded_at_its_place_in_the_output() {
        let recording = test_recording();
        let h = exit_harness_recording_to(PaneExitPolicy::Close, Arc::clone(&recording.swap));

        h.pty_read_tx.send(pty_read("A")).unwrap();
        wait_for_visible_text(&h, "A");
        h.input_tx.send(InputEvent::ResetTerminal).unwrap();
        // Input is handled in order: the reply means the reset is done.
        let _corpus = corpus_from(&h);
        h.pty_read_tx.send(pty_read("B")).unwrap();
        wait_for_visible_text(&h, "B");

        assert_eq!(
            recording.finish(),
            vec![
                recorded_size(100, 100),
                recorded_output("A"),
                EventPayload::TerminalReset { pane_id: 7 },
                recorded_output("B"),
            ]
        );
    }

    #[test]
    fn a_scrollback_clear_is_recorded_at_its_place_in_the_output() {
        let recording = test_recording();
        let h = exit_harness_recording_to(PaneExitPolicy::Close, Arc::clone(&recording.swap));

        h.pty_read_tx.send(pty_read("A")).unwrap();
        wait_for_visible_text(&h, "A");
        h.input_tx.send(InputEvent::ClearScrollback).unwrap();
        // Input is handled in order: the reply means the clear is done.
        let _corpus = corpus_from(&h);
        h.pty_read_tx.send(pty_read("B")).unwrap();
        // Clearing the scrollback leaves the screen as it was.
        wait_for_visible_text(&h, "AB");

        assert_eq!(
            recording.finish(),
            vec![
                recorded_size(100, 100),
                recorded_output("A"),
                EventPayload::ScrollbackClear { pane_id: 7 },
                recorded_output("B"),
            ]
        );
    }

    #[test]
    fn a_held_pane_records_a_scrollback_clear_but_not_an_ignored_reset() {
        let recording = test_recording();
        let h = exit_harness_recording_to(PaneExitPolicy::Hold, Arc::clone(&recording.swap));

        h.child_exit_tx.send(ChildExitStatus::Exited(0)).unwrap();
        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Held(ChildInput::Never))
        );
        h.input_tx.send(InputEvent::ResetTerminal).unwrap();
        h.input_tx.send(InputEvent::ClearScrollback).unwrap();
        // Input is handled in order: the reply means both are done.
        let _corpus = corpus_from(&h);

        assert_eq!(
            recording.finish(),
            vec![
                recorded_size(100, 100),
                EventPayload::ScrollbackClear { pane_id: 7 },
            ]
        );
    }

    /// Output still queued when the child's exit is noticed reaches the screen
    /// by the exit drain, and belongs in the recording like any other.
    ///
    /// A waiting image-file request makes the consumer stop listening for
    /// reads, so what is queued behind it can only be taken by the drain,
    /// whatever order the channels would otherwise be served in.
    #[test]
    fn output_drained_after_the_child_exits_is_recorded() {
        use freminal_common::host_capabilities::KittyFileTransmission;

        let request = format!(
            "A\x1b_Ga=T,t=f,f=32,s=1,v=1,i=7;{}\x1b\\",
            freminal_common::base64::encode(b"/nonexistent/image.png")
        );
        for (policy, death) in [
            (PaneExitPolicy::Close, PaneDeath::Closed(ChildInput::Never)),
            (PaneExitPolicy::Hold, PaneDeath::Held(ChildInput::Never)),
        ] {
            let recording = test_recording();
            let h = exit_harness_recording_to(policy, Arc::clone(&recording.swap));
            h.input_tx
                .send(InputEvent::HostCapabilitiesChange(HostCapabilities {
                    kitty_file_transmission: KittyFileTransmission::Ask,
                    ..HostCapabilities::default()
                }))
                .unwrap();
            // Input is handled in order: the reply means the policy is set.
            let _corpus = corpus_from(&h);
            h.pty_read_tx.send(pty_read(&request)).unwrap();
            // Published after the whole read was handled, so reads are held.
            wait_for_visible_text(&h, "A");

            // Only the first byte of this read is output.
            h.pty_read_tx
                .send(PtyRead {
                    buf: b"B--".to_vec(),
                    read_amount: 1,
                })
                .unwrap();
            h.pty_read_tx.send(pty_read("C")).unwrap();
            // Closed, so the drain ends without waiting for more.
            drop(h.pty_read_tx);
            h.child_exit_tx.send(ChildExitStatus::Exited(0)).unwrap();
            assert_eq!(h.pty_dead_rx.recv_timeout(EXIT_WAIT), Ok(death));

            assert_eq!(
                recording.finish(),
                vec![
                    recorded_size(100, 100),
                    recorded_output(&request),
                    recorded_output("B"),
                    recorded_output("C"),
                ],
                "{policy:?}"
            );
        }
    }

    /// Output that arrives behind a waiting image-file request is only stored,
    /// to be applied in one go once the user answers. It stays on the channel
    /// instead, though the batch has all the time it could want.
    #[test]
    fn reads_behind_a_waiting_image_request_stay_on_the_channel() {
        use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};

        const BEHIND: usize = 5;
        let (mut terminal, write_rx) = TerminalEmulator::new_headless(None);
        terminal
            .internal
            .handler
            .set_host_capabilities(HostCapabilities {
                kitty_file_transmission: KittyFileTransmission::Ask,
                ..HostCapabilities::default()
            });
        let request = format!(
            "A\x1b_Ga=T,t=f,f=32,s=1,v=1,i=7;{}\x1b\\",
            freminal_common::base64::encode(b"/nonexistent/image.png")
        );
        let queued = Prequeued {
            reads: std::iter::once(pty_read(&request))
                .chain((0..BEHIND).map(|_| pty_read("B")))
                .collect(),
            ..Prequeued::default()
        };

        let h = exit_harness_over(
            (terminal, write_rx),
            queued,
            PaneExitPolicy::Close,
            freminal_terminal_emulator::recording::empty_recording_swap(),
            batch_limit(std::time::Duration::MAX),
        );

        // Published once the whole batch is done.
        wait_for_visible_text(&h, "A");
        // And the loop has been round again since.
        let _corpus = corpus_from(&h);
        assert_eq!(h.pty_read_tx.len(), BEHIND);
    }

    /// The GUI's own changes to the buffer make a corpus cut before them
    /// stale, though no output arrives.
    #[test]
    fn clearing_the_scrollback_and_resetting_advance_the_output_generation() {
        let h = exit_harness(PaneExitPolicy::Close);
        let before = corpus_from(&h).output_generation;

        h.input_tx.send(InputEvent::ClearScrollback).unwrap();
        let cleared = corpus_from(&h).output_generation;
        assert!(cleared > before);

        h.input_tx.send(InputEvent::ResetTerminal).unwrap();
        assert!(corpus_from(&h).output_generation > cleared);
    }

    #[test]
    fn the_exit_message_of_a_held_pane_advances_the_output_generation() {
        let h = exit_harness(PaneExitPolicy::Hold);
        let before = corpus_from(&h).output_generation;

        h.child_exit_tx.send(ChildExitStatus::Exited(0)).unwrap();
        // Asking for a search corpus is not input to the program.
        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Held(ChildInput::Never))
        );

        let after = corpus_from(&h);
        assert!(after.output_generation > before);
        assert!(
            after
                .chars
                .contains(&freminal_common::buffer_states::tchar::TChar::from('[')),
            "fixture: the message is on the screen"
        );
    }

    /// Closing search and opening it again before the first reply arrives
    /// leaves two corpus requests in the queue. If search is then closed once
    /// more, or the pane is hidden, nothing may read either reply for a long
    /// time. The consumer thread must answer both without waiting for a reader,
    /// or the pane stops handling output and input.
    #[test]
    fn unread_search_replies_do_not_stop_the_pane() {
        let h = exit_harness(PaneExitPolicy::Close);
        h.input_tx.send(InputEvent::RequestSearchBuffer).unwrap();
        h.input_tx.send(InputEvent::RequestSearchBuffer).unwrap();
        // Input is handled in order, so this key reaches the child only once
        // both requests have been answered.
        h.input_tx.send(InputEvent::Key(b"k".to_vec())).unwrap();
        loop {
            // The wait is a hang guard, not a measurement.
            match h.write_rx.recv_timeout(EXIT_WAIT) {
                Ok(PtyWrite::Write(bytes)) if bytes == b"k" => break,
                Ok(_) => {}
                Err(e) => panic!("the consumer thread stopped at an unread search reply: {e}"),
            }
        }

        // Child output is still processed too: the terminal answers DA1.
        h.pty_read_tx.send(pty_read("\x1b[c")).unwrap();
        assert!(
            matches!(h.write_rx.recv_timeout(EXIT_WAIT), Ok(PtyWrite::Write(_))),
            "output after the search replies was not processed"
        );
        assert_eq!(
            h.search_buffer_rx.len(),
            1,
            "only the newest reply is kept for the GUI"
        );
    }

    /// A program that keeps writing while the pane's output is held for the
    /// user fills the bounded read channel and blocks its reader in `send`.
    /// When the child then exits, the consumer's exit path must end that
    /// blocked `send` (by dropping the receiver, or by replacing it), or the
    /// reader would never see the pane close.
    fn assert_a_blocked_sender_is_ended_by_the_exit_path(
        policy: PaneExitPolicy,
        expected: PaneDeath,
    ) {
        use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};

        let h = exit_harness(policy);
        h.input_tx
            .send(InputEvent::HostCapabilitiesChange(HostCapabilities {
                kitty_file_transmission: KittyFileTransmission::Ask,
                ..HostCapabilities::default()
            }))
            .unwrap();

        // The reader: an image-file request that holds the output, then reads
        // for as long as the channel takes them. It ends only when a send fails.
        let request = format!(
            "\x1b_Ga=T,t=f,f=32,s=1,v=1,i=7;{}\x1b\\",
            freminal_common::base64::encode(b"/nonexistent/image.png")
        );
        let reader_tx = h.pty_read_tx.clone();
        let (reader_done_tx, reader_done_rx) = crossbeam_channel::bounded::<()>(1);
        let reader = std::thread::spawn(move || {
            let mut next = pty_read(&request);
            let failed = loop {
                if let Err(failed) = reader_tx.send(next) {
                    break failed;
                }
                next = pty_read("x");
            };
            let _ = reader_done_tx.send(());
            failed
        });

        // Held output means the consumer stops receiving, so the channel fills
        // to its bound and the reader is blocked in its next `send`. It cannot
        // fill otherwise, because the consumer would be taking the reads.
        let capacity = freminal_terminal_emulator::io::PTY_READ_QUEUE_CAPACITY;
        let deadline = std::time::Instant::now() + EXIT_WAIT;
        while h.pty_read_tx.len() < capacity {
            assert!(
                std::time::Instant::now() < deadline,
                "the channel never filled: the output was not held"
            );
            std::thread::yield_now();
        }

        h.child_exit_tx.send(ChildExitStatus::Exited(0)).unwrap();
        assert_eq!(h.pty_dead_rx.recv_timeout(EXIT_WAIT), Ok(expected));
        // A hang guard: only a failed `send` ends the reader.
        assert_eq!(
            reader_done_rx.recv_timeout(EXIT_WAIT),
            Ok(()),
            "the blocked reader was not ended by the exit path"
        );
        reader.join().unwrap();
    }

    #[test]
    fn a_child_exit_ends_a_reader_blocked_on_the_full_channel_with_close() {
        assert_a_blocked_sender_is_ended_by_the_exit_path(
            PaneExitPolicy::Close,
            PaneDeath::Closed(ChildInput::Never),
        );
    }

    #[test]
    fn a_child_exit_ends_a_reader_blocked_on_the_full_channel_with_hold() {
        assert_a_blocked_sender_is_ended_by_the_exit_path(
            PaneExitPolicy::Hold,
            PaneDeath::Held(ChildInput::Never),
        );
    }

    /// A background job that keeps writing to the terminal, more often than
    /// the drain's idle wait, must not keep the drain after the child's exit
    /// going: the pane still reaches its exit policy.
    fn assert_a_steady_writer_cannot_hold_the_drain(policy: PaneExitPolicy, expected: PaneDeath) {
        let h = exit_harness(policy);
        let (stop_tx, stop_rx) = crossbeam_channel::bounded::<()>(0);
        let writer_tx = h.pty_read_tx.clone();
        let writer = std::thread::spawn(move || {
            // The interval is the writer's pace, not a wait for anything.
            while stop_rx
                .recv_timeout(std::time::Duration::from_millis(10))
                .is_err_and(|e| e == crossbeam_channel::RecvTimeoutError::Timeout)
            {
                if writer_tx.send(pty_read("x")).is_err() {
                    return;
                }
            }
        });

        h.child_exit_tx.send(ChildExitStatus::Exited(0)).unwrap();
        let death = h.pty_dead_rx.recv_timeout(EXIT_WAIT);

        drop(stop_tx);
        writer.join().unwrap();
        assert_eq!(death, Ok(expected));
    }

    #[test]
    fn a_job_that_keeps_writing_cannot_hold_the_drain_open_with_close() {
        assert_a_steady_writer_cannot_hold_the_drain(
            PaneExitPolicy::Close,
            PaneDeath::Closed(ChildInput::Never),
        );
    }

    #[test]
    fn a_job_that_keeps_writing_cannot_hold_the_drain_open_with_hold() {
        assert_a_steady_writer_cannot_hold_the_drain(
            PaneExitPolicy::Hold,
            PaneDeath::Held(ChildInput::Never),
        );
    }

    /// Run the consumer thread over a full read channel whose program has
    /// already exited, one read to a batch, with `inputs` waiting too.
    fn exited_over_a_full_channel(
        policy: PaneExitPolicy,
        inputs: Vec<InputEvent>,
        input_channel: InputChannel,
        recording_swap: RecordingSwap,
    ) -> ExitHarness {
        let capacity = freminal_terminal_emulator::io::PTY_READ_QUEUE_CAPACITY;
        let reads = std::iter::repeat_with(|| pty_read("x\r\n"))
            .take(capacity - 1)
            .chain([pty_read("ZZMARKER")])
            .collect();
        exit_harness_over(
            TerminalEmulator::new_headless(None),
            Prequeued {
                reads,
                inputs,
                input_channel,
                exit: Some(ChildExitStatus::Exited(0)),
                command_events: None,
            },
            policy,
            recording_swap,
            batch_limit(std::time::Duration::ZERO),
        )
    }

    /// Input that is recorded even once the child has ended, so a recording
    /// shows when each was served.
    fn clears(count: usize) -> Vec<InputEvent> {
        std::iter::repeat_with(|| InputEvent::ClearScrollback)
            .take(count)
            .collect()
    }

    fn count_of(events: &[EventPayload], wanted: fn(&EventPayload) -> bool) -> usize {
        events.iter().filter(|event| wanted(event)).count()
    }

    const fn is_output(event: &EventPayload) -> bool {
        matches!(event, EventPayload::PtyOutput { .. })
    }

    const fn is_clear(event: &EventPayload) -> bool {
        matches!(event, EventPayload::ScrollbackClear { .. })
    }

    /// The exit is ready from the start, beside the reads and the input, and
    /// `select!` picks among them at random. It could stay unpicked until the
    /// 157th read only by losing at least 156 picks of one in four or better,
    /// odds of under 1 in 10^19. So the last hundred reads are applied after
    /// the program has ended.
    #[test]
    fn input_is_served_between_the_reads_applied_after_the_program_ended() {
        let recording = test_recording_holding(4096);
        let h = exited_over_a_full_channel(
            PaneExitPolicy::Close,
            clears(2000),
            InputChannel::Open,
            Arc::clone(&recording.swap),
        );
        assert_death_flagged(&h, PaneDeath::Closed(ChildInput::Never));

        let events = recording.finish();
        let outputs: Vec<usize> = events
            .iter()
            .enumerate()
            .filter_map(|(at, event)| is_output(event).then_some(at))
            .collect();
        assert_eq!(
            outputs.len(),
            freminal_terminal_emulator::io::PTY_READ_QUEUE_CAPACITY
        );
        let unanswered = outputs[outputs.len() - 100..]
            .windows(2)
            .filter(|pair| !events[pair[0]..pair[1]].iter().any(is_clear))
            .count();
        assert_eq!(unanswered, 0, "reads with no input served between them");
    }

    /// Closing the pane ends its thread, however much output is left. The exit
    /// could stay unpicked while all 100 events are taken only by losing at
    /// least 50 picks of one in four or better, odds of under 1 in 10^6, and
    /// the thread ends early then too.
    #[test]
    fn a_pane_closed_during_the_drain_leaves_the_rest_of_the_output() {
        let recording = test_recording_holding(4096);
        let h = exited_over_a_full_channel(
            PaneExitPolicy::Hold,
            clears(100),
            InputChannel::Closed,
            Arc::clone(&recording.swap),
        );
        // The thread ends without reporting the pane's death.
        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Err(crossbeam_channel::RecvTimeoutError::Disconnected)
        );

        let applied = count_of(&recording.finish(), is_output);
        assert!(
            applied < freminal_terminal_emulator::io::PTY_READ_QUEUE_CAPACITY,
            "{applied} reads applied"
        );
    }

    /// The key waits behind 200 other events. The exit could stay unpicked
    /// until they are taken only by losing at least 100 picks of one in four or
    /// better, odds of under 1 in 10^12. At least one event is served per read,
    /// and 256 reads are queued, so the key is served while the drain is still
    /// under way.
    #[test]
    fn a_key_served_during_the_drain_is_not_input_the_program_received() {
        let recording = test_recording_holding(4096);
        let mut inputs = clears(200);
        inputs.push(InputEvent::Key(b"k".to_vec()));
        inputs.extend(clears(1));
        let h = exited_over_a_full_channel(
            PaneExitPolicy::Close,
            inputs,
            InputChannel::Open,
            Arc::clone(&recording.swap),
        );
        assert_death_flagged(&h, PaneDeath::Closed(ChildInput::Never));

        let events = recording.finish();
        assert_eq!(
            count_of(&events, is_clear),
            201,
            "the event behind the key was served, so the key was too"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, EventPayload::PtyInput { .. })),
            "the key was written to an ended program"
        );
    }

    #[test]
    fn every_read_queued_at_the_exit_is_applied() {
        for (policy, death) in [
            (PaneExitPolicy::Close, PaneDeath::Closed(ChildInput::Never)),
            (PaneExitPolicy::Hold, PaneDeath::Held(ChildInput::Never)),
        ] {
            let recording = test_recording_holding(4096);
            let h = exited_over_a_full_channel(
                policy,
                Vec::new(),
                InputChannel::Open,
                Arc::clone(&recording.swap),
            );
            assert_death_flagged(&h, death);

            assert_eq!(
                count_of(&recording.finish(), is_output),
                freminal_terminal_emulator::io::PTY_READ_QUEUE_CAPACITY,
                "{policy:?}"
            );
            let text = visible_text(&h.arc_swap.load());
            assert!(text.contains("ZZMARKER"), "{policy:?}: {text}");
        }
    }

    /// A policy change served while the drain is under way lets the next
    /// image-file request in the ended program's output ask the user again,
    /// which holds the output. It is let go at once: nothing is left unread.
    ///
    /// The change waits behind 200 other events, so as for the key above it is
    /// served after the exit was noticed (odds against of under 1 in 10^12)
    /// and before the request, the 251st of 256 reads.
    #[test]
    fn output_of_an_ended_program_is_not_held_after_a_policy_change() {
        use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};

        let capacity = freminal_terminal_emulator::io::PTY_READ_QUEUE_CAPACITY;
        let request = format!(
            "\x1b_Ga=T,t=f,f=32,s=1,v=1,i=7;{}\x1b\\",
            freminal_common::base64::encode(b"/nonexistent/image.png")
        );
        let mut reads: Vec<PtyRead> = std::iter::repeat_with(|| pty_read("x\r\n"))
            .take(capacity - 6)
            .collect();
        reads.push(pty_read(&request));
        reads.extend(std::iter::repeat_with(|| pty_read("x\r\n")).take(4));
        reads.push(pty_read("ZZMARKER"));
        let mut inputs = clears(200);
        inputs.push(InputEvent::HostCapabilitiesChange(HostCapabilities {
            kitty_file_transmission: KittyFileTransmission::Ask,
            ..HostCapabilities::default()
        }));

        let recording = test_recording_holding(4096);
        let h = exit_harness_over(
            TerminalEmulator::new_headless(None),
            Prequeued {
                reads,
                inputs,
                exit: Some(ChildExitStatus::Exited(0)),
                ..Prequeued::default()
            },
            PaneExitPolicy::Hold,
            Arc::clone(&recording.swap),
            batch_limit(std::time::Duration::ZERO),
        );
        // A hang guard, shorter than the time a request waits for its answer.
        assert_eq!(
            h.pty_dead_rx
                .recv_timeout(std::time::Duration::from_secs(20)),
            Ok(PaneDeath::Held(ChildInput::Never))
        );

        assert_eq!(count_of(&recording.finish(), is_output), capacity);
        let text = visible_text(&h.arc_swap.load());
        assert!(text.contains("ZZMARKER"), "{text}");
    }

    /// The number on the last `L<number>` line a snapshot shows.
    fn last_numbered_line(snap: &TerminalSnapshot) -> usize {
        visible_text(snap)
            .rsplit('L')
            .next()
            .and_then(|number| number.parse().ok())
            .unwrap_or(0)
    }

    /// The pane keeps publishing while the drain applies its output.
    ///
    /// Each read prints its number and completes a command. The command
    /// channel holds nothing, so the thread waits in each publish until the
    /// command is taken here, and the publish before it is done by then. The
    /// exit could stay unpicked until the 157th read only by losing at least
    /// 156 picks of one in four or better, odds of under 1 in 10^19.
    #[test]
    fn each_read_applied_after_the_program_ended_is_published() {
        let capacity = freminal_terminal_emulator::io::PTY_READ_QUEUE_CAPACITY;
        let mark = |letter: &str| format!("\x1b]133;{letter};aid=freminal-7\x07");
        let reads = (1..=capacity)
            .map(|number| {
                pty_read(&format!(
                    "{}{}{}L{number}\r\n{}",
                    mark("A"),
                    mark("B"),
                    mark("C"),
                    mark("D;0")
                ))
            })
            .collect();
        let (command_event_tx, command_event_rx) =
            crossbeam_channel::bounded::<CommandFinishedEvent>(0);

        let h = exit_harness_over(
            TerminalEmulator::new_headless(None),
            Prequeued {
                reads,
                exit: Some(ChildExitStatus::Exited(0)),
                command_events: Some(command_event_tx),
                ..Prequeued::default()
            },
            PaneExitPolicy::Close,
            freminal_terminal_emulator::recording::empty_recording_swap(),
            batch_limit(std::time::Duration::ZERO),
        );
        for number in 1..=capacity {
            command_event_rx
                .recv_timeout(EXIT_WAIT)
                .expect("a finished command for each read");
            let shown = last_numbered_line(&h.arc_swap.load());
            assert!(
                number <= capacity - 100 || shown + 1 >= number,
                "after read {number} the pane still showed line {shown}"
            );
        }
        assert_death_flagged(&h, PaneDeath::Closed(ChildInput::Never));
    }

    /// The read channel can close while the drain of an ended program is under
    /// way. The held pane still says how the program ended, which by then only
    /// the drain knows.
    #[test]
    fn a_read_channel_that_closes_during_the_drain_keeps_the_exit_status() {
        let h = exit_harness_over(
            TerminalEmulator::new_headless(None),
            Prequeued {
                reads: std::iter::repeat_with(|| pty_read("x\r\n"))
                    .take(200)
                    .collect(),
                exit: Some(ChildExitStatus::Exited(3)),
                ..Prequeued::default()
            },
            PaneExitPolicy::Hold,
            freminal_terminal_emulator::recording::empty_recording_swap(),
            batch_limit(std::time::Duration::ZERO),
        );
        let ExitHarness {
            input_tx: _input_tx,
            pty_read_tx,
            pty_dead_rx,
            arc_swap,
            ..
        } = h;
        drop(pty_read_tx);

        assert_eq!(
            pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Held(ChildInput::Never))
        );
        let text = visible_text(&arc_swap.load());
        assert!(text.ends_with("[processexitedwithstatus3]"), "{text}");
    }

    /// A held pane keeps the last lines of a large backlog of output that was
    /// queued when its child exited.
    #[test]
    fn a_held_pane_keeps_the_end_of_a_large_backlog() {
        let h = exit_harness(PaneExitPolicy::Hold);
        let filler = format!("{}\r\n", "x".repeat(78)).repeat(12);
        for _ in 0..10_000 {
            h.pty_read_tx.send(pty_read(&filler)).unwrap();
        }
        h.pty_read_tx.send(pty_read("ZZMARKER\r\n")).unwrap();
        h.child_exit_tx.send(ChildExitStatus::Exited(0)).unwrap();

        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Held(ChildInput::Never))
        );
        let text = visible_text(&h.arc_swap.load());
        assert!(
            text.contains("ZZMARKER"),
            "the last output was lost: {text}"
        );
    }

    fn pty_read(text: &str) -> PtyRead {
        PtyRead {
            buf: text.as_bytes().to_vec(),
            read_amount: text.len(),
        }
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

    const EXIT_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

    /// A key that reaches a held pane's PTY thread anyway (a running pane's
    /// broadcast fan-out goes straight to `input_tx`) is dropped: nothing is
    /// written to the PTY, the pane is not closed (no second death signal) and
    /// the thread keeps serving the input behind it.
    #[test]
    fn a_key_arriving_on_a_held_pane_is_dropped_and_the_pane_stays_open() {
        let h = exit_harness(PaneExitPolicy::Hold);
        h.child_exit_tx.send(ChildExitStatus::Exited(0)).unwrap();
        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Held(ChildInput::Never))
        );

        h.input_tx
            .send(InputEvent::Key(b"broadcast".to_vec()))
            .unwrap();
        h.input_tx.send(resize(90)).unwrap();
        loop {
            match h.write_rx.recv_timeout(EXIT_WAIT) {
                Ok(PtyWrite::Resize(size)) => {
                    assert_eq!(size.width, 90, "the thread kept serving input");
                    break;
                }
                Ok(PtyWrite::ApplyPendingResize) => {}
                other => panic!("the key must not reach the PTY: {other:?}"),
            }
        }
        assert!(
            h.pty_dead_rx.try_recv().is_err(),
            "the pane is not closed by a dropped key"
        );
    }

    /// The next bytes the pane writes to the child, skipping resize traffic.
    fn next_child_write(h: &ExitHarness) -> Vec<u8> {
        loop {
            match h.write_rx.recv_timeout(EXIT_WAIT) {
                Ok(PtyWrite::Write(bytes)) => return bytes,
                Ok(PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize) => {}
                other => panic!("expected a write to the child: {other:?}"),
            }
        }
    }

    /// The consumer thread applies a delivered `BackgroundTransparencyChange`
    /// before the output behind it: the window opacity and the configured
    /// colour both reach the next `OSC 21` query's reply.
    #[test]
    fn a_delivered_background_transparency_answers_the_next_osc_21_query() {
        use freminal_common::colors::{
            BackgroundTransparency, TransparentBackgroundColor, TransparentBackgroundColors,
            TransparentColorIndex, TransparentOpacity,
        };

        let h = exit_harness(PaneExitPolicy::Close);
        let slot = TransparentColorIndex::new(1).expect("slot 1 exists");
        let configured = TransparentBackgroundColors::empty().with(
            slot,
            Some(TransparentBackgroundColor {
                rgb: (0x10, 0x20, 0x30),
                opacity: TransparentOpacity::Window,
            }),
        );
        h.input_tx
            .send(InputEvent::BackgroundTransparencyChange(Box::new(
                BackgroundTransparency {
                    window_opacity: 0.5,
                    configured,
                },
            )))
            .unwrap();
        // The delivered list reaches a published snapshot, which is what the
        // GUI draws from.
        let published =
            wait_for_snapshot(&h, |snap| snap.transparent_background_colors == configured);
        assert_eq!(published.transparent_background_colors, configured);
        // The key is written to the child only once every event queued before
        // it has been applied, so it orders the delivery before the query.
        h.input_tx.send(InputEvent::Key(b"sync".to_vec())).unwrap();
        assert_eq!(next_child_write(&h), b"sync".to_vec());

        h.pty_read_tx
            .send(pty_read("\x1b]21;transparent_background_color1=?\x1b\\"))
            .unwrap();
        assert_eq!(
            next_child_write(&h),
            b"\x1b]21;transparent_background_color1=rgb:10/20/30@0.5000\x1b\\".to_vec()
        );

        // A second delivery replaces both.
        h.input_tx
            .send(InputEvent::BackgroundTransparencyChange(Box::default()))
            .unwrap();
        wait_for_snapshot(&h, |snap| snap.transparent_background_colors.is_empty());
        h.input_tx.send(InputEvent::Key(b"sync".to_vec())).unwrap();
        assert_eq!(next_child_write(&h), b"sync".to_vec());
        h.pty_read_tx
            .send(pty_read("\x1b]21;transparent_background_color1=?\x1b\\"))
            .unwrap();
        assert_eq!(
            next_child_write(&h),
            b"\x1b]21;transparent_background_color1=\x1b\\".to_vec()
        );
    }

    /// Wait until the published snapshot satisfies `done`, returning it.
    fn wait_for_snapshot(
        h: &ExitHarness,
        done: impl Fn(&TerminalSnapshot) -> bool,
    ) -> Arc<TerminalSnapshot> {
        wait_for_snapshot_of(&h.arc_swap, done)
    }

    /// As [`wait_for_snapshot`], for a harness that has been taken apart.
    fn wait_for_snapshot_of(
        arc_swap: &ArcSwap<TerminalSnapshot>,
        done: impl Fn(&TerminalSnapshot) -> bool,
    ) -> Arc<TerminalSnapshot> {
        let deadline = std::time::Instant::now() + EXIT_WAIT;
        loop {
            let snap = arc_swap.load_full();
            if done(&snap) {
                return snap;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the expected snapshot was never published"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Feed a line wider than 40 columns at 80 columns, then narrow the pane
    /// to 40, and return the first snapshot published at 40 columns.
    ///
    /// Waiting for the final width, not merely for any reflow, matters: the
    /// reflow from the first resize is published before the narrowing is
    /// applied, and acknowledging that earlier generation would leave the later
    /// one in the log. Nothing is sent after the narrowing, so the returned
    /// snapshot's latest generation is the last the pane will ever have.
    fn reflowed_snapshot(h: &ExitHarness) -> Arc<TerminalSnapshot> {
        h.input_tx.send(resize(80)).unwrap();
        h.pty_read_tx
            .send(pty_read(&format!("{}\r\n", "x".repeat(60))))
            .unwrap();
        h.input_tx.send(resize(40)).unwrap();
        wait_for_snapshot(h, |snap| {
            snap.term_width == 40 && snap.reflow_latest > ReflowGeneration::ZERO
        })
    }

    /// A consumer-thread pane with history, 80 columns wide and published.
    fn pane_with_history() -> ExitHarness {
        feed_history(exit_harness(PaneExitPolicy::Close))
    }

    fn feed_history(h: ExitHarness) -> ExitHarness {
        // The resize and the history arrive on different channels, and a
        // resize handled after the history would be one more generation.
        h.input_tx.send(resize(80)).unwrap();
        wait_for_input_handled(&h);
        h.pty_read_tx
            .send(pty_read(&format!("{}\r\n", "x".repeat(60)).repeat(100)))
            .unwrap();
        h.pty_read_tx.send(pty_read("Z")).unwrap();
        wait_for_snapshot(&h, |snap| visible_text(snap).ends_with('Z'));
        h
    }

    /// Wait until every input event sent so far has been handled: a key sent
    /// after them has reached the child.
    fn wait_for_input_handled(h: &ExitHarness) {
        h.input_tx.send(InputEvent::Key(b"sync".to_vec())).unwrap();
        while !matches!(
            h.write_rx
                .recv_timeout(EXIT_WAIT)
                .expect("the key reaches the child"),
            PtyWrite::Write(bytes) if bytes == b"sync"
        ) {}
    }

    /// Each wrap of the history is one generation of the reflow log, and a
    /// column switch adds none, so the generations count the wraps.
    fn wraps_so_far(h: &ExitHarness) -> u64 {
        let latest = h.arc_swap.load().reflow_latest;
        let mut generation = ReflowGeneration::ZERO;
        let mut count = 0;
        while generation < latest {
            generation = generation.next();
            count += 1;
        }
        count
    }

    /// The switches are one chunk, so there is no gap among them for the quiet
    /// period to end in, however the threads are scheduled. When the period
    /// ends is tested on its own, with given instants.
    #[test]
    fn a_pause_after_column_switches_wraps_the_history_once() {
        let h = pane_with_history();
        let before = wraps_so_far(&h);
        let wrapped_before = h.arc_swap.load().reflow_latest;

        // `?40h` allows the column switches.
        h.pty_read_tx
            .send(pty_read(&format!(
                "\x1b[?40h{}",
                "\x1b[?3h\x1b[?3l\x1b[?3h".repeat(50)
            )))
            .unwrap();

        wait_for_snapshot(&h, |snap| snap.reflow_latest > wrapped_before);
        assert_eq!(wraps_so_far(&h), before + 1);
    }

    /// A consumer whose program printed a history, switched columns as its
    /// last output and exited, all queued before it started, with no quiet
    /// interval: the wrap is due to run the moment nothing holds it back.
    ///
    /// Each read is a batch of its own. The exit could stay unnoticed until
    /// the switch is applied only by losing more than 200 picks of one in
    /// three or better.
    fn exited_after_a_column_switch(policy: PaneExitPolicy) -> ExitHarness {
        let line = format!("{}\r\n", "x".repeat(60));
        let reads = std::iter::repeat_with(|| pty_read(&line))
            .take(200)
            .chain([pty_read("\x1b[?40h\x1b[?3h")])
            .collect();
        exit_harness_over(
            TerminalEmulator::new_headless(None),
            Prequeued {
                reads,
                exit: Some(ChildExitStatus::Exited(0)),
                ..Prequeued::default()
            },
            policy,
            freminal_terminal_emulator::recording::empty_recording_swap(),
            ConsumerTiming {
                batch_time_limit: std::time::Duration::ZERO,
                history_wrap_quiet: std::time::Duration::ZERO,
                ..ConsumerTiming::PRODUCTION
            },
        )
    }

    /// The pane that closes publishes for the last time when the drain is
    /// over, so what it publishes shows whether the wrap ran before that.
    #[test]
    fn the_history_is_not_wrapped_while_an_ended_programs_output_is_applied() {
        let h = exited_after_a_column_switch(PaneExitPolicy::Close);

        assert_death_flagged(&h, PaneDeath::Closed(ChildInput::Never));

        assert_eq!(h.arc_swap.load().term_width, 132, "setup: switched");
        assert_eq!(wraps_so_far(&h), 0);
    }

    #[test]
    fn a_held_pane_wraps_the_history_its_last_output_switched_once() {
        let h = exited_after_a_column_switch(PaneExitPolicy::Hold);

        assert_death_flagged(&h, PaneDeath::Held(ChildInput::Never));
        wait_for_snapshot(&h, |snap| snap.reflow_latest > ReflowGeneration::ZERO);
        // The loop has been round again since.
        let _corpus = corpus_from(&h);

        assert_eq!(wraps_so_far(&h), 1);
    }

    /// The history of a pane that waits to close is left alone, however long
    /// that takes, and is wrapped once the pane is kept.
    #[test]
    fn a_pane_that_waits_to_close_wraps_its_history_only_when_it_is_kept() {
        let h = exited_after_a_column_switch(PaneExitPolicy::Close);
        assert_death_flagged(&h, PaneDeath::Closed(ChildInput::Never));
        for _ in 0..20 {
            let _corpus = corpus_from(&h);
        }
        assert_eq!(wraps_so_far(&h), 0);

        h.input_tx.send(InputEvent::KeepEndedPane).unwrap();
        wait_for_snapshot(&h, |snap| snap.reflow_latest > ReflowGeneration::ZERO);
        let _corpus = corpus_from(&h);
        assert_eq!(wraps_so_far(&h), 1);
    }

    /// Send column switches and then `holding`, which holds drawing back until
    /// a deadline of its own, and check that the deadline does not wrap the
    /// history. The history wrap's own quiet interval is far longer than the
    /// test, so any wrap is another arm's doing.
    fn assert_the_end_of_a_hold_does_not_wrap(holding: &str) {
        let h = feed_history(exit_harness_with(
            PaneExitPolicy::Close,
            freminal_terminal_emulator::recording::empty_recording_swap(),
            std::time::Duration::from_secs(3600),
        ));
        let before = wraps_so_far(&h);
        let chunk = format!("\x1b[?40h\x1b[?3h{holding}");
        let (mut alone, _replies) = TerminalEmulator::new_headless(None);
        alone.handle_incoming_data(chunk.as_bytes());
        assert!(alone.build_snapshot().skip_draw, "setup: drawing is held");

        h.pty_read_tx.send(pty_read(&chunk)).unwrap();
        // The first snapshot of the chunk is held; drawing resumes at the
        // deadline.
        wait_for_snapshot(&h, |snap| snap.term_width == 132 && !snap.skip_draw);
        // Whatever the deadline's arm did after publishing is done once a
        // later key has reached the child.
        wait_for_input_handled(&h);

        assert_eq!(wraps_so_far(&h), before);
    }

    #[test]
    fn a_synchronized_update_timeout_does_not_wrap_the_history() {
        assert_the_end_of_a_hold_does_not_wrap("\x1b[?2026h");
    }

    #[test]
    fn a_graphics_hold_limit_does_not_wrap_the_history() {
        // A chunked transfer that replaces a stored image and never finishes.
        assert_the_end_of_a_hold_does_not_wrap(
            "\x1b_Ga=T,f=24,s=1,v=1,i=1,q=2;AAAA\x1b\\\
             \x1b_Ga=T,f=24,s=2,v=2,i=1,q=2,m=1;AAAA\x1b\\",
        );
    }

    /// A selection-unit request travels the whole PTY-side path: the event goes
    /// in, the consumer thread resolves it against its buffer, and the next
    /// snapshot it publishes carries the answer with the request's id.
    #[test]
    fn a_selection_unit_request_is_answered_in_the_next_snapshot() {
        let h = exit_harness(PaneExitPolicy::Close);
        h.input_tx.send(resize(40)).unwrap();
        h.pty_read_tx
            .send(pty_read(&format!("{}\r\nZ", "x".repeat(60))))
            .unwrap();
        let shown = wait_for_snapshot(&h, |snap| {
            snap.term_width == 40 && visible_text(snap).ends_with('Z')
        });
        let first_row = shown.row_base;
        let request = UnitRequestId::FIRST.next();

        // Clicked on the second of the line's two rows.
        h.input_tx
            .send(InputEvent::ResolveSelectionUnit {
                request,
                slot: UnitRequestSlot::ClickedUnit,
                kind: SelectionUnitKind::Line,
                row: RowNumber::new(first_row.get() + 1),
                col: 3,
                reflow: shown.reflow_latest,
            })
            .unwrap();
        let answered = wait_for_snapshot(&h, |snap| snap.resolved_units.clicked_unit.is_some());
        let answer = answered.resolved_units.clicked_unit.unwrap();
        assert_eq!(answer.request, request);
        assert_eq!(answer.kind, SelectionUnitKind::Line);
        assert_eq!(
            answer.resolution,
            UnitResolution::Resolved(UnitExtent {
                start: UnitCell {
                    row: first_row,
                    col: 0
                },
                end: UnitCell {
                    row: RowNumber::new(first_row.get() + 1),
                    col: 19
                },
                text: UnitText::Present
            })
        );
    }

    /// The GUI's acknowledgement reaches the emulator and the snapshot the
    /// thread publishes next no longer carries the reflows it covers.
    #[test]
    fn reflow_applied_prunes_the_published_reflow_log() {
        let h = exit_harness(PaneExitPolicy::Close);
        let reflowed = reflowed_snapshot(&h);
        let latest = reflowed.reflow_latest;
        assert!(
            reflowed.reflow_log.is_some(),
            "the reflow is in the log until it is acknowledged"
        );

        h.input_tx.send(InputEvent::ReflowApplied(latest)).unwrap();
        let pruned = wait_for_snapshot(&h, |snap| snap.reflow_log.is_none());
        assert_eq!(
            pruned.reflow_latest, latest,
            "acknowledging does not move the latest generation"
        );
    }

    /// The acknowledgement is emulator bookkeeping, so a held pane (whose
    /// child has ended) still applies it.
    #[test]
    fn reflow_applied_is_handled_after_the_child_has_ended() {
        let h = exit_harness(PaneExitPolicy::Hold);
        let reflowed = reflowed_snapshot(&h);
        let latest = reflowed.reflow_latest;

        h.child_exit_tx.send(ChildExitStatus::Exited(0)).unwrap();
        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Held(ChildInput::Never))
        );

        h.input_tx.send(InputEvent::ReflowApplied(latest)).unwrap();
        wait_for_snapshot(&h, |snap| snap.reflow_log.is_none());
    }

    /// A held pane drains the child's output, shows the status line in the
    /// published snapshot, signals `Held`, drops input meant for the child
    /// (nothing reaches the PTY, the status line included), keeps applying
    /// resizes, and ends only when the input channel closes.
    #[test]
    fn held_pane_shows_the_status_line_and_keeps_serving_input() {
        let h = exit_harness(PaneExitPolicy::Hold);
        h.pty_read_tx.send(pty_read("hello")).unwrap();
        h.child_exit_tx.send(ChildExitStatus::Exited(3)).unwrap();

        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Held(ChildInput::Never))
        );
        let text = visible_text(&h.arc_swap.load());
        assert!(text.contains("hello"), "the final output stays: {text}");
        assert!(
            text.contains("[processexitedwithstatus3]"),
            "the status line is shown: {text}"
        );

        // Input meant for the child is dropped; the resize behind it is not.
        h.input_tx.send(InputEvent::Key(b"x".to_vec())).unwrap();
        h.input_tx
            .send(InputEvent::Reply(GuiReply::WindowState(
                WindowStateReport::Normal,
            )))
            .unwrap();
        h.input_tx.send(InputEvent::FocusChange(true)).unwrap();
        h.input_tx.send(resize(100)).unwrap();
        loop {
            match h.write_rx.recv_timeout(EXIT_WAIT) {
                Ok(PtyWrite::Resize(size)) => {
                    assert_eq!(size.width, 100);
                    break;
                }
                Ok(PtyWrite::ApplyPendingResize) => {}
                other => panic!("a held pane must write nothing but the resize: {other:?}"),
            }
        }

        // No second death signal, and the thread ends with the input channel.
        assert!(h.pty_dead_rx.try_recv().is_err());
        drop(h.input_tx);
        loop {
            match h.write_rx.recv_timeout(EXIT_WAIT) {
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    panic!("the held pane's thread must end when the input channel closes")
                }
                Ok(_) => {}
            }
        }
    }

    /// When the read channel closes before the child-exit message, the held
    /// pane waits for the status instead of reporting it unknown.
    #[test]
    fn held_pane_waits_for_the_status_when_the_read_channel_closes_first() {
        // Which branch this reaches is decided by timing: the 100 ms sleep
        // makes the read-closed-first branch the likely one, but the thread
        // may see the status first. The assertion holds on either branch (the
        // line carries the real status, never "unknown"), so this pins the
        // observable result and cannot flake.
        let h = exit_harness(PaneExitPolicy::Hold);
        h.pty_read_tx.send(pty_read("bye")).unwrap();
        drop(h.pty_read_tx);
        std::thread::sleep(std::time::Duration::from_millis(100));
        h.child_exit_tx.send(ChildExitStatus::Exited(9)).unwrap();

        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Held(ChildInput::Never))
        );
        let text = visible_text(&h.arc_swap.load());
        assert!(text.contains("bye"), "{text}");
        assert!(text.contains("[processexitedwithstatus9]"), "{text}");
    }

    /// With no status arriving, the held pane falls back to the unknown line
    /// after its bounded wait.
    #[test]
    fn held_pane_without_a_status_shows_the_unknown_line() {
        let h = exit_harness(PaneExitPolicy::Hold);
        drop(h.pty_read_tx);

        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Held(ChildInput::Never))
        );
        let text = visible_text(&h.arc_swap.load());
        assert!(text.contains("[processexited]"), "{text}");
        // Keeps the sender alive until here so the wait really timed out.
        drop(h.child_exit_tx);
    }

    /// The status line is readable and dim whatever the program left behind:
    /// reverse video, colour, concealed text, DEC special graphics designated
    /// and shifted out, and a control sequence cut off in the middle.
    #[test]
    fn held_line_is_plain_dim_ascii_after_a_program_leaves_a_messy_state() {
        use freminal_common::buffer_states::cursor::StateColors;
        use freminal_common::buffer_states::fonts::{
            BlinkState, FontDecorationFlags, FontDecorations, FontWeight,
        };
        use freminal_common::buffer_states::tchar::TChar;

        let h = exit_harness(PaneExitPolicy::Hold);
        // Reverse, red, concealed, DEC special graphics in G0 and G1 with G1
        // shifted out (so letters would become line-drawing glyphs), a glyph,
        // then the start of a CSI sequence that is never finished.
        h.pty_read_tx
            .send(pty_read("\x1b[7m\x1b[31m\x1b[8m\x1b(0\x1b)0\x0eqq\x1b[3"))
            .unwrap();
        h.child_exit_tx.send(ChildExitStatus::Exited(3)).unwrap();
        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Held(ChildInput::Never))
        );

        let snap = h.arc_swap.load();
        let text = visible_text(&snap);
        assert!(
            text.ends_with("[processexitedwithstatus3]"),
            "the line reads as plain ASCII: {text}"
        );

        let ascii = |c: &TChar, want: u8| matches!(c, TChar::Ascii(b) if *b == want);
        let start = snap
            .visible_chars
            .iter()
            .position(|c| ascii(c, b'['))
            .expect("the status line is on screen");
        let end = snap
            .visible_chars
            .iter()
            .position(|c| ascii(c, b']'))
            .expect("the status line is on screen");

        let mut dim = FontDecorationFlags::empty();
        dim.insert(FontDecorations::Faint);
        for index in start..=end {
            let tag = snap
                .visible_tags
                .iter()
                .find(|t| t.start <= index && index < t.end)
                .expect("every cell has a tag");
            assert_eq!(tag.colors, StateColors::default(), "cell {index}");
            assert_eq!(
                tag.attributes.font_weight(),
                FontWeight::Normal,
                "cell {index}"
            );
            assert_eq!(tag.attributes.decorations(), dim, "cell {index}: only dim");
            assert_eq!(tag.attributes.blink(), BlinkState::None, "cell {index}");
        }
    }

    /// A signal death is shown with the signal's name.
    #[cfg(unix)]
    #[test]
    fn held_pane_names_the_signal() {
        let h = exit_harness(PaneExitPolicy::Hold);
        h.child_exit_tx
            .send(ChildExitStatus::Signalled(15))
            .unwrap();

        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Held(ChildInput::Never))
        );
        let text = visible_text(&h.arc_swap.load());
        assert!(text.contains("[processexitedwithsignalSIGTERM]"), "{text}");
    }

    /// Wait for the harness's thread to end, which its PTY write channel shows:
    /// the thread's emulator holds the sender.
    fn assert_thread_ends(write_rx: &Receiver<PtyWrite>) {
        loop {
            match write_rx.recv_timeout(EXIT_WAIT) {
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    panic!("the thread must end when its pane is dropped")
                }
                Ok(_) => {}
            }
        }
    }

    /// A `Close` pane signals `Closed` and adds no status line, and its thread
    /// ends as soon as the pane is dropped.
    #[test]
    fn closing_pane_signals_closed_and_ends_with_the_pane() {
        let h = exit_harness(PaneExitPolicy::Close);
        h.pty_read_tx.send(pty_read("hello")).unwrap();
        h.child_exit_tx.send(ChildExitStatus::Exited(3)).unwrap();

        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Closed(ChildInput::Never))
        );
        let text = visible_text(&h.arc_swap.load());
        assert!(text.contains("hello"), "{text}");
        assert!(!text.contains("processexited"), "{text}");

        drop(h.input_tx);
        assert_thread_ends(&h.write_rx);
        let text = visible_text(&h.arc_swap.load());
        assert!(!text.contains("processexited"), "{text}");
    }

    /// How many times the published screen says that the program ended.
    fn exit_lines(h: &ExitHarness) -> usize {
        visible_text(&h.arc_swap.load())
            .matches("[processexited")
            .count()
    }

    /// Ask for a corpus, which is answered behind everything sent before it,
    /// and then for a snapshot made after that.
    fn settle(h: &ExitHarness) {
        corpus_from(h);
        h.input_tx.send(resize(90)).unwrap();
        wait_for_snapshot(h, |snap| snap.term_width == 90);
    }

    /// A pane shows how its program ended exactly once, however often the user
    /// declines to close it, and whether it was started to be held or not.
    #[test]
    fn a_kept_pane_says_once_how_its_program_ended() {
        for (policy, death) in [
            (PaneExitPolicy::Close, PaneDeath::Closed(ChildInput::Never)),
            (PaneExitPolicy::Hold, PaneDeath::Held(ChildInput::Never)),
        ] {
            let h = exit_harness(policy);
            h.pty_read_tx.send(pty_read("hello")).unwrap();
            h.child_exit_tx.send(ChildExitStatus::Exited(3)).unwrap();
            assert_eq!(h.pty_dead_rx.recv_timeout(EXIT_WAIT), Ok(death));

            for _ in 0..2 {
                h.input_tx.send(InputEvent::KeepEndedPane).unwrap();
            }
            wait_for_visible_text(&h, "hello[processexitedwithstatus3]");
            settle(&h);
            assert_eq!(exit_lines(&h), 1, "{policy:?}");
        }
    }

    /// A status the closed read channel overtook is still shown.
    #[test]
    fn a_kept_pane_shows_a_status_that_came_after_the_output_ended() {
        let h = exit_harness(PaneExitPolicy::Close);
        drop(h.pty_read_tx);
        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Closed(ChildInput::Never))
        );
        h.child_exit_tx.send(ChildExitStatus::Exited(9)).unwrap();

        h.input_tx.send(InputEvent::KeepEndedPane).unwrap();
        let shown = wait_for_snapshot_of(&h.arc_swap, |snap| {
            visible_text(snap).contains("[processexited")
        });
        assert!(visible_text(&shown).contains("[processexitedwithstatus9]"));
    }

    /// Keeping a pane whose program runs changes nothing, and the program's
    /// later end is still reported.
    #[test]
    fn a_running_program_is_not_said_to_have_ended() {
        let h = exit_harness(PaneExitPolicy::Close);
        h.input_tx.send(InputEvent::KeepEndedPane).unwrap();
        settle(&h);
        assert_eq!(exit_lines(&h), 0);

        h.child_exit_tx.send(ChildExitStatus::Exited(0)).unwrap();
        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Closed(ChildInput::Never))
        );
    }

    /// Same, when the read channel closes first. The close does not wait for
    /// the status, which never comes here: a pane that waited for it would not
    /// say that it closes within this test.
    #[test]
    fn closing_pane_signals_closed_when_the_read_channel_closes() {
        let h = exit_harness_over(
            TerminalEmulator::new_headless(None),
            Prequeued::default(),
            PaneExitPolicy::Close,
            freminal_terminal_emulator::recording::empty_recording_swap(),
            ConsumerTiming {
                exit_status_wait: std::time::Duration::from_secs(3600),
                ..ConsumerTiming::PRODUCTION
            },
        );
        drop(h.pty_read_tx);

        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Closed(ChildInput::Never))
        );
        drop(h.child_exit_tx);
        drop(h.input_tx);
    }

    fn report_command() -> WindowCommand {
        WindowCommand::Report(WindowManipulation::ReportTitle)
    }

    fn viewport_command() -> WindowCommand {
        WindowCommand::Viewport(WindowManipulation::SetTitleBarText("t".to_owned()))
    }

    #[test]
    fn admit_counts_each_class_up_to_its_cap_then_drops() {
        for (class, command, cap) in [
            (
                CommandClass::Report,
                report_command(),
                MAX_OUTSTANDING_REPORTS,
            ),
            (
                CommandClass::Viewport,
                viewport_command(),
                MAX_OUTSTANDING_VIEWPORT_COMMANDS,
            ),
        ] {
            let budget = WindowCommandBudget::default();
            for admitted in 1..=cap {
                assert_eq!(budget.admit(&command), CommandAdmission::Admitted);
                assert_eq!(budget.outstanding(class), admitted);
            }
            assert_eq!(budget.admit(&command), CommandAdmission::Dropped);
            assert_eq!(
                budget.outstanding(class),
                cap,
                "a dropped {} command is not counted",
                class.label()
            );
        }
    }

    #[test]
    fn the_two_classes_are_budgeted_independently() {
        let budget = WindowCommandBudget::default();
        for _ in 0..MAX_OUTSTANDING_REPORTS {
            assert_eq!(budget.admit(&report_command()), CommandAdmission::Admitted);
        }
        assert_eq!(budget.admit(&report_command()), CommandAdmission::Dropped);
        assert_eq!(
            budget.admit(&viewport_command()),
            CommandAdmission::Admitted,
            "a full report budget does not refuse viewport commands"
        );
        assert_eq!(budget.outstanding(CommandClass::Viewport), 1);
    }

    #[test]
    fn release_frees_a_slot_of_its_own_class_and_saturates_at_zero() {
        let budget = WindowCommandBudget::default();
        for _ in 0..MAX_OUTSTANDING_VIEWPORT_COMMANDS {
            assert_eq!(
                budget.admit(&viewport_command()),
                CommandAdmission::Admitted
            );
        }
        assert_eq!(budget.admit(&viewport_command()), CommandAdmission::Dropped);

        // Releasing a Report frees nothing in the viewport budget.
        budget.release(&report_command());
        assert_eq!(budget.admit(&viewport_command()), CommandAdmission::Dropped);

        budget.release(&viewport_command());
        assert_eq!(
            budget.admit(&viewport_command()),
            CommandAdmission::Admitted
        );

        let empty = WindowCommandBudget::default();
        empty.release(&report_command());
        empty.release(&viewport_command());
        assert_eq!(
            empty.outstanding(CommandClass::Report),
            0,
            "never underflows"
        );
        assert_eq!(
            empty.outstanding(CommandClass::Viewport),
            0,
            "never underflows"
        );
    }

    fn clipboard_command(content_len: usize) -> WindowCommand {
        WindowCommand::Viewport(WindowManipulation::SetClipboard(
            freminal_common::buffer_states::window_manipulation::Osc52Selection::Clipboard,
            freminal_common::buffer_states::window_manipulation::Osc52Payload::new(vec![
                b'x';
                content_len
            ]),
        ))
    }

    #[test]
    fn payload_bytes_counts_the_variable_length_strings() {
        use freminal_common::buffer_states::osc::OscNotifySource;
        use freminal_common::buffer_states::window_manipulation::NotificationKind;

        assert_eq!(
            payload_bytes(&WindowManipulation::SetClipboard(
                freminal_common::buffer_states::window_manipulation::Osc52Selection::Clipboard,
                freminal_common::buffer_states::window_manipulation::Osc52Payload::new(
                    b"abcd".to_vec()
                )
            )),
            4
        );
        assert_eq!(
            payload_bytes(&WindowManipulation::SetTitleBarText("title".to_owned())),
            5
        );
        for (title, expected) in [(Some("ti".to_owned()), 5), (None, 3)] {
            assert_eq!(
                payload_bytes(&WindowManipulation::Notification {
                    kind: NotificationKind::OscText,
                    source: OscNotifySource::Osc9,
                    title,
                    body: "bod".to_owned(),
                }),
                expected
            );
        }
        assert_eq!(payload_bytes(&WindowManipulation::Bell), 0);
        assert_eq!(payload_bytes(&WindowManipulation::ReportTitle), 0);
        assert_eq!(
            payload_bytes(&WindowManipulation::Osc99CacheIcon {
                key: "k".to_owned(),
                data: vec![0; 10],
            }),
            11
        );
    }

    /// OSC 99 icon priming is Report-class but carries image bytes, so it is
    /// bounded by the byte budget, not only the message cap.
    #[test]
    fn report_payload_bytes_count_against_the_byte_budget() {
        let budget = WindowCommandBudget::default();
        let icon = || {
            WindowCommand::Report(WindowManipulation::Osc99CacheIcon {
                key: "k".to_owned(),
                data: vec![0; 1024 * 1024],
            })
        };
        let admitted = (0..100)
            .filter(|_| budget.admit(&icon()) == CommandAdmission::Admitted)
            .count();
        assert!(admitted <= 16, "admitted {admitted} 1 MiB icons");
        budget.release(&icon());
        assert_eq!(budget.admit(&icon()), CommandAdmission::Admitted);
    }

    fn consent_request(id: u64) -> WindowManipulation {
        use freminal_common::buffer_states::consent::{ConsentId, ConsentProtocol, SessionChoice};
        WindowManipulation::RequestConsent {
            id: ConsentId::new(id),
            protocol: ConsentProtocol::file_receive(["/some/path"]),
            session: SessionChoice::NotOffered,
        }
    }

    #[test]
    fn a_dropped_consent_request_yields_its_id_to_refuse() {
        use freminal_common::buffer_states::consent::ConsentId;
        assert_eq!(
            consent_to_refuse(&WindowCommand::Report(consent_request(42))),
            Some(ConsentId::new(42))
        );
    }

    #[test]
    fn a_dropped_consent_request_is_answered_not_asked_to_its_owner() {
        use freminal_common::buffer_states::consent::{
            ConsentDecision, ConsentProtocol, SessionChoice,
        };
        use freminal_terminal_emulator::terminal_handler::{ProtocolOwner, RequestKey, SessionKey};
        let (mut emulator, _rx) = TerminalEmulator::new_headless(None);
        let refused_owner = ProtocolOwner::FileTransfer(SessionKey::new(1));
        let other_owner = ProtocolOwner::KittyClipboard(RequestKey::new(2));
        let mut ask = |owner| {
            emulator
                .internal
                .handler
                .request_consent(
                    ConsentProtocol::file_send(),
                    SessionChoice::NotOffered,
                    owner,
                )
                .expect("an id")
        };
        let refused = ask(refused_owner);
        let other = ask(other_owner);
        let dropped = AtomicU64::new(0);

        let receipt = refuse_dropped_command(
            &mut emulator,
            &WindowCommand::Report(consent_request(refused.get())),
            &dropped,
        );

        assert_eq!(dropped.load(Ordering::Relaxed), 1);
        assert_eq!(
            receipt,
            Some(ConsentReceipt::NotAsked {
                owner: refused_owner,
                reason: ConsentNotAsked::ReportBudgetFull,
            })
        );
        assert_eq!(
            emulator
                .receive_consent_answer(refused, ConsentAnswer::Decided(ConsentDecision::Allowed)),
            ConsentReceipt::Ignored,
            "the refusal already answered it"
        );
        assert_eq!(
            emulator
                .receive_consent_answer(other, ConsentAnswer::Decided(ConsentDecision::Allowed)),
            ConsentReceipt::Delivered {
                owner: other_owner,
                decision: ConsentDecision::Allowed,
            },
            "another request is untouched"
        );
    }

    #[test]
    fn a_dropped_command_that_is_not_a_request_refuses_nothing() {
        let (mut emulator, _rx) = TerminalEmulator::new_headless(None);
        let dropped = AtomicU64::new(0);

        let receipt = refuse_dropped_command(
            &mut emulator,
            &WindowCommand::Viewport(WindowManipulation::Bell),
            &dropped,
        );

        assert_eq!(receipt, None);
        assert_eq!(dropped.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn the_consumer_delivers_a_decision_to_the_handler() {
        use freminal_common::buffer_states::consent::{
            ConsentDecision, ConsentProtocol, SessionChoice,
        };
        use freminal_terminal_emulator::terminal_handler::{ProtocolOwner, SessionKey};
        let (mut emulator, _rx) = TerminalEmulator::new_headless(None);
        let owner = ProtocolOwner::FileTransfer(SessionKey::new(8));
        let id = emulator
            .internal
            .handler
            .request_consent(
                ConsentProtocol::file_send(),
                SessionChoice::NotOffered,
                owner,
            )
            .expect("an id");

        assert_eq!(
            apply_consent_answer(
                &mut emulator,
                id,
                ConsentAnswer::Decided(ConsentDecision::AllowedForSession)
            ),
            ConsentReceipt::Delivered {
                owner,
                decision: ConsentDecision::AllowedForSession,
            }
        );
        assert_eq!(
            apply_consent_answer(
                &mut emulator,
                id,
                ConsentAnswer::Decided(ConsentDecision::Allowed)
            ),
            ConsentReceipt::Ignored
        );
    }

    #[test]
    fn a_dropped_withdrawal_or_other_command_yields_nothing_to_refuse() {
        use freminal_common::buffer_states::consent::ConsentId;
        assert_eq!(
            consent_to_refuse(&WindowCommand::Report(WindowManipulation::WithdrawConsent(
                ConsentId::new(1)
            ))),
            None
        );
        assert_eq!(
            consent_to_refuse(&WindowCommand::Viewport(WindowManipulation::Bell)),
            None
        );
    }

    #[test]
    fn the_image_refusal_notice_is_a_report_with_no_payload() {
        use freminal_common::buffer_states::window_manipulation::ImageRefusalNotice;
        for notice in [
            ImageRefusalNotice::Blocked,
            ImageRefusalNotice::UserDenied,
            ImageRefusalNotice::TimedOut,
        ] {
            let command = WindowManipulation::KittyFileImagesRefused(notice);
            assert_eq!(payload_bytes(&command), 0);
            assert!(matches!(
                classify_window_command(command),
                WindowCommand::Report(_)
            ));
        }
    }

    #[test]
    fn consent_requests_and_withdrawals_are_reports() {
        use freminal_common::buffer_states::consent::ConsentId;
        assert!(matches!(
            classify_window_command(consent_request(1)),
            WindowCommand::Report(_)
        ));
        assert!(matches!(
            classify_window_command(WindowManipulation::WithdrawConsent(ConsentId::new(1))),
            WindowCommand::Report(_)
        ));
        assert!(matches!(
            classify_window_command(WindowManipulation::Bell),
            WindowCommand::Viewport(_)
        ));
    }

    /// A finished kitty clipboard write of `len` bytes, tagged `id`, as the
    /// PTY thread classifies it.
    fn kitty_write(id: &str, len: usize) -> WindowCommand {
        use freminal_common::buffer_states::kitty_clipboard::{ClipboardLocation, RequestTag};
        use freminal_common::buffer_states::window_manipulation::KittyClipboardWriteData;
        classify_window_command(WindowManipulation::SetClipboardContent {
            tag: RequestTag::sanitise(id.as_bytes()),
            location: ClipboardLocation::Clipboard,
            data: KittyClipboardWriteData::new(
                vec![("application/octet-stream".to_owned(), vec![0; len])],
                Vec::new(),
            ),
        })
    }

    #[test]
    fn a_kitty_clipboard_write_is_a_report_in_a_class_of_its_own() {
        let write = kitty_write("w", 1);
        assert!(matches!(write, WindowCommand::Report(_)));
        assert_eq!(CommandClass::of(&write), CommandClass::KittyClipboardWrite);
        assert_eq!(CommandClass::of(&report_command()), CommandClass::Report);
        assert_eq!(
            CommandClass::of(&viewport_command()),
            CommandClass::Viewport
        );
    }

    #[test]
    fn a_kitty_clipboard_read_is_an_ordinary_report() {
        use freminal_common::buffer_states::kitty_clipboard::ClipboardLocation;
        use freminal_common::buffer_states::window_manipulation::KittyClipboardReadRequest;
        let read = classify_window_command(WindowManipulation::ReadClipboardContent {
            tag: None,
            location: ClipboardLocation::Clipboard,
            request: KittyClipboardReadRequest::List,
        });
        assert!(matches!(read, WindowCommand::Report(_)));
        assert_eq!(CommandClass::of(&read), CommandClass::Report);
        assert_eq!(WindowCommandBudget::counted_bytes(&read), 0);
    }

    #[test]
    fn one_kitty_clipboard_write_is_outstanding_per_pane_and_a_release_makes_room() {
        let budget = WindowCommandBudget::default();
        assert_eq!(MAX_OUTSTANDING_KITTY_CLIPBOARD_WRITES, 1);
        assert_eq!(
            budget.admit(&kitty_write("a", 1)),
            CommandAdmission::Admitted
        );
        assert_eq!(
            budget.admit(&kitty_write("b", 1)),
            CommandAdmission::Dropped
        );
        assert_eq!(budget.outstanding(CommandClass::KittyClipboardWrite), 1);

        // Draining the command does not free the slot; its answer does.
        budget.release(&kitty_write("a", 1));
        assert_eq!(budget.outstanding(CommandClass::KittyClipboardWrite), 1);
        budget.release_kitty_write_answer();
        assert_eq!(budget.outstanding(CommandClass::KittyClipboardWrite), 0);
        assert_eq!(
            budget.admit(&kitty_write("b", 1)),
            CommandAdmission::Admitted
        );
    }

    fn write_answer(status: KittyClipboardStatus) -> GuiReply {
        GuiReply::KittyClipboardWrite { tag: None, status }
    }

    #[test]
    fn while_a_write_answer_is_unconsumed_a_second_write_is_refused_ebusy() {
        let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
        let budget = WindowCommandBudget::default();
        let dropped = AtomicU64::new(0);
        assert_eq!(
            budget.admit(&kitty_write("a", 1)),
            CommandAdmission::Admitted
        );
        // The GUI drains the command: still no room.
        budget.release(&kitty_write("a", 1));

        let second = kitty_write("b", 1);
        assert_eq!(budget.admit(&second), CommandAdmission::Dropped);
        let _ = refuse_dropped_command(&mut emulator, &second, &dropped);
        let mut written = Vec::new();
        while let Ok(freminal_common::pty_write::PtyWrite::Write(bytes)) = write_rx.try_recv() {
            written.extend_from_slice(&bytes);
        }
        assert_eq!(
            written,
            b"\x1b]5522;type=write:status=EBUSY:id=b\x1b\\".to_vec()
        );
        // Refusing took and released nothing.
        assert_eq!(budget.outstanding(CommandClass::KittyClipboardWrite), 1);
    }

    #[test]
    fn a_new_write_is_admitted_once_the_pty_side_consumes_the_answer() {
        let (mut emulator, _write_rx) = TerminalEmulator::new_headless(None);
        let budget = WindowCommandBudget::default();
        assert_eq!(
            budget.admit(&kitty_write("a", 1)),
            CommandAdmission::Admitted
        );
        deliver_gui_reply(
            &mut emulator,
            &budget,
            &write_answer(KittyClipboardStatus::Done),
        );
        assert_eq!(budget.outstanding(CommandClass::KittyClipboardWrite), 0);
        assert_eq!(
            budget.admit(&kitty_write("b", 1)),
            CommandAdmission::Admitted
        );
    }

    #[test]
    fn every_kind_of_answer_to_an_admitted_write_frees_the_slot_exactly_once() {
        for status in [
            KittyClipboardStatus::Done,
            KittyClipboardStatus::Efbig,
            KittyClipboardStatus::Eperm,
            KittyClipboardStatus::Enosys,
            KittyClipboardStatus::Eio,
            KittyClipboardStatus::Ebusy,
            KittyClipboardStatus::Einval,
        ] {
            let (mut emulator, _write_rx) = TerminalEmulator::new_headless(None);
            let budget = WindowCommandBudget::default();
            assert_eq!(
                budget.admit(&kitty_write("a", 1)),
                CommandAdmission::Admitted
            );
            deliver_gui_reply(&mut emulator, &budget, &write_answer(status));
            assert_eq!(
                budget.outstanding(CommandClass::KittyClipboardWrite),
                0,
                "{status:?} leaked the slot"
            );
            // A second, unmatched answer cannot take it below zero or let a
            // later write past the cap.
            deliver_gui_reply(&mut emulator, &budget, &write_answer(status));
            assert_eq!(budget.outstanding(CommandClass::KittyClipboardWrite), 0);
        }
    }

    #[test]
    fn an_answer_that_is_not_a_write_answer_leaves_the_slot_alone() {
        let (mut emulator, _write_rx) = TerminalEmulator::new_headless(None);
        let budget = WindowCommandBudget::default();
        assert_eq!(
            budget.admit(&kitty_write("a", 1)),
            CommandAdmission::Admitted
        );
        deliver_gui_reply(
            &mut emulator,
            &budget,
            &GuiReply::WindowState(WindowStateReport::Normal),
        );
        assert_eq!(budget.outstanding(CommandClass::KittyClipboardWrite), 1);
    }

    #[test]
    fn a_kitty_clipboard_write_neither_uses_nor_waits_on_the_other_budgets() {
        let budget = WindowCommandBudget::default();
        // A write over the whole viewport byte budget still gets in...
        let huge = MAX_OUTSTANDING_VIEWPORT_BYTES + 1;
        assert_eq!(
            budget.admit(&kitty_write("a", huge)),
            CommandAdmission::Admitted
        );
        assert_eq!(budget.outstanding_bytes(), 0, "its data is not charged");
        assert_eq!(budget.outstanding(CommandClass::Report), 0);
        assert_eq!(budget.outstanding(CommandClass::Viewport), 0);

        // ...it does not make room for the others when it is full...
        assert_eq!(
            budget.admit(&kitty_write("b", 1)),
            CommandAdmission::Dropped
        );
        assert_eq!(budget.admit(&report_command()), CommandAdmission::Admitted);
        assert_eq!(
            budget.admit(&viewport_command()),
            CommandAdmission::Admitted
        );

        // ...and a full Report or Viewport class does not refuse it.
        let other = WindowCommandBudget::default();
        other
            .reports
            .store(MAX_OUTSTANDING_REPORTS, Ordering::Relaxed);
        other
            .viewport
            .store(MAX_OUTSTANDING_VIEWPORT_COMMANDS, Ordering::Relaxed);
        other
            .viewport_bytes
            .store(MAX_OUTSTANDING_VIEWPORT_BYTES, Ordering::Relaxed);
        assert_eq!(
            other.admit(&kitty_write("c", 1)),
            CommandAdmission::Admitted
        );
    }

    #[test]
    fn a_dropped_kitty_clipboard_write_is_answered_ebusy_with_its_id() {
        let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
        let dropped = AtomicU64::new(0);

        let receipt = refuse_dropped_command(&mut emulator, &kitty_write("busy1", 1), &dropped);

        assert_eq!(receipt, None);
        assert_eq!(dropped.load(Ordering::Relaxed), 1);
        let mut written = Vec::new();
        while let Ok(freminal_common::pty_write::PtyWrite::Write(bytes)) = write_rx.try_recv() {
            written.extend_from_slice(&bytes);
        }
        assert_eq!(
            written,
            b"\x1b]5522;type=write:status=EBUSY:id=busy1\x1b\\".to_vec()
        );
    }

    #[test]
    fn a_dropped_report_that_is_not_a_write_sends_no_reply() {
        let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
        let dropped = AtomicU64::new(0);
        let _ = refuse_dropped_command(&mut emulator, &report_command(), &dropped);
        assert!(write_rx.try_recv().is_err());
    }

    #[test]
    fn a_consent_request_counts_its_path_and_name_bytes() {
        use freminal_common::buffer_states::consent::{
            ClipboardLocation, ClipboardOperation, ConsentId, ConsentProtocol, SessionChoice,
        };
        assert_eq!(payload_bytes(&consent_request(1)), "/some/path".len());
        let named = WindowManipulation::RequestConsent {
            id: ConsentId::new(2),
            protocol: ConsentProtocol::clipboard(
                ClipboardOperation::Write,
                ClipboardLocation::Clipboard,
                Some("tool"),
            ),
            session: SessionChoice::Offered,
        };
        assert_eq!(payload_bytes(&named), 4);
        assert_eq!(
            payload_bytes(&WindowManipulation::WithdrawConsent(ConsentId::new(2))),
            0
        );
    }

    #[test]
    fn consent_requests_are_refused_over_the_report_cap_and_a_release_makes_room() {
        let budget = WindowCommandBudget::default();
        for id in 0..MAX_OUTSTANDING_REPORTS {
            let id = u64::try_from(id).unwrap_or(0);
            assert_eq!(
                budget.admit(&WindowCommand::Report(consent_request(id))),
                CommandAdmission::Admitted
            );
        }

        assert_eq!(
            budget.admit(&WindowCommand::Report(consent_request(9999))),
            CommandAdmission::Dropped,
            "one over the cap"
        );
        // A withdrawal is admitted the same way, so it is refused at the cap too.
        assert_eq!(
            budget.admit(&WindowCommand::Report(WindowManipulation::WithdrawConsent(
                freminal_common::buffer_states::consent::ConsentId::new(1)
            ))),
            CommandAdmission::Dropped
        );

        budget.release(&WindowCommand::Report(consent_request(0)));
        assert_eq!(
            budget.admit(&WindowCommand::Report(consent_request(9999))),
            CommandAdmission::Admitted
        );
    }

    #[test]
    fn the_refusal_notice_is_admitted_over_the_report_cap_and_released_symmetrically() {
        use freminal_common::buffer_states::window_manipulation::ImageRefusalNotice;
        let budget = WindowCommandBudget::default();
        let mut admitted = AdmittedConsents::default();
        for id in 0..MAX_OUTSTANDING_REPORTS {
            let id = u64::try_from(id).unwrap_or(0);
            assert_eq!(
                admit_window_command(
                    &budget,
                    &mut admitted,
                    &WindowCommand::Report(consent_request(id))
                ),
                CommandAdmission::Admitted
            );
        }
        let other = WindowCommand::Report(consent_request(9999));
        assert_eq!(
            admit_window_command(&budget, &mut admitted, &other),
            CommandAdmission::Dropped,
            "any other Report is still dropped at the cap"
        );

        let notice = WindowCommand::Report(WindowManipulation::KittyFileImagesRefused(
            ImageRefusalNotice::Blocked,
        ));
        assert_eq!(
            admit_window_command(&budget, &mut admitted, &notice),
            CommandAdmission::Admitted,
            "the once-per-pane notice cannot be dropped by a full budget"
        );
        assert_eq!(
            budget.outstanding(CommandClass::Report),
            MAX_OUTSTANDING_REPORTS + 1
        );
        budget.release(&notice);
        assert_eq!(
            budget.outstanding(CommandClass::Report),
            MAX_OUTSTANDING_REPORTS,
            "the GUI's release of the drained notice balances its admission"
        );
    }

    fn withdrawal(id: u64) -> WindowCommand {
        WindowCommand::Report(WindowManipulation::WithdrawConsent(
            freminal_common::buffer_states::consent::ConsentId::new(id),
        ))
    }

    /// Admit request `id`, then fill the Report cap with other reports.
    fn budget_full_with_one_admitted_request(id: u64) -> (WindowCommandBudget, AdmittedConsents) {
        let budget = WindowCommandBudget::default();
        let mut admitted = AdmittedConsents::default();
        assert_eq!(
            admit_window_command(
                &budget,
                &mut admitted,
                &WindowCommand::Report(consent_request(id))
            ),
            CommandAdmission::Admitted
        );
        while budget.outstanding(CommandClass::Report) < MAX_OUTSTANDING_REPORTS {
            assert_eq!(
                admit_window_command(&budget, &mut admitted, &report_command()),
                CommandAdmission::Admitted
            );
        }
        (budget, admitted)
    }

    #[test]
    fn a_withdrawal_of_an_admitted_request_is_admitted_at_a_full_report_cap() {
        let (budget, mut admitted) = budget_full_with_one_admitted_request(1);
        assert_eq!(
            admit_window_command(&budget, &mut admitted, &report_command()),
            CommandAdmission::Dropped,
            "setup: the cap is full"
        );

        assert_eq!(
            admit_window_command(&budget, &mut admitted, &withdrawal(1)),
            CommandAdmission::Admitted
        );
        assert_eq!(
            budget.outstanding(CommandClass::Report),
            MAX_OUTSTANDING_REPORTS + 1,
            "counted, so the GUI's release stays symmetric"
        );
        assert_eq!(admitted.len(), 0);
    }

    #[test]
    fn a_withdrawal_of_an_id_never_admitted_is_counted_and_dropped_at_the_cap() {
        let (budget, mut admitted) = budget_full_with_one_admitted_request(1);
        assert_eq!(
            admit_window_command(&budget, &mut admitted, &withdrawal(77)),
            CommandAdmission::Dropped
        );

        // A request dropped over the cap was never admitted, so neither is
        // its withdrawal.
        assert_eq!(
            admit_window_command(
                &budget,
                &mut admitted,
                &WindowCommand::Report(consent_request(9999))
            ),
            CommandAdmission::Dropped
        );
        assert_eq!(
            admit_window_command(&budget, &mut admitted, &withdrawal(9999)),
            CommandAdmission::Dropped
        );
        assert_eq!(
            budget.outstanding(CommandClass::Report),
            MAX_OUTSTANDING_REPORTS
        );

        // Below the cap it is admitted through the normal, counted path.
        let roomy = WindowCommandBudget::default();
        let mut none = AdmittedConsents::default();
        assert_eq!(
            admit_window_command(&roomy, &mut none, &withdrawal(5)),
            CommandAdmission::Admitted
        );
        assert_eq!(roomy.outstanding(CommandClass::Report), 1);
    }

    #[test]
    fn a_flood_of_withdrawals_admits_at_most_one_per_admitted_request() {
        let (budget, mut admitted) = budget_full_with_one_admitted_request(1);

        let mut let_through = 0;
        for _ in 0..200 {
            if admit_window_command(&budget, &mut admitted, &withdrawal(1))
                == CommandAdmission::Admitted
            {
                let_through += 1;
            }
        }
        for id in 1000..1200 {
            if admit_window_command(&budget, &mut admitted, &withdrawal(id))
                == CommandAdmission::Admitted
            {
                let_through += 1;
            }
        }

        assert_eq!(let_through, 1);
        assert_eq!(
            budget.outstanding(CommandClass::Report),
            MAX_OUTSTANDING_REPORTS + 1
        );
    }

    /// Ask the emulator for consent and return the id and the command it
    /// queued.
    fn emulator_consent_request(
        emulator: &mut TerminalEmulator,
    ) -> (
        freminal_common::buffer_states::consent::ConsentId,
        WindowManipulation,
    ) {
        use freminal_common::buffer_states::consent::{ConsentProtocol, SessionChoice};
        use freminal_terminal_emulator::terminal_handler::{ProtocolOwner, SessionKey};
        let id = emulator
            .internal
            .handler
            .request_consent(
                ConsentProtocol::file_send(),
                SessionChoice::NotOffered,
                ProtocolOwner::FileTransfer(SessionKey::new(1)),
            )
            .expect("a request is accepted");
        let mut commands = emulator.internal.handler.take_window_commands();
        assert_eq!(commands.len(), 1);
        (id, commands.remove(0))
    }

    #[test]
    fn forwarding_sends_the_withdrawal_of_an_admitted_request_at_a_full_cap() {
        let (mut emulator, _rx) = TerminalEmulator::new_headless(None);
        let (id, request) = emulator_consent_request(&mut emulator);
        let (tx, rx) = crossbeam_channel::unbounded();
        let (dropped_reports, dropped_viewport) = (AtomicU64::new(0), AtomicU64::new(0));
        let budget = WindowCommandBudget::default();
        let mut admitted = AdmittedConsents::default();
        let _receipt = forward_window_command(
            &mut emulator,
            &budget,
            &mut admitted,
            request,
            &tx,
            &dropped_reports,
            &dropped_viewport,
        );
        while budget.outstanding(CommandClass::Report) < MAX_OUTSTANDING_REPORTS {
            assert_eq!(budget.admit(&report_command()), CommandAdmission::Admitted);
        }
        let _ = rx.try_iter().count();

        let _receipt = forward_window_command(
            &mut emulator,
            &budget,
            &mut admitted,
            WindowManipulation::WithdrawConsent(id),
            &tx,
            &dropped_reports,
            &dropped_viewport,
        );

        let sent: Vec<WindowCommand> = rx.try_iter().collect();
        assert!(
            matches!(
                sent.as_slice(),
                [WindowCommand::Report(WindowManipulation::WithdrawConsent(sent_id))]
                    if *sent_id == id
            ),
            "the withdrawal reaches the GUI past the full cap"
        );
        assert_eq!(dropped_reports.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn turning_file_transfer_off_forwards_the_withdrawal_of_a_waiting_prompt() {
        use freminal_common::host_capabilities::{FileTransferPolicy, HostCapabilities};
        let (mut emulator, _rx) = TerminalEmulator::new_headless(None);
        emulator
            .internal
            .handler
            .set_host_capabilities(HostCapabilities {
                file_transfer: FileTransferPolicy::Ask,
                ..HostCapabilities::default()
            });
        let (tx, rx) = crossbeam_channel::unbounded();
        let (dropped_reports, dropped_viewport) = (AtomicU64::new(0), AtomicU64::new(0));
        let budget = WindowCommandBudget::default();
        let mut admitted = AdmittedConsents::default();
        emulator.handle_incoming_data(b"\x1b]5113;ac=send;id=s1\x1b\\");
        let drained = forward_queued_window_commands(
            &mut emulator,
            &budget,
            &mut admitted,
            &tx,
            &dropped_reports,
            &dropped_viewport,
        );
        assert_eq!(drained, DrainedOutput::Produced);
        let sent: Vec<WindowCommand> = rx.try_iter().collect();
        let [WindowCommand::Report(WindowManipulation::RequestConsent { id, .. })] =
            sent.as_slice()
        else {
            panic!("the prompt was forwarded: {sent:?}");
        };

        // What the consumer does for `InputEvent::HostCapabilitiesChange`,
        // then what `post_event` does after every event.
        emulator
            .internal
            .handler
            .set_host_capabilities(HostCapabilities {
                file_transfer: FileTransferPolicy::Refused,
                ..HostCapabilities::default()
            });
        let work = pump_and_forward_window_commands(
            &mut emulator,
            &budget,
            &mut admitted,
            &tx,
            &dropped_reports,
            &dropped_viewport,
        );

        assert_eq!(work.drained, DrainedOutput::Produced);
        assert_eq!(
            repaint_after_pump(RepaintRequest::NotRequested, work),
            RepaintRequest::Requested,
            "a policy change that takes a prompt down wakes the GUI to show it"
        );
        let sent: Vec<WindowCommand> = rx.try_iter().collect();
        assert!(
            matches!(
                sent.as_slice(),
                [WindowCommand::Report(WindowManipulation::WithdrawConsent(sent_id))]
                    if sent_id == id
            ),
            "the GUI is told to take the prompt down: {sent:?}"
        );
    }

    #[test]
    fn a_paced_retry_that_queued_a_window_command_asks_for_it_to_be_published() {
        let (mut emulator, _rx) = TerminalEmulator::new_headless(None);
        let (id, _request) = emulator_consent_request(&mut emulator);

        let (_, quiet) = run_paced_retry(&mut emulator);
        assert_eq!(quiet, PacedRetryOutcome::RepliesOnly);

        emulator.internal.handler.withdraw_consent(id);
        let (_, outcome) = run_paced_retry(&mut emulator);
        assert_eq!(outcome, PacedRetryOutcome::WindowCommandsQueued);
        assert!(
            matches!(
                emulator.internal.window_commands.as_slice(),
                [WindowManipulation::WithdrawConsent(_)]
            ),
            "the command is waiting for the consumer, not on the handler"
        );
    }

    #[test]
    fn forwarding_answers_a_dropped_request_not_asked_and_sends_nothing() {
        use freminal_common::buffer_states::consent::ConsentDecision;
        use freminal_terminal_emulator::terminal_handler::{ProtocolOwner, SessionKey};
        let (mut emulator, _rx) = TerminalEmulator::new_headless(None);
        let (id, request) = emulator_consent_request(&mut emulator);
        let (tx, rx) = crossbeam_channel::unbounded();
        let (dropped_reports, dropped_viewport) = (AtomicU64::new(0), AtomicU64::new(0));
        let budget = WindowCommandBudget::default();
        while budget.outstanding(CommandClass::Report) < MAX_OUTSTANDING_REPORTS {
            assert_eq!(budget.admit(&report_command()), CommandAdmission::Admitted);
        }
        let mut admitted = AdmittedConsents::default();

        let receipt = forward_window_command(
            &mut emulator,
            &budget,
            &mut admitted,
            request,
            &tx,
            &dropped_reports,
            &dropped_viewport,
        );

        assert_eq!(rx.try_iter().count(), 0, "nothing was sent");
        assert_eq!(dropped_reports.load(Ordering::Relaxed), 1);
        assert_eq!(admitted.len(), 0, "a dropped request is not recorded");
        assert_eq!(
            receipt,
            Some(ConsentReceipt::NotAsked {
                owner: ProtocolOwner::FileTransfer(SessionKey::new(1)),
                reason: ConsentNotAsked::ReportBudgetFull,
            }),
            "the owner hears that nobody was asked, not that the user denied"
        );
        assert_eq!(
            emulator.receive_consent_answer(id, ConsentAnswer::Decided(ConsentDecision::Allowed)),
            ConsentReceipt::Ignored,
            "the owner was already answered"
        );
    }

    #[test]
    fn a_withdrawal_after_the_decision_arrived_takes_the_capped_path() {
        let (budget, mut admitted) = budget_full_with_one_admitted_request(1);
        admitted.forget(freminal_common::buffer_states::consent::ConsentId::new(1));

        assert_eq!(
            admit_window_command(&budget, &mut admitted, &withdrawal(1)),
            CommandAdmission::Dropped
        );
    }

    #[test]
    fn releasing_a_bypassing_withdrawal_leaves_no_leak_or_under_count() {
        let (budget, mut admitted) = budget_full_with_one_admitted_request(1);
        let withdraw = withdrawal(1);
        assert_eq!(
            admit_window_command(&budget, &mut admitted, &withdraw),
            CommandAdmission::Admitted
        );

        budget.release(&withdraw);

        assert_eq!(
            budget.outstanding(CommandClass::Report),
            MAX_OUTSTANDING_REPORTS
        );
        assert_eq!(budget.outstanding_bytes(), "/some/path".len());
        budget.release(&WindowCommand::Report(consent_request(1)));
        assert_eq!(budget.outstanding_bytes(), 0);
    }

    #[test]
    fn viewport_bytes_are_capped_and_release_restores_the_budget() {
        const MIB: usize = 1024 * 1024;
        let budget = WindowCommandBudget::default();

        let admitted = (0..100)
            .filter(|_| budget.admit(&clipboard_command(MIB)) == CommandAdmission::Admitted)
            .count();
        assert_eq!(admitted, MAX_OUTSTANDING_VIEWPORT_BYTES / MIB);
        assert_eq!(budget.outstanding_bytes(), MAX_OUTSTANDING_VIEWPORT_BYTES);
        assert_eq!(budget.outstanding(CommandClass::Viewport), admitted);

        // Small commands that would not fit are refused too ...
        assert_eq!(
            budget.admit(&clipboard_command(1)),
            CommandAdmission::Dropped
        );
        // ... but a command with no payload is not.
        assert_eq!(
            budget.admit(&WindowCommand::Viewport(WindowManipulation::Bell)),
            CommandAdmission::Admitted
        );

        for _ in 0..admitted {
            budget.release(&clipboard_command(MIB));
        }
        assert_eq!(budget.outstanding_bytes(), 0);
        assert_eq!(
            budget.admit(&clipboard_command(MIB)),
            CommandAdmission::Admitted,
            "released bytes are reusable"
        );
    }

    #[test]
    fn an_oversized_command_is_admitted_only_into_an_empty_byte_budget() {
        let big = clipboard_command(MAX_OUTSTANDING_VIEWPORT_BYTES + 1);

        let budget = WindowCommandBudget::default();
        assert_eq!(budget.admit(&big), CommandAdmission::Admitted);
        assert_eq!(
            budget.admit(&clipboard_command(1)),
            CommandAdmission::Dropped
        );
        assert_eq!(budget.admit(&big), CommandAdmission::Dropped);
        budget.release(&big);
        assert_eq!(budget.outstanding_bytes(), 0);

        let busy = WindowCommandBudget::default();
        assert_eq!(
            busy.admit(&clipboard_command(1)),
            CommandAdmission::Admitted
        );
        assert_eq!(
            busy.admit(&big),
            CommandAdmission::Dropped,
            "an oversized command is refused while any bytes are in flight"
        );
    }

    #[test]
    fn byte_release_saturates_at_zero_and_ignores_reports() {
        let budget = WindowCommandBudget::default();
        budget.release(&clipboard_command(100));
        assert_eq!(budget.outstanding_bytes(), 0, "never underflows");

        assert_eq!(
            budget.admit(&clipboard_command(10)),
            CommandAdmission::Admitted
        );
        budget.release(&report_command());
        assert_eq!(budget.outstanding_bytes(), 10, "a Report holds no bytes");
    }

    #[test]
    fn a_cloned_budget_shares_its_counters() {
        let budget = WindowCommandBudget::default();
        let shared = budget.clone();
        assert_eq!(
            budget.admit(&viewport_command()),
            CommandAdmission::Admitted
        );
        assert_eq!(shared.outstanding(CommandClass::Viewport), 1);
        shared.release(&viewport_command());
        assert_eq!(budget.outstanding(CommandClass::Viewport), 0);
    }

    /// Feed `bytes` to a headless consumer thread whose GUI never drains
    /// `window_cmd_rx`, then return how many Report and Viewport commands were
    /// queued, plus the budget the thread counted them in.
    fn flood_undrained_consumer(mut bytes: Vec<u8>) -> (usize, usize, WindowCommandBudget) {
        let (terminal, write_rx) = TerminalEmulator::new_headless(None);
        let (pty_read_tx, pty_read_rx) = unbounded::<PtyRead>();
        let (input_tx, input_rx) = unbounded::<InputEvent>();
        let (window_cmd_tx, window_cmd_rx) = unbounded::<WindowCommand>();
        let (clipboard_tx, _clipboard_rx) = crossbeam_channel::bounded::<String>(1);
        let (search_buffer_tx, _search_buffer_rx) = search_reply_channel();
        let (pty_dead_tx, _pty_dead_rx) = crossbeam_channel::bounded::<PaneDeath>(1);
        let (command_event_tx, _command_event_rx) = unbounded::<CommandFinishedEvent>();
        let budget = WindowCommandBudget::default();

        spawn_pty_consumer_thread(
            terminal,
            pty_read_rx,
            input_rx,
            window_cmd_tx,
            clipboard_tx,
            search_buffer_tx,
            None,
            Arc::new(ArcSwap::from_pointee(TerminalSnapshot::empty())),
            Arc::new(OnceLock::new()),
            pty_dead_tx,
            freminal_terminal_emulator::recording::empty_recording_swap(),
            7,
            PaneExitPolicy::Close,
            command_event_tx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
            budget.clone(),
            PaneVisibilityHandle::default(),
            ConsumerTiming::PRODUCTION,
        );

        // DA1 is answered on the PTY thread itself, after everything above in
        // the same FIFO, so its reply proves the flood was fully processed.
        bytes.extend_from_slice(b"\x1b[c");
        let read_amount = bytes.len();
        pty_read_tx
            .send(PtyRead {
                buf: bytes,
                read_amount,
            })
            .unwrap();
        let reply = write_rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("DA1 reply once the flood was processed");
        assert!(matches!(reply, PtyWrite::Write(_)));

        // Closing the input channel ends the consumer thread, which drops its
        // `window_cmd_tx`: the receiver then disconnects only after every
        // `post_event` has run, so the drain below sees the whole stream.
        drop(input_tx);
        let mut reports = 0;
        let mut viewport = 0;
        loop {
            match window_cmd_rx.recv_timeout(std::time::Duration::from_secs(30)) {
                Ok(WindowCommand::Report(_)) => reports += 1,
                Ok(WindowCommand::Viewport(_)) => viewport += 1,
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    panic!("consumer thread did not exit after the input channel closed")
                }
            }
        }
        drop(pty_read_tx);
        (reports, viewport, budget)
    }

    /// With no GUI draining `window_cmd_rx`, a flood of report requests leaves
    /// exactly `MAX_OUTSTANDING_REPORTS` Report commands queued.
    /// A few Viewport commands in the same stream are all admitted.
    #[test]
    fn consumer_thread_caps_outstanding_reports_while_the_gui_is_not_draining() {
        const FLOOD: usize = 1000;
        const VIEWPORT: usize = 5;

        // `CSI 14 ; 2 t` is a Report (the GUI answers the window size);
        // `CSI 22 ; 0 t` (title stack push) is Viewport.
        let mut bytes = b"\x1b[14;2t".repeat(FLOOD);
        bytes.extend(b"\x1b[22;0t".repeat(VIEWPORT));
        let (reports, viewport, budget) = flood_undrained_consumer(bytes);

        assert_eq!(reports, MAX_OUTSTANDING_REPORTS);
        assert_eq!(viewport, VIEWPORT, "viewport commands below the cap pass");
        assert_eq!(
            budget.outstanding(CommandClass::Report),
            MAX_OUTSTANDING_REPORTS
        );
        assert_eq!(budget.outstanding(CommandClass::Viewport), VIEWPORT);
    }

    /// With no GUI draining `window_cmd_rx`, a flood of OSC 52 clipboard writes
    /// (Viewport class, large payloads) leaves exactly
    /// `MAX_OUTSTANDING_VIEWPORT_COMMANDS` Viewport commands queued.
    #[test]
    fn consumer_thread_caps_outstanding_viewport_commands_while_the_gui_is_not_draining() {
        const FLOOD: usize = 5000;

        // `aGk=` is base64 for "hi".
        let bytes = b"\x1b]52;c;aGk=\x07".repeat(FLOOD);
        let (reports, viewport, budget) = flood_undrained_consumer(bytes);

        assert_eq!(reports, 0);
        assert_eq!(viewport, MAX_OUTSTANDING_VIEWPORT_COMMANDS);
        assert_eq!(
            budget.outstanding(CommandClass::Viewport),
            MAX_OUTSTANDING_VIEWPORT_COMMANDS
        );
    }

    #[test]
    fn term_program_follows_the_config_toggle() {
        let mut cfg = ShellIntegrationConfig::default();
        assert_eq!(
            term_program_from_config(&cfg),
            TermProgramEnv::Advertise,
            "the default config advertises freminal"
        );
        cfg.set_term_program = false;
        assert_eq!(term_program_from_config(&cfg), TermProgramEnv::Omit);
    }

    #[test]
    fn sudo_terminfo_follows_the_config_toggle() {
        let mut cfg = ShellIntegrationConfig::default();
        assert_eq!(
            sudo_terminfo_from_config(&cfg),
            SudoTerminfo::Preserve,
            "the default config preserves TERMINFO under sudo"
        );
        cfg.sudo_preserve_terminfo = false;
        assert_eq!(sudo_terminfo_from_config(&cfg), SudoTerminfo::Unchanged);
    }

    // ── time-driven wake decisions ────────────────────────────────────────

    /// A `TimeDrivenState` with synchronized updates and progress as given.
    fn time_state(
        synchronized_updates: SynchronizedUpdates,
        progress: ProgressUpdate,
    ) -> TimeDrivenState {
        let mut report = ProgressReport::default();
        report.apply(progress);
        TimeDrivenState {
            synchronized_updates,
            progress: report,
            graphics_hold_expiries: 0,
        }
    }

    const MS_50: std::time::Duration = std::time::Duration::from_millis(50);
    const MS_100: std::time::Duration = std::time::Duration::from_millis(100);
    const MS_200: std::time::Duration = std::time::Duration::from_millis(200);
    const SEC_15: std::time::Duration = std::time::Duration::from_secs(15);

    #[test]
    fn requested_repaint_is_never_downgraded() {
        let state = time_state(SynchronizedUpdates::Draw, ProgressUpdate::Clear);
        assert_eq!(
            effective_repaint_request(RepaintRequest::Requested, &state, &state),
            RepaintRequest::Requested,
            "a caller that wants a wake keeps it even when nothing time-driven changed"
        );
    }

    #[test]
    fn no_repaint_stays_silent_when_nothing_time_driven_changed() {
        let state = time_state(
            SynchronizedUpdates::DontDraw,
            ProgressUpdate::InProgress(40),
        );
        assert_eq!(
            effective_repaint_request(RepaintRequest::NotRequested, &state, &state.clone()),
            RepaintRequest::NotRequested
        );
    }

    #[test]
    fn no_repaint_wakes_when_the_build_resumed_synchronized_updates() {
        let before = time_state(SynchronizedUpdates::DontDraw, ProgressUpdate::Clear);
        let after = time_state(SynchronizedUpdates::Draw, ProgressUpdate::Clear);
        assert_eq!(
            effective_repaint_request(RepaintRequest::NotRequested, &before, &after),
            RepaintRequest::Requested,
            "resuming drawing changes what the GUI renders"
        );
    }

    #[test]
    fn no_repaint_wakes_when_the_build_expired_progress() {
        let before = time_state(SynchronizedUpdates::Draw, ProgressUpdate::InProgress(70));
        let after = time_state(SynchronizedUpdates::Draw, ProgressUpdate::Clear);
        assert_eq!(
            effective_repaint_request(RepaintRequest::NotRequested, &before, &after),
            RepaintRequest::Requested,
            "an expired progress bar changes what the GUI renders"
        );
    }

    #[test]
    fn publish_snapshot_stores_the_snapshot_and_stays_silent_when_unchanged() {
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"\x1b[?2026h\x1b]9;4;1;40\x07hello");
        let arc_swap = ArcSwap::from_pointee(emu.build_snapshot());

        // Both time-driven states are fresh, so building another snapshot
        // changes neither and a no-wake caller stays un-woken.
        let request = publish_snapshot(&mut emu, &arc_swap, RepaintRequest::NotRequested);
        assert_eq!(request, RepaintRequest::NotRequested);
        assert!(
            arc_swap.load().skip_draw,
            "the published snapshot reflects the still-active synchronized update"
        );

        let request = publish_snapshot(&mut emu, &arc_swap, RepaintRequest::Requested);
        assert_eq!(request, RepaintRequest::Requested);
    }

    #[test]
    fn idle_wake_delay_disarms_with_nothing_pending() {
        assert_eq!(
            idle_wake_delay(CompactionBacklog::Drained, MS_100, None, None, None, None),
            None,
            "no backlog and no deadline must keep the idle arm disarmed"
        );
    }

    #[test]
    fn idle_wake_delay_uses_the_compaction_cadence_while_a_backlog_remains() {
        assert_eq!(
            idle_wake_delay(CompactionBacklog::Pending, MS_100, None, None, None, None),
            Some(MS_100)
        );
        // Deadlines farther out than the next slice do not delay the drain.
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Pending,
                MS_100,
                Some(SEC_15),
                Some(MS_200),
                Some(MS_200),
                None
            ),
            Some(MS_100)
        );
    }

    #[test]
    fn idle_wake_delay_arms_for_the_sync_deadline_alone() {
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Drained,
                MS_100,
                None,
                Some(MS_50),
                None,
                None
            ),
            Some(MS_50)
        );
    }

    #[test]
    fn idle_wake_delay_arms_for_the_progress_deadline_alone() {
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Drained,
                MS_100,
                Some(SEC_15),
                None,
                None,
                None
            ),
            Some(SEC_15)
        );
    }

    #[test]
    fn idle_wake_delay_picks_the_earlier_of_progress_and_sync() {
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Drained,
                MS_100,
                Some(SEC_15),
                Some(MS_200),
                None,
                None
            ),
            Some(MS_200),
            "the sync timeout is sooner than progress staleness"
        );
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Drained,
                MS_100,
                Some(MS_50),
                Some(MS_200),
                None,
                None
            ),
            Some(MS_50),
            "progress staleness is sooner than the sync timeout"
        );
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Pending,
                MS_100,
                Some(MS_200),
                Some(MS_50),
                None,
                None
            ),
            Some(MS_50),
            "a deadline sooner than the compaction slice wins over the cadence"
        );
    }

    #[test]
    fn idle_wake_delay_arms_for_the_graphics_deadline_alone() {
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Drained,
                MS_100,
                None,
                None,
                Some(MS_50),
                None
            ),
            Some(MS_50)
        );
    }

    #[test]
    fn idle_wake_delay_picks_the_graphics_deadline_when_it_is_earliest() {
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Drained,
                MS_100,
                Some(SEC_15),
                Some(MS_200),
                Some(MS_50),
                None
            ),
            Some(MS_50),
            "the graphics limit is sooner than both other deadlines"
        );
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Drained,
                MS_100,
                Some(SEC_15),
                Some(MS_50),
                Some(MS_200),
                None
            ),
            Some(MS_50),
            "a later graphics limit does not delay an earlier deadline"
        );
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Drained,
                MS_100,
                Some(SEC_15),
                Some(MS_200),
                None,
                None
            ),
            Some(MS_200),
            "an absent graphics deadline leaves the result unchanged"
        );
    }

    #[test]
    fn idle_wake_delay_passes_an_elapsed_deadline_through_as_zero() {
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Drained,
                MS_100,
                None,
                Some(std::time::Duration::ZERO),
                None,
                None
            ),
            Some(std::time::Duration::ZERO),
            "an already-due sync timeout must fire immediately, not disarm"
        );
    }

    #[test]
    fn idle_deadline_for_is_disarmed_for_a_quiet_emulator() {
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        let _ = emu.build_snapshot();
        // `never()` has capacity 0; `after()` has capacity 1.
        assert_eq!(
            idle_deadline_for(&emu, CompactionBacklog::Drained, MS_100).capacity(),
            Some(0),
            "a quiet drained pane must not wake at all"
        );
        assert_eq!(
            idle_deadline_for(&emu, CompactionBacklog::Pending, MS_100).capacity(),
            Some(1),
            "a pending backlog re-arms at the compaction cadence"
        );
    }

    /// Emits the same small body forever.
    struct EndlessSmall;

    impl freminal_terminal_emulator::terminal_handler::PacedSource for EndlessSmall {
        fn next_chunk(
            &mut self,
            out: &mut String,
        ) -> freminal_terminal_emulator::terminal_handler::PacedStep {
            out.push_str("5113;x");
            freminal_terminal_emulator::terminal_handler::PacedStep::Emitted
        }
    }

    fn paced_owner() -> freminal_terminal_emulator::terminal_handler::ProtocolOwner {
        use freminal_terminal_emulator::terminal_handler::{ProtocolOwner, SessionKey};
        ProtocolOwner::FileTransfer(SessionKey::new(1))
    }

    #[test]
    fn paced_deadline_for_is_disarmed_without_a_stream_and_after_a_cancel() {
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        let _ = emu.build_snapshot();
        assert_eq!(
            paced_deadline_for(&emu).capacity(),
            Some(0),
            "no stream: no wake"
        );

        let _ = emu
            .internal
            .handler
            .start_paced_replies(paced_owner(), Box::new(EndlessSmall));
        let _ = emu.pump_paced_replies(PumpTrigger::Activity);
        emu.internal.handler.cancel_paced_replies(paced_owner());
        let _ = emu.pump_paced_replies(PumpTrigger::Activity);
        assert_eq!(
            paced_deadline_for(&emu).capacity(),
            Some(0),
            "a cancelled stream wakes nothing"
        );
    }

    #[test]
    fn paced_deadline_for_is_armed_while_a_chunk_is_staged() {
        use freminal_terminal_emulator::terminal_handler::{
            PACED_REPLY_IN_FLIGHT_MESSAGES, PACED_REPLY_RETRY_MIN,
        };
        let (mut emu, write_rx) = TerminalEmulator::new_headless(None);
        let _ = emu
            .internal
            .handler
            .start_paced_replies(paced_owner(), Box::new(EndlessSmall));

        // The first pump yields at its chunk bound; the next finds the queue
        // at the message ceiling and stages a chunk.
        let _ = emu.pump_paced_replies(PumpTrigger::Activity);
        let _ = emu.pump_paced_replies(PumpTrigger::Activity);

        assert_eq!(write_rx.len(), PACED_REPLY_IN_FLIGHT_MESSAGES);
        assert_eq!(emu.time_until_paced_retry(), Some(PACED_REPLY_RETRY_MIN));
        assert_eq!(
            paced_deadline_for(&emu).capacity(),
            Some(1),
            "a staged chunk arms the retry"
        );
    }

    #[test]
    fn paced_deadline_for_fires_at_once_after_a_yield() {
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        let _ = emu
            .internal
            .handler
            .start_paced_replies(paced_owner(), Box::new(EndlessSmall));

        // The first pump stops at its per-pump chunk bound with more to send.
        let progress = emu.pump_paced_replies(PumpTrigger::Activity);

        assert_eq!(
            progress,
            freminal_terminal_emulator::terminal_handler::PacedProgress::Yielded
        );
        assert_eq!(
            emu.time_until_paced_retry(),
            Some(std::time::Duration::ZERO)
        );
        assert!(
            paced_deadline_for(&emu).try_recv().is_ok(),
            "a yielded pump is due immediately"
        );
    }

    #[test]
    fn the_paced_retry_pumps_and_rearms_without_touching_the_idle_deadline() {
        use freminal_terminal_emulator::terminal_handler::PACED_REPLY_IN_FLIGHT_MESSAGES;
        let (mut emu, write_rx) = TerminalEmulator::new_headless(None);
        let _ = emu
            .internal
            .handler
            .start_paced_replies(paced_owner(), Box::new(EndlessSmall));
        let _ = emu.pump_paced_replies(PumpTrigger::Activity);
        assert_eq!(write_rx.len(), PACED_REPLY_IN_FLIGHT_MESSAGES);
        assert_eq!(
            idle_deadline_for(&emu, CompactionBacklog::Drained, MS_100).capacity(),
            Some(0),
            "a staged chunk does not arm the idle wake"
        );

        // The second pump finds the queue full and stages a chunk.
        let _ = emu.pump_paced_replies(PumpTrigger::Activity);
        assert_eq!(write_rx.len(), PACED_REPLY_IN_FLIGHT_MESSAGES);
        let first_delay = emu.time_until_paced_retry().expect("a chunk is staged");

        // The retry fires with the queue still full: it writes nothing and, as
        // a timer pump whose last try just failed, backs off.
        let _ = run_paced_retry(&mut emu);
        assert_eq!(
            write_rx.len(),
            PACED_REPLY_IN_FLIGHT_MESSAGES,
            "a full queue takes nothing more"
        );
        let backed_off = emu.time_until_paced_retry().expect("still staged");
        assert!(
            backed_off > first_delay,
            "the retry backs off: {backed_off:?} after {first_delay:?}"
        );

        // The writer drains the queue; the next retry writes the staged chunk
        // and what follows it, and the delay starts over.
        while write_rx.try_recv().is_ok() {}
        let (next, _) = run_paced_retry(&mut emu);

        assert_eq!(
            write_rx.len(),
            PACED_REPLY_IN_FLIGHT_MESSAGES,
            "the retry wrote a fresh window of chunks"
        );
        assert_eq!(next.capacity(), Some(1), "and re-armed for the next one");
        assert_eq!(
            emu.time_until_paced_retry(),
            Some(std::time::Duration::ZERO),
            "progress yields at once, and the backed-off delay is forgotten"
        );
        let _ = emu.pump_paced_replies(PumpTrigger::Activity);
        assert_eq!(
            emu.time_until_paced_retry(),
            Some(freminal_terminal_emulator::terminal_handler::PACED_REPLY_RETRY_MIN),
            "a blocked pump after progress retries at the minimum delay"
        );
    }

    /// Bytes of one OSC 5113 command: `body` is the `key=value;...` text.
    fn file_transfer_osc(body: &str) -> Vec<u8> {
        format!("\x1b]5113;{body}\x1b\\").into_bytes()
    }

    /// An emulator whose file-transfer session has just been given a delta
    /// that copies a large old file whole, so the packet is partly applied and
    /// the program's output is being held back. The directory standing in for
    /// home, and the reply channel, are returned to keep them alive.
    ///
    /// Unix only: a delta needs an old file that qualifies as a basis, which
    /// needs a link count, and no file qualifies elsewhere.
    #[cfg(unix)]
    fn emulator_holding_a_large_delta() -> (
        TerminalEmulator,
        tempfile::TempDir,
        crossbeam_channel::Receiver<PtyWrite>,
    ) {
        use freminal_common::base64;
        use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentDecision};
        use freminal_common::buffer_states::window_manipulation::WindowManipulation;
        use freminal_common::host_capabilities::{FileTransferPolicy, HostCapabilities};
        use freminal_terminal_emulator::terminal_handler::rsync::{
            DeltaGenerator, Progress, SignatureParser, SignatureWriter, default_block_size,
        };

        // An old file of several megabytes, and the delta that copies it
        // whole: a tiny packet that takes several steps to apply.
        let old: Vec<u8> = (0..4_u32 << 20)
            .map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes()[2])
            .collect();
        let size = u64::try_from(old.len()).expect("length fits");
        let mut writer =
            SignatureWriter::new(std::io::Cursor::new(old.clone()), default_block_size(size))
                .expect("signature writer");
        let mut signature = Vec::new();
        while writer.fill(&mut signature, 1 << 20).expect("signature") == Progress::More {}
        let mut parser = SignatureParser::new();
        parser.feed(&signature).expect("parse signature");
        let mut generator = DeltaGenerator::new(
            parser.finish().expect("finish signature"),
            std::io::Cursor::new(old.clone()),
        )
        .expect("delta generator");
        let mut delta = Vec::new();
        while generator.fill(&mut delta, 1 << 20).expect("delta") == Progress::More {}
        assert!(delta.len() < 4096);

        let home = tempfile::tempdir().expect("temporary home");
        std::fs::write(home.path().join("large.bin"), &old).expect("write the old file");
        let (mut emu, write_rx) = TerminalEmulator::new_headless(None);
        emu.internal.handler.set_file_transfer_home(home.path());
        emu.internal
            .handler
            .set_host_capabilities(HostCapabilities {
                file_transfer: FileTransferPolicy::Ask,
                ..HostCapabilities::default()
            });
        emu.handle_incoming_data(&file_transfer_osc("ac=send;id=s1;q=0"));
        let consent = emu
            .internal
            .window_commands
            .iter()
            .find_map(|command| match command {
                WindowManipulation::RequestConsent { id, .. } => Some(*id),
                _ => None,
            })
            .expect("the user is asked");
        let _ = emu
            .internal
            .handler
            .deliver_consent(consent, ConsentAnswer::Decided(ConsentDecision::Allowed));
        // The prompt was forwarded to the GUI, as the consumer would.
        emu.internal.window_commands.clear();
        emu.handle_incoming_data(&file_transfer_osc(&format!(
            "ac=file;id=s1;fid=f1;n={};tt=rsync",
            base64::encode_unpadded(b"large.bin")
        )));
        emu.handle_incoming_data(&file_transfer_osc(&format!(
            "ac=end_data;id=s1;fid=f1;d={}",
            base64::encode_unpadded(&delta)
        )));
        (emu, home, write_rx)
    }

    #[cfg(unix)]
    #[test]
    fn a_held_delta_stops_the_pty_read_arm_and_the_retry_that_finishes_it_publishes() {
        let (mut emu, _home, _write_rx) = emulator_holding_a_large_delta();
        let reads = unbounded::<PtyRead>().1;
        let idle = crossbeam_channel::never::<PtyRead>();
        assert_eq!(
            emu.internal.handler.file_transfer_hold(),
            InputHold::Held,
            "the packet is only partly applied"
        );
        assert!(
            std::ptr::eq(read_arm_for(&emu, &reads, &idle), &raw const idle),
            "while held, the output is not read"
        );
        assert_eq!(
            emu.time_until_paced_retry(),
            Some(std::time::Duration::ZERO),
            "the next step is due at once"
        );

        // Output that arrives anyway is kept, and acted on when the packet is
        // done: the retry that finishes it reports that, so it is published.
        emu.handle_incoming_data(b"\x1b]0;after\x07");
        let mut outcomes = Vec::new();
        for _ in 0..200 {
            let (_, outcome) = run_paced_retry(&mut emu);
            outcomes.push(outcome);
            if emu.internal.handler.file_transfer_hold() == InputHold::Flowing {
                break;
            }
        }
        assert_eq!(
            outcomes.last(),
            Some(&PacedRetryOutcome::OutputResumed),
            "{outcomes:?}"
        );
        assert!(
            outcomes[..outcomes.len() - 1]
                .iter()
                .all(|outcome| *outcome == PacedRetryOutcome::RepliesOnly),
            "{outcomes:?}"
        );
        assert!(
            std::ptr::eq(read_arm_for(&emu, &reads, &idle), &raw const reads),
            "once done, the output is read again"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_end_of_the_program_fails_a_held_packet_and_applies_the_output_behind_it() {
        let (mut emu, home, _write_rx) = emulator_holding_a_large_delta();
        let before = std::fs::metadata(home.path().join("large.bin")).expect("the old file");
        // Output read before the child exited, kept behind the packet.
        emu.handle_incoming_data(b"last");
        assert_eq!(emu.internal.handler.file_transfer_hold(), InputHold::Held);
        assert_eq!(emu.internal.handler.file_transfer_session_count(), 1);
        assert_eq!(
            emu.internal.handler.cursor_pos().x,
            0,
            "not acted on while the packet is held"
        );

        finish_before_pane_ends(&mut emu);

        assert_eq!(
            emu.internal.handler.file_transfer_hold(),
            InputHold::Flowing
        );
        assert_eq!(emu.internal.handler.file_transfer_session_count(), 0);
        assert_eq!(
            emu.internal.handler.cursor_pos().x,
            4,
            "the program's last output is on the screen"
        );
        assert!(!emu.has_deferred_output(), "nothing is left waiting");
        let names: Vec<_> = std::fs::read_dir(home.path())
            .expect("read home")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(names, ["large.bin"], "no temporary file is left behind");
        let after = std::fs::metadata(home.path().join("large.bin")).expect("the old file");
        assert_eq!(
            (before.len(), before.modified().expect("mtime")),
            (after.len(), after.modified().expect("mtime")),
            "the destination was not touched"
        );

        // Later output is applied as it is read, never kept back.
        emu.handle_incoming_data(b"more");
        assert!(!emu.has_deferred_output());
        assert_eq!(emu.internal.handler.cursor_pos().x, 8);
    }

    /// Start the real consumer thread over `emu`, close the pane's input
    /// channel, and wait for the thread to exit. Returns the reader-shutdown
    /// flag the thread was given, so the caller can see it was raised.
    ///
    /// The emulator owns every sender of `write_rx`, so the channel
    /// disconnects exactly when the thread has exited and dropped it.
    fn close_the_input_channel_and_wait_for_the_thread(
        emu: TerminalEmulator,
        write_rx: &crossbeam_channel::Receiver<PtyWrite>,
    ) -> Arc<AtomicBool> {
        let (pty_read_tx, pty_read_rx) = unbounded::<PtyRead>();
        let (input_tx, input_rx) = unbounded::<InputEvent>();
        let (window_cmd_tx, _window_cmd_rx) = unbounded::<WindowCommand>();
        let (clipboard_tx, _clipboard_rx) = crossbeam_channel::bounded::<String>(1);
        let (search_buffer_tx, _search_buffer_rx) = search_reply_channel();
        let (pty_dead_tx, _pty_dead_rx) = crossbeam_channel::bounded::<PaneDeath>(1);
        let (command_event_tx, _command_event_rx) = unbounded::<CommandFinishedEvent>();
        let reader_shutdown = Arc::new(AtomicBool::new(false));

        spawn_pty_consumer_thread(
            emu,
            pty_read_rx,
            input_rx,
            window_cmd_tx,
            clipboard_tx,
            search_buffer_tx,
            None,
            Arc::new(ArcSwap::from_pointee(TerminalSnapshot::empty())),
            Arc::new(OnceLock::new()),
            pty_dead_tx,
            freminal_terminal_emulator::recording::empty_recording_swap(),
            7,
            PaneExitPolicy::Close,
            command_event_tx,
            Arc::clone(&reader_shutdown),
            Arc::new(AtomicBool::new(false)),
            WindowCommandBudget::default(),
            PaneVisibilityHandle::default(),
            ConsumerTiming::PRODUCTION,
        );

        // The read channel stays open, so the only way out is the input path.
        drop(input_tx);
        loop {
            match write_rx.recv_timeout(std::time::Duration::from_secs(30)) {
                Ok(_) => {}
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    panic!("consumer thread did not exit after the input channel closed")
                }
            }
        }
        drop(pty_read_tx);
        reader_shutdown
    }

    /// The names in `dir` that are not `keep`.
    fn names_other_than(dir: &std::path::Path, keep: &str) -> Vec<std::ffi::OsString> {
        std::fs::read_dir(dir)
            .expect("read the directory")
            .map(|entry| entry.expect("entry").file_name())
            .filter(|name| name != keep)
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn closing_the_input_channel_mid_transfer_deletes_the_staged_file_and_ends_the_thread() {
        let (emu, home, write_rx) = emulator_holding_a_large_delta();
        let before = std::fs::metadata(home.path().join("large.bin")).expect("the old file");
        assert_eq!(emu.internal.handler.file_transfer_session_count(), 1);
        assert_eq!(
            names_other_than(home.path(), "large.bin").len(),
            1,
            "the transfer has staged a temporary file"
        );

        let reader_shutdown = close_the_input_channel_and_wait_for_the_thread(emu, &write_rx);

        assert!(
            reader_shutdown.load(Ordering::Acquire),
            "the reader is told the teardown is expected"
        );
        assert_eq!(
            names_other_than(home.path(), "large.bin"),
            Vec::<std::ffi::OsString>::new(),
            "the staged temporary file went with the emulator"
        );
        let after = std::fs::metadata(home.path().join("large.bin")).expect("the old file");
        assert_eq!(
            (before.len(), before.modified().expect("mtime")),
            (after.len(), after.modified().expect("mtime")),
            "the destination was not touched"
        );
    }

    #[test]
    fn closing_the_input_channel_with_a_plain_file_half_received_deletes_it_and_ends_the_thread() {
        use freminal_common::base64;
        use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentDecision};
        use freminal_common::buffer_states::window_manipulation::WindowManipulation;
        use freminal_common::host_capabilities::{FileTransferPolicy, HostCapabilities};

        let home = tempfile::tempdir().expect("temporary home");
        let (mut emu, write_rx) = TerminalEmulator::new_headless(None);
        emu.internal.handler.set_file_transfer_home(home.path());
        emu.internal
            .handler
            .set_host_capabilities(HostCapabilities {
                file_transfer: FileTransferPolicy::Ask,
                ..HostCapabilities::default()
            });
        emu.handle_incoming_data(&file_transfer_osc("ac=send;id=s1;q=0"));
        let consent = emu
            .internal
            .window_commands
            .iter()
            .find_map(|command| match command {
                WindowManipulation::RequestConsent { id, .. } => Some(*id),
                _ => None,
            })
            .expect("the user is asked");
        let _ = emu
            .internal
            .handler
            .deliver_consent(consent, ConsentAnswer::Decided(ConsentDecision::Allowed));
        emu.internal.window_commands.clear();
        emu.handle_incoming_data(&file_transfer_osc(&format!(
            "ac=file;id=s1;fid=f1;n={}",
            base64::encode_unpadded(b"partial")
        )));
        emu.handle_incoming_data(&file_transfer_osc(&format!(
            "ac=data;id=s1;fid=f1;d={}",
            base64::encode_unpadded(b"abc")
        )));
        assert_eq!(
            names_other_than(home.path(), "").len(),
            1,
            "a temporary file holds the bytes so far"
        );

        let reader_shutdown = close_the_input_channel_and_wait_for_the_thread(emu, &write_rx);

        assert!(reader_shutdown.load(Ordering::Acquire));
        assert_eq!(
            names_other_than(home.path(), ""),
            Vec::<std::ffi::OsString>::new(),
            "nothing is left, and no `partial` file was created"
        );
    }

    #[test]
    fn the_end_of_the_program_ends_every_session_of_the_pane_and_withdraws_prompts() {
        use freminal_common::base64;
        use freminal_common::buffer_states::window_manipulation::WindowManipulation;

        use freminal_common::host_capabilities::{FileTransferPolicy, HostCapabilities};

        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        emu.internal
            .handler
            .set_host_capabilities(HostCapabilities {
                file_transfer: FileTransferPolicy::Ask,
                ..HostCapabilities::default()
            });
        // A receive session that has named its path and waits for the user.
        emu.handle_incoming_data(&file_transfer_osc("ac=receive;id=r1;sz=1"));
        emu.handle_incoming_data(&file_transfer_osc(&format!(
            "ac=file;id=r1;fid=f1;n={}",
            base64::encode_unpadded(b"x")
        )));
        let asked = emu
            .internal
            .window_commands
            .iter()
            .find_map(|command| match command {
                WindowManipulation::RequestConsent { id, .. } => Some(*id),
                _ => None,
            })
            .expect("the user is asked");
        // The request was forwarded to the GUI, as the consumer would.
        emu.internal.window_commands.clear();
        assert_eq!(emu.internal.handler.file_transfer_session_count(), 1);

        emu.finish_deferred_output();

        assert_eq!(emu.internal.handler.file_transfer_session_count(), 0);
        assert!(
            emu.internal.window_commands.iter().any(
                |command| matches!(command, WindowManipulation::WithdrawConsent(id) if *id == asked)
            ),
            "the prompt is taken back"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_file_transfer_command_after_the_end_is_ignored_and_the_text_after_it_appears() {
        use freminal_common::buffer_states::window_manipulation::WindowManipulation;

        let (mut emu, _home, write_rx) = emulator_holding_a_large_delta();
        while write_rx.try_recv().is_ok() {}
        // Read while held, so it waits as raw bytes: a command that would
        // start a session and ask the user, then text.
        let mut late = file_transfer_osc("ac=send;id=s9;q=0");
        late.extend_from_slice(b"tail");
        emu.handle_incoming_data(&late);
        assert!(emu.has_deferred_output());

        emu.finish_deferred_output();

        assert_eq!(emu.internal.handler.file_transfer_session_count(), 0);
        assert_eq!(emu.internal.handler.cursor_pos().x, 4, "the text appeared");
        assert!(
            emu.internal
                .window_commands
                .iter()
                .all(|command| !matches!(command, WindowManipulation::RequestConsent { .. })),
            "the command raised no prompt"
        );
        assert!(write_rx.try_recv().is_err(), "and drew no reply");
        // Once the program has ended a command is ignored when it is read too.
        emu.handle_incoming_data(&file_transfer_osc("ac=send;id=s10;q=0"));
        assert_eq!(emu.internal.handler.file_transfer_session_count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn an_activity_pump_that_resumes_held_output_leaves_no_latch_for_a_later_retry() {
        let (mut emu, _home, _write_rx) = emulator_holding_a_large_delta();
        emu.handle_incoming_data(b"last");
        let budget = WindowCommandBudget::default();
        let mut admitted = AdmittedConsents::default();
        let (window_cmd_tx, _window_cmd_rx) = unbounded::<WindowCommand>();
        let dropped = AtomicU64::new(0);
        let dropped_viewport = AtomicU64::new(0);

        for _ in 0..200 {
            let _ = pump_and_forward_window_commands(
                &mut emu,
                &budget,
                &mut admitted,
                &window_cmd_tx,
                &dropped,
                &dropped_viewport,
            );
            if emu.internal.handler.file_transfer_hold() == InputHold::Flowing {
                break;
            }
        }

        assert_eq!(
            emu.internal.handler.cursor_pos().x,
            4,
            "the output was acted on"
        );
        assert_eq!(
            emu.take_resumed_output(),
            ResumedOutput::None,
            "the publish that follows the pump already covers it"
        );
        let (_, outcome) = run_paced_retry(&mut emu);
        assert_eq!(outcome, PacedRetryOutcome::RepliesOnly);
    }

    // ---------------------------------------------------------------
    // Wakes for work the pump did, and re-arming after a retry.
    // ---------------------------------------------------------------

    #[test]
    fn only_a_request_for_no_wake_is_upgraded_by_what_the_pump_did() {
        let nothing = PumpWork {
            drained: DrainedOutput::Absent,
            resumed: ResumedOutput::None,
        };
        let commands = PumpWork {
            drained: DrainedOutput::Produced,
            resumed: ResumedOutput::None,
        };
        let output = PumpWork {
            drained: DrainedOutput::Absent,
            resumed: ResumedOutput::Applied,
        };

        assert_eq!(
            repaint_after_pump(RepaintRequest::NotRequested, nothing),
            RepaintRequest::NotRequested,
            "a reply-only pump stays quiet"
        );
        for work in [commands, output] {
            assert_eq!(
                repaint_after_pump(RepaintRequest::NotRequested, work),
                RepaintRequest::Requested,
                "{work:?}"
            );
            for kept in [RepaintRequest::Requested, RepaintRequest::PtyOutput] {
                assert_eq!(
                    repaint_after_pump(kept, work),
                    kept,
                    "a request that already repaints is not changed"
                );
            }
        }
    }

    #[test]
    fn a_pump_that_only_wrote_replies_leaves_nothing_to_wake_for() {
        let (mut emulator, _rx) = TerminalEmulator::new_headless(None);
        let budget = WindowCommandBudget::default();
        let mut admitted = AdmittedConsents::default();
        let (tx, rx) = unbounded::<WindowCommand>();
        let (dropped_reports, dropped_viewport) = (AtomicU64::new(0), AtomicU64::new(0));

        let work = pump_and_forward_window_commands(
            &mut emulator,
            &budget,
            &mut admitted,
            &tx,
            &dropped_reports,
            &dropped_viewport,
        );

        assert_eq!(work.drained, DrainedOutput::Absent);
        assert_eq!(work.resumed, ResumedOutput::None);
        assert_eq!(
            repaint_after_pump(RepaintRequest::NotRequested, work),
            RepaintRequest::NotRequested
        );
        assert!(rx.try_recv().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_batch_publisher_wakes_the_gui_for_an_input_that_does_not_when_the_pump_resumes_output() {
        let (mut emu, _home, _write_rx) = emulator_holding_a_large_delta();
        emu.handle_incoming_data(b"last");
        let arc_swap = ArcSwap::from_pointee(emu.build_snapshot());
        let budget = WindowCommandBudget::default();
        let admitted = std::cell::RefCell::new(AdmittedConsents::default());
        let (window_cmd_tx, _window_cmd_rx) = unbounded::<WindowCommand>();
        let (command_event_tx, _command_event_rx) = unbounded::<CommandFinishedEvent>();
        let (dropped_reports, dropped_viewport) = (AtomicU64::new(0), AtomicU64::new(0));
        let output_wake = PtyOutputWake::new(
            PaneVisibilityHandle::default(),
            Arc::new(AtomicBool::new(false)),
        );
        let command_text_budget = std::cell::RefCell::new(CommandTextBudget::default());
        let publisher = BatchPublisher {
            command_text_budget: &command_text_budget,
            budget: &budget,
            admitted: &admitted,
            dropped_reports: &dropped_reports,
            dropped_viewport: &dropped_viewport,
            recording_pane_id: 7,
            command_event_tx: &command_event_tx,
            output_wake: &output_wake,
        };

        // A key press asks for no repaint of its own.
        let mut wakes = Vec::new();
        for _ in 0..200 {
            wakes.push(publisher.publish(
                &mut emu,
                &window_cmd_tx,
                &arc_swap,
                RepaintRequest::NotRequested,
            ));
            if emu.internal.handler.file_transfer_hold() == InputHold::Flowing {
                break;
            }
        }

        assert_eq!(
            wakes.last(),
            Some(&RepaintRequest::Requested),
            "the batch whose pump applied the held output wakes the GUI"
        );
        assert!(
            wakes[..wakes.len() - 1]
                .iter()
                .all(|wake| *wake == RepaintRequest::NotRequested),
            "the batches before it, which changed nothing visible, do not: {wakes:?}"
        );
        let after = publisher.publish(
            &mut emu,
            &window_cmd_tx,
            &arc_swap,
            RepaintRequest::NotRequested,
        );
        assert_eq!(
            after,
            RepaintRequest::NotRequested,
            "a quiet batch stays quiet"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_retry_that_applies_a_deferred_sync_update_arms_the_idle_deadline_for_its_timeout() {
        let (mut emu, _home, _write_rx) = emulator_holding_a_large_delta();
        // Read while the packet holds the output back, so it waits.
        emu.handle_incoming_data(b"\x1b[?2026h");
        let arc_swap = ArcSwap::from_pointee(emu.build_snapshot());
        let mut arming = IdleTickArming::new(&emu);
        arming.ticked(CompactionBacklog::Drained);
        let (before, _) =
            rearm_after_publish(&mut arming, ScrollbackTouch::Untouched, &emu, MS_100);
        assert_eq!(before.capacity(), Some(0), "nothing is due: the arm is off");

        let mut published = 0_usize;
        let mut armed = None;
        for _ in 0..200 {
            let rearm = after_paced_retry(&mut emu, &mut arming, MS_100, |emulator| {
                published += 1;
                let _ = publish_snapshot(emulator, &arc_swap, RepaintRequest::Requested);
            });
            if let Some(idle) = rearm.idle {
                armed = Some(idle);
                break;
            }
        }

        assert_eq!(published, 1, "only the retry that resumed output published");
        assert_eq!(
            armed.expect("the retry re-armed the idle tick").capacity(),
            Some(1),
            "the synchronized update's timeout is armed, so drawing resumes if the program goes silent"
        );
    }

    #[test]
    fn a_retry_that_only_wrote_replies_publishes_nothing_and_leaves_the_idle_tick() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let mut arming = IdleTickArming::new(&emu);
        let mut published = false;
        let rearm = after_paced_retry(&mut emu, &mut arming, MS_100, |_| published = true);
        assert!(!published);
        assert!(rearm.idle.is_none());
    }

    // ---------------------------------------------------------------
    // Idle tick arming.
    // ---------------------------------------------------------------

    /// A 20x4 emulator whose idle tick has just run and found nothing to do.
    fn settled_emulator() -> (
        TerminalEmulator,
        IdleTickArming,
        crossbeam_channel::Receiver<PtyWrite>,
    ) {
        let (mut emu, write_rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(20, 4, 8, 16);
        let _ = emu.build_snapshot();
        let mut arming = IdleTickArming::new(&emu);
        assert_eq!(arming.backlog, CompactionBacklog::Pending, "starts armed");
        arming.ticked(CompactionBacklog::Drained);
        (emu, arming, write_rx)
    }

    /// Feed `n` lines, enough to push the first of them into scrollback.
    fn feed_lines(emu: &mut TerminalEmulator, n: usize) {
        for i in 0..n {
            emu.handle_incoming_data(format!("line {i}\r\n").as_bytes());
        }
    }

    /// A PTY update: no input event, just output.
    fn after_output(arming: &mut IdleTickArming, emu: &TerminalEmulator) -> CompactionBacklog {
        arming.after_event(ScrollbackTouch::Untouched, emu)
    }

    /// Whether the idle arm would be armed at all with `backlog` for `emu`.
    fn tick_is_armed(emu: &TerminalEmulator, backlog: CompactionBacklog) -> bool {
        idle_deadline_for(emu, backlog, MS_100).capacity() == Some(1)
    }

    #[test]
    fn an_update_that_does_not_scroll_leaves_the_tick_unarmed() {
        let (mut emu, mut arming, _write_rx) = settled_emulator();

        emu.handle_incoming_data(b"hi\r\nthere");
        let backlog = after_output(&mut arming, &emu);
        assert_eq!(backlog, CompactionBacklog::Drained);
        assert!(!tick_is_armed(&emu, backlog));

        // Rewriting the visible rows in place is still not scrolling.
        emu.handle_incoming_data(b"\x1b[1;1Hrewritten\x1b[2;1H\x1b[K");
        assert_eq!(after_output(&mut arming, &emu), CompactionBacklog::Drained);
    }

    #[test]
    fn a_steady_update_that_does_not_scroll_stays_unarmed_with_scrollback_present() {
        let (mut emu, mut arming, _write_rx) = settled_emulator();
        feed_lines(&mut emu, 12);
        let _ = after_output(&mut arming, &emu);
        arming.ticked(CompactionBacklog::Drained);

        // A spinner redrawing one cell of the bottom row.
        for frame in ["|", "/", "-", "\\"] {
            emu.handle_incoming_data(format!("\r{frame}").as_bytes());
            assert_eq!(after_output(&mut arming, &emu), CompactionBacklog::Drained);
        }
    }

    #[test]
    fn output_that_scrolls_arms_the_tick() {
        let (mut emu, mut arming, _write_rx) = settled_emulator();

        feed_lines(&mut emu, 10);

        let backlog = after_output(&mut arming, &emu);
        assert_eq!(backlog, CompactionBacklog::Pending);
        assert!(tick_is_armed(&emu, backlog));
    }

    #[test]
    fn output_that_scrolls_at_the_scrollback_limit_arms_the_tick() {
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(Some(5));
        emu.handle_resize_event(20, 4, 8, 16);
        feed_lines(&mut emu, 30);
        let mut arming = IdleTickArming::new(&emu);
        arming.ticked(CompactionBacklog::Drained);

        // Every further line evicts the oldest row as well as scrolling.
        emu.handle_incoming_data(b"evicting\r\n");

        assert_eq!(after_output(&mut arming, &emu), CompactionBacklog::Pending);
    }

    #[test]
    fn a_pending_backlog_re_arms_the_tick() {
        let (mut emu, mut arming, _write_rx) = settled_emulator();
        arming.ticked(CompactionBacklog::Pending);

        emu.handle_incoming_data(b"no scroll");

        assert_eq!(after_output(&mut arming, &emu), CompactionBacklog::Pending);
    }

    #[test]
    fn events_in_the_middle_of_a_drain_do_not_lose_the_backlog() {
        let (mut emu, mut arming, _write_rx) = settled_emulator();
        feed_lines(&mut emu, 10);
        assert_eq!(after_output(&mut arming, &emu), CompactionBacklog::Pending);

        // The tick compacted something and left more; then quiet events land.
        arming.ticked(CompactionBacklog::Pending);
        emu.handle_incoming_data(b"x");
        assert_eq!(after_output(&mut arming, &emu), CompactionBacklog::Pending);
        assert_eq!(
            arming.after_event(
                input_event_scrollback_touch(&InputEvent::Key(vec![b'a'])),
                &emu
            ),
            CompactionBacklog::Pending
        );

        // Only a tick that finds nothing disarms it.
        arming.ticked(CompactionBacklog::Drained);
        assert_eq!(after_output(&mut arming, &emu), CompactionBacklog::Drained);
    }

    #[test]
    fn a_resize_arms_the_tick() {
        let (mut emu, mut arming, _write_rx) = settled_emulator();
        feed_lines(&mut emu, 10);
        let _ = after_output(&mut arming, &emu);

        // A taller window moves the first visible row backwards.
        arming.ticked(CompactionBacklog::Drained);
        emu.handle_resize_event(20, 8, 8, 16);
        assert_eq!(
            arming.after_event(
                input_event_scrollback_touch(&InputEvent::Resize(20, 8, 8, 16)),
                &emu
            ),
            CompactionBacklog::Pending,
            "growing the window pulls rows back out of scrollback"
        );

        // A reflow renumbers every row.
        arming.ticked(CompactionBacklog::Drained);
        emu.handle_resize_event(10, 8, 8, 16);
        assert_eq!(
            arming.after_event(
                input_event_scrollback_touch(&InputEvent::Resize(10, 8, 8, 16)),
                &emu
            ),
            CompactionBacklog::Pending
        );
    }

    #[test]
    fn a_resize_arms_the_tick_even_when_the_scrollback_extent_is_unchanged() {
        // No scrollback yet, so a height change moves nothing the extent sees.
        let (mut emu, mut arming, _write_rx) = settled_emulator();
        let extent = emu.internal.handler.buffer().scrollback_extent();

        emu.handle_resize_event(20, 6, 8, 16);
        assert_eq!(emu.internal.handler.buffer().scrollback_extent(), extent);

        assert_eq!(
            arming.after_event(
                input_event_scrollback_touch(&InputEvent::Resize(20, 6, 8, 16)),
                &emu
            ),
            CompactionBacklog::Pending
        );
    }

    #[test]
    fn clearing_the_scrollback_arms_the_tick() {
        let (mut emu, mut arming, _write_rx) = settled_emulator();
        feed_lines(&mut emu, 10);
        let _ = after_output(&mut arming, &emu);
        arming.ticked(CompactionBacklog::Drained);

        // The GUI's clear, which the extent also sees: the oldest retained
        // row is now the first visible one.
        emu.internal.handler.buffer_mut().erase_scrollback();
        assert_eq!(
            arming.after_event(
                input_event_scrollback_touch(&InputEvent::ClearScrollback),
                &emu
            ),
            CompactionBacklog::Pending
        );

        // The same erase driven by the child (ED 3) has no input event, so
        // only the extent can announce it.
        feed_lines(&mut emu, 10);
        let _ = after_output(&mut arming, &emu);
        arming.ticked(CompactionBacklog::Drained);
        emu.handle_incoming_data(b"\x1b[3J");
        assert_eq!(after_output(&mut arming, &emu), CompactionBacklog::Pending);
    }

    #[test]
    fn a_full_reset_arms_the_tick() {
        let (mut emu, mut arming, _write_rx) = settled_emulator();
        feed_lines(&mut emu, 10);
        let _ = after_output(&mut arming, &emu);
        arming.ticked(CompactionBacklog::Drained);

        emu.handle_incoming_data(b"\x1bc");

        assert_eq!(after_output(&mut arming, &emu), CompactionBacklog::Pending);
    }

    #[test]
    fn switching_screens_arms_the_tick_each_way() {
        let (mut emu, mut arming, _write_rx) = settled_emulator();
        feed_lines(&mut emu, 10);
        let _ = after_output(&mut arming, &emu);
        arming.ticked(CompactionBacklog::Drained);

        emu.handle_incoming_data(b"\x1b[?1049h");
        assert_eq!(after_output(&mut arming, &emu), CompactionBacklog::Pending);

        // Nothing on the alternate screen scrolls into scrollback.
        arming.ticked(CompactionBacklog::Drained);
        feed_lines(&mut emu, 10);
        assert_eq!(after_output(&mut arming, &emu), CompactionBacklog::Drained);

        // The primary scrollback is back, and may have undrained rows.
        emu.handle_incoming_data(b"\x1b[?1049l");
        assert_eq!(after_output(&mut arming, &emu), CompactionBacklog::Pending);
    }

    #[test]
    fn reading_scrollback_arms_the_tick() {
        let (emu, mut arming, _write_rx) = settled_emulator();

        for event in [
            InputEvent::ScrollView {
                target: ScrollTarget::LiveBottom,
                extra_rows: 0,
            },
            InputEvent::ExtractSelection {
                start_row: RowNumber::ZERO,
                start_col: 0,
                end_row: RowNumber::new(1),
                end_col: 1,
                reflow: ReflowGeneration::ZERO,
                shape: SelectionShape::Linear,
            },
            InputEvent::ResolveSelectionUnit {
                request: UnitRequestId::FIRST,
                slot: UnitRequestSlot::ClickedUnit,
                kind: SelectionUnitKind::Line,
                row: RowNumber::ZERO,
                col: 0,
                reflow: ReflowGeneration::ZERO,
            },
        ] {
            arming.ticked(CompactionBacklog::Drained);
            assert_eq!(
                arming.after_event(input_event_scrollback_touch(&event), &emu),
                CompactionBacklog::Pending,
                "{event:?} reads rows the tick has to tidy up after"
            );
        }
    }

    /// Why a search request need not arm the tick: there is nothing to tidy
    /// up after it, whichever form the rows are stored in.
    #[test]
    fn cutting_a_search_corpus_leaves_the_idle_tick_nothing_to_do() {
        let (mut emu, _arming, _write_rx) = settled_emulator();
        feed_lines(&mut emu, 2000);
        let buffer = emu.internal.handler.buffer_mut();
        assert!(buffer.compact_idle_scrollback(usize::MAX) > 0, "fixture");
        assert!(buffer.compress_idle_scrollback(usize::MAX) > 0, "fixture");

        let corpus = emu.internal.handler.search_corpus(0);
        assert!(corpus.extent.total_rows >= 2000, "fixture: all rows read");

        let buffer = emu.internal.handler.buffer_mut();
        assert_eq!(buffer.compact_idle_scrollback(usize::MAX), 0);
        assert_eq!(buffer.compress_idle_scrollback(usize::MAX), 0);
    }

    #[test]
    fn input_events_that_leave_scrollback_alone_do_not_arm_the_tick() {
        use freminal_common::cursor::CursorVisualStyle;
        use freminal_common::themes::DRACULA;

        let (emu, mut arming, _write_rx) = settled_emulator();

        for event in [
            InputEvent::Key(vec![b'a']),
            InputEvent::FocusChange(true),
            InputEvent::HostCapabilitiesChange(HostCapabilities::default()),
            InputEvent::BackgroundTransparencyChange(Box::default()),
            InputEvent::Reply(GuiReply::WindowState(WindowStateReport::Normal)),
            InputEvent::ReflowApplied(ReflowGeneration::ZERO.next()),
            InputEvent::ThemeChange((&DRACULA).into()),
            InputEvent::ColorSchemeUpdate(ColorScheme::Light),
            InputEvent::AutoDetectUrls(UrlDetection::Enabled),
            InputEvent::WordCharactersChange(Arc::default()),
            InputEvent::RequestSearchBuffer,
            InputEvent::CursorConfigChange(CursorVisualStyle::VerticalLineCursorBlink),
        ] {
            assert_eq!(
                arming.after_event(input_event_scrollback_touch(&event), &emu),
                CompactionBacklog::Drained,
                "{event:?} must not arm the tick"
            );
        }
    }

    #[test]
    fn a_reset_request_arms_the_tick() {
        let (emu, mut arming, _write_rx) = settled_emulator();

        assert_eq!(
            arming.after_event(
                input_event_scrollback_touch(&InputEvent::ResetTerminal),
                &emu
            ),
            CompactionBacklog::Pending,
            "a reset can discard scrollback, so the tick has to look again"
        );
    }

    #[test]
    fn force_pending_arms_the_tick_and_tracks_the_extent() {
        let (mut emu, mut arming, _write_rx) = settled_emulator();

        assert_eq!(arming.force_pending(&emu), CompactionBacklog::Pending);

        // The extent was taken at the force, so scrolling-free output after it
        // does not look like movement once a tick has drained the backlog.
        arming.ticked(CompactionBacklog::Drained);
        emu.handle_incoming_data(b"hi");
        assert_eq!(after_output(&mut arming, &emu), CompactionBacklog::Drained);
    }

    /// `count` distinct 4 KiB text-sizing blocks, two cells wide, each drawn
    /// where the cursor is.
    fn block_texts(first: usize, count: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for seed in first..first + count {
            let mut text = format!("{seed:08}-");
            text.push_str(&"x".repeat(4096 - text.len()));
            out.extend_from_slice(format!("\x1b]66;w=2;{text}\x1b\\").as_bytes());
        }
        out
    }

    #[test]
    fn the_cluster_sweep_state_decides_the_backlog_the_idle_arm_acts_on() {
        for backlog in [CompactionBacklog::Pending, CompactionBacklog::Drained] {
            assert_eq!(
                backlog_with_cluster_sweep(backlog, ClusterSweep::NotDue),
                backlog,
                "no sweep due leaves the backlog alone"
            );
        }
        for backlog in [CompactionBacklog::Pending, CompactionBacklog::Drained] {
            assert_eq!(
                backlog_with_cluster_sweep(backlog, ClusterSweep::Due),
                CompactionBacklog::Pending,
                "a due sweep arms the tick whatever the backlog"
            );
        }
    }

    #[test]
    fn an_in_place_redraw_that_leaves_a_cluster_sweep_due_arms_the_tick_until_it_sweeps() {
        let (mut emu, mut arming, _write_rx) = settled_emulator();
        assert!(!tick_is_armed(&emu, CompactionBacklog::Drained));

        // Forty distinct 4 KiB blocks drawn at one spot: the table is more
        // than half full of block text and has grown by far more than a
        // sixteenth of it, with only the last block on screen. Nothing scrolls
        // and no row is read, so the scrollback extent never moves.
        let mut redraw = b"\x1b[1;1H".to_vec();
        for seed in 0..40 {
            redraw.extend_from_slice(&block_texts(seed, 1));
            redraw.extend_from_slice(b"\x1b[1;1H");
        }
        emu.handle_incoming_data(&redraw);
        assert_eq!(emu.internal.handler.cluster_sweep_due(), ClusterSweep::Due);

        let backlog = after_output(&mut arming, &emu);
        assert_eq!(
            backlog,
            CompactionBacklog::Drained,
            "nothing about the scrollback changed"
        );
        assert!(
            tick_is_armed(&emu, backlog),
            "a sweep is due, so the idle arm is armed"
        );

        // The tick the arm brings sweeps, and the arm disarms again: the due
        // state does not outlive the sweep it asks for.
        assert!(
            emu.internal
                .handler
                .reclaim_clusters_if_due(ReclaimTrigger::IdleTick)
                .is_some()
        );
        assert_eq!(
            emu.internal.handler.cluster_sweep_due(),
            ClusterSweep::NotDue
        );
        arming.ticked(CompactionBacklog::Drained);
        let backlog = after_output(&mut arming, &emu);
        assert!(
            !tick_is_armed(&emu, backlog),
            "the arm disarms after the sweep"
        );
    }

    #[test]
    fn the_idle_arm_disarms_after_a_sweep() {
        let (mut emu, mut arming, _write_rx) = settled_emulator();
        // Draw enough blocks that the table has refused some, clear the
        // screen so nothing live is left, and sweep once: the arm must not
        // stay armed on the leftover counters.
        emu.handle_incoming_data(&block_texts(0, 70));
        emu.handle_incoming_data(b"\x1b[2J\x1b[H");
        let _ = emu
            .internal
            .handler
            .reclaim_clusters_if_due(ReclaimTrigger::IdleTick);
        // The blocks scrolled, so the extent moved: take it in, then let the
        // tick settle, so only the sweep state is left to arm the arm.
        let _ = after_output(&mut arming, &emu);
        arming.ticked(CompactionBacklog::Drained);
        let backlog = after_output(&mut arming, &emu);
        assert_eq!(
            emu.internal.handler.cluster_sweep_due(),
            ClusterSweep::NotDue
        );
        assert!(!tick_is_armed(&emu, backlog));
    }

    #[test]
    fn idle_deadline_for_arms_for_a_running_sync_update() {
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"\x1b[?2026h");

        // Before the snapshot starts the clock there is no deadline to arm.
        assert_eq!(
            idle_deadline_for(&emu, CompactionBacklog::Drained, MS_100).capacity(),
            Some(0)
        );

        let _ = emu.build_snapshot();
        assert_eq!(
            idle_deadline_for(&emu, CompactionBacklog::Drained, MS_100).capacity(),
            Some(1),
            "a silent program holding DontDraw must leave the arm armed for the timeout"
        );
    }

    #[test]
    fn no_repaint_publish_after_the_sync_timeout_wakes_and_resumes_drawing() {
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"\x1b[?2026hhello");
        let arc_swap = ArcSwap::from_pointee(emu.build_snapshot());

        // The first publish starts the clock; nothing has expired yet.
        let request = publish_snapshot(&mut emu, &arc_swap, RepaintRequest::NotRequested);
        assert_eq!(request, RepaintRequest::NotRequested);
        assert!(arc_swap.load().skip_draw, "drawing is still suppressed");

        emu.backdate_time_driven_clocks(MS_200 + MS_50);

        let request = publish_snapshot(&mut emu, &arc_swap, RepaintRequest::NotRequested);
        assert_eq!(
            request,
            RepaintRequest::Requested,
            "the timeout resuming drawing must wake the GUI even though the caller did not ask"
        );
        assert!(
            !arc_swap.load().skip_draw,
            "the stored snapshot carries the resumed drawing state"
        );

        // The timeout was applied once: the next publish is silent again.
        let request = publish_snapshot(&mut emu, &arc_swap, RepaintRequest::NotRequested);
        assert_eq!(request, RepaintRequest::NotRequested);
    }

    #[test]
    fn no_repaint_publish_after_progress_goes_stale_wakes_and_clears_it() {
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"\x1b]9;4;1;40\x07");
        let arc_swap = ArcSwap::from_pointee(emu.build_snapshot());
        assert!(arc_swap.load().progress.is_active());

        let request = publish_snapshot(&mut emu, &arc_swap, RepaintRequest::NotRequested);
        assert_eq!(request, RepaintRequest::NotRequested);

        emu.backdate_time_driven_clocks(
            TerminalHandler::PROGRESS_STALE_TIMEOUT + std::time::Duration::from_secs(1),
        );

        let request = publish_snapshot(&mut emu, &arc_swap, RepaintRequest::NotRequested);
        assert_eq!(
            request,
            RepaintRequest::Requested,
            "an expired progress bar must wake the GUI even though the caller did not ask"
        );
        assert!(
            !arc_swap.load().progress.is_active(),
            "the stored snapshot no longer shows the stale progress report"
        );
    }

    #[test]
    fn idle_deadline_for_a_running_sync_update_is_the_remaining_time() {
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"\x1b[?2026h");
        let _ = emu.build_snapshot();

        let fresh = emu
            .time_until_sync_updates_timeout()
            .expect("the first snapshot started the clock");
        emu.backdate_time_driven_clocks(MS_100);
        let aged = emu
            .time_until_sync_updates_timeout()
            .expect("the clock is still running");

        assert!(
            aged <= fresh.saturating_sub(MS_100),
            "backdating by 100 ms must shorten the remaining time by at least 100 ms \
             (was {fresh:?}, now {aged:?})"
        );
        assert!(
            aged <= MS_100,
            "no more than 100 ms of the 200 ms can remain"
        );

        // The idle delay the wake arm would choose is exactly that remaining time.
        let progress = emu.internal.handler.time_until_progress_stale();
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Drained,
                MS_100,
                progress,
                Some(aged),
                None,
                None
            ),
            Some(aged)
        );
        assert_eq!(
            idle_deadline_for(&emu, CompactionBacklog::Drained, SEC_15).capacity(),
            Some(1),
            "the live emulator arms the idle timer for the running timeout"
        );
    }

    #[test]
    fn idle_deadline_for_an_expired_sync_update_fires_immediately() {
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        emu.handle_incoming_data(b"\x1b[?2026h");
        let _ = emu.build_snapshot();
        emu.backdate_time_driven_clocks(MS_200 + MS_50);

        assert_eq!(
            emu.time_until_sync_updates_timeout(),
            Some(std::time::Duration::ZERO),
            "the timeout has elapsed but no snapshot has applied it"
        );
        let deadline = idle_deadline_for(&emu, CompactionBacklog::Drained, SEC_15);
        assert!(
            deadline.try_recv().is_ok(),
            "a due timeout arms the idle timer for an immediate wake, not the 15 s cadence"
        );
    }

    // ── chunked graphics transfer hold ────────────────────────────────────

    /// The keys of a 4x3 RGBA image placed as image 1.
    const IMAGE_KEYS: &str = "a=T,f=32,s=4,v=3,i=1,p=1,c=2,r=1,q=2";

    /// A 16-character piece of base64 payload; four pieces make the image.
    const IMAGE_PIECE: &str = "AAAAAAAAAAAAAAAA";

    fn graphics_apc(keys: &str, payload: &str) -> Vec<u8> {
        format!("\x1b_G{keys};{payload}\x1b\\").into_bytes()
    }

    /// An emulator mid-transfer: image 1 was placed and drawn, then the first
    /// chunk of its retransmission arrived and a snapshot was built from it.
    fn mid_transfer_emulator() -> (
        TerminalEmulator,
        crossbeam_channel::Receiver<freminal_common::pty_write::PtyWrite>,
    ) {
        let (mut emu, rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(20, 5, 8, 16);
        // The frame hold reads time the test controls, so nothing below
        // depends on how long the test takes to run.
        emu.set_frame_hold_clock(std::time::Instant::now());
        emu.handle_incoming_data(&graphics_apc(IMAGE_KEYS, &IMAGE_PIECE.repeat(4)));
        assert!(!emu.build_snapshot().skip_draw);
        emu.handle_incoming_data(&graphics_apc(&format!("{IMAGE_KEYS},m=1"), IMAGE_PIECE));
        assert!(emu.build_snapshot().skip_draw, "the transfer is held");
        (emu, rx)
    }

    #[test]
    fn effective_repaint_request_upgrades_when_a_graphics_hold_was_released() {
        let before = time_state(SynchronizedUpdates::Draw, ProgressUpdate::Clear);
        let mut after = before.clone();
        after.graphics_hold_expiries = 1;
        assert_eq!(
            effective_repaint_request(RepaintRequest::NotRequested, &before, &after),
            RepaintRequest::Requested
        );
        assert_eq!(
            effective_repaint_request(RepaintRequest::PtyOutput, &before, &after),
            RepaintRequest::Requested
        );
    }

    #[test]
    fn idle_deadline_for_a_held_transfer_is_within_the_limit_then_due_once_it_passes() {
        let (mut emu, _rx) = mid_transfer_emulator();

        let remaining = emu
            .time_until_graphics_hold_expires()
            .expect("a held transfer has a deadline");
        assert!(remaining <= MS_200, "at most the 200 ms limit remains");
        assert_eq!(
            idle_deadline_for(&emu, CompactionBacklog::Drained, SEC_15).capacity(),
            Some(1),
            "a silent program mid-transfer must leave the idle arm armed"
        );

        emu.advance_frame_hold_clock(MS_200 + MS_50);
        assert_eq!(
            emu.time_until_graphics_hold_expires(),
            Some(std::time::Duration::ZERO)
        );
        let deadline = idle_deadline_for(&emu, CompactionBacklog::Drained, SEC_15);
        assert!(
            deadline.try_recv().is_ok(),
            "a due limit arms the idle timer for an immediate wake, not the 15 s cadence"
        );
    }

    #[test]
    fn idle_wake_delay_arms_for_the_image_consent_deadline_alone() {
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Drained,
                MS_100,
                None,
                None,
                None,
                Some(MS_50)
            ),
            Some(MS_50)
        );
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Drained,
                MS_100,
                Some(SEC_15),
                Some(MS_200),
                Some(MS_200),
                Some(MS_50)
            ),
            Some(MS_50),
            "the image request's limit is sooner than every other deadline"
        );
        assert_eq!(
            idle_wake_delay(
                CompactionBacklog::Drained,
                MS_100,
                None,
                Some(MS_50),
                None,
                Some(MS_200)
            ),
            Some(MS_50),
            "a later image deadline does not delay an earlier one"
        );
    }

    /// An emulator under the `ask` policy that has been sent a `t=f` image
    /// command, followed by `Z`, so a request waits and `Z` is held behind it.
    fn emulator_with_a_waiting_image_request() -> (
        TerminalEmulator,
        ConsentId,
        crossbeam_channel::Receiver<PtyWrite>,
    ) {
        use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};

        let (mut emu, write_rx) = TerminalEmulator::new_headless(None);
        emu.internal
            .handler
            .set_host_capabilities(HostCapabilities {
                kitty_file_transmission: KittyFileTransmission::Ask,
                ..HostCapabilities::default()
            });
        let path = freminal_common::base64::encode(b"/nonexistent/image.png");
        emu.handle_incoming_data(format!("\x1b_Ga=T,t=f,f=100,i=7,q=2;{path}\x1b\\Z").as_bytes());
        let id = std::mem::take(&mut emu.internal.window_commands)
            .into_iter()
            .find_map(|command| match command {
                WindowManipulation::RequestConsent { id, .. } => Some(id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("the command did not ask the user"));
        (emu, id, write_rx)
    }

    #[test]
    fn a_waiting_image_request_stops_the_read_arm_and_arms_the_idle_deadline() {
        let (mut emu, id, _write_rx) = emulator_with_a_waiting_image_request();
        let reads = unbounded::<PtyRead>().1;
        let idle = crossbeam_channel::never::<PtyRead>();
        assert_eq!(emu.internal.handler.input_hold(), InputHold::Held);
        assert_eq!(
            emu.internal.handler.file_transfer_hold(),
            InputHold::Flowing,
            "the hold is the image request's, not a transfer's"
        );
        assert!(
            std::ptr::eq(read_arm_for(&emu, &reads, &idle), &raw const idle),
            "while the user is asked, the output is not read"
        );
        assert_eq!(
            emu.time_until_paced_retry(),
            None,
            "the paced retry timer must not spin on the image hold"
        );
        let remaining = emu
            .time_until_image_consent_expires()
            .unwrap_or_else(|| panic!("a waiting request has a deadline"));
        assert!(remaining > SEC_15, "about thirty seconds remain");
        assert_eq!(
            idle_deadline_for(&emu, CompactionBacklog::Drained, MS_100).capacity(),
            Some(1),
            "a pane with nothing else to do must still wake for the timeout"
        );

        let _receipt = apply_consent_answer(
            &mut emu,
            id,
            ConsentAnswer::Decided(
                freminal_common::buffer_states::consent::ConsentDecision::Denied,
            ),
        );
        let _ = emu.pump_paced_replies(PumpTrigger::Activity);

        assert!(
            std::ptr::eq(read_arm_for(&emu, &reads, &idle), &raw const reads),
            "once answered, the output is read again"
        );
        assert_eq!(emu.time_until_image_consent_expires(), None);
        assert_eq!(
            idle_deadline_for(&emu, CompactionBacklog::Drained, MS_100).capacity(),
            Some(0),
            "nothing left to wake for"
        );
    }

    #[test]
    fn the_end_of_the_program_drops_a_waiting_image_request_and_applies_the_output_behind_it() {
        let (mut emu, _id, _write_rx) = emulator_with_a_waiting_image_request();
        assert_eq!(emu.internal.handler.cursor_pos().x, 0, "Z is held back");

        finish_before_pane_ends(&mut emu);

        assert_eq!(emu.internal.handler.input_hold(), InputHold::Flowing);
        assert_eq!(emu.internal.handler.cursor_pos().x, 1, "Z was applied");
        assert_eq!(emu.time_until_image_consent_expires(), None);
        assert!(
            emu.internal
                .window_commands
                .iter()
                .any(|command| matches!(command, WindowManipulation::WithdrawConsent(_))),
            "the prompt is taken back"
        );
    }

    #[test]
    fn an_expired_image_request_makes_the_idle_deadline_fire_and_frees_the_output() {
        let (mut emu, _id, _write_rx) = emulator_with_a_waiting_image_request();

        emu.expire_image_consent_at(std::time::Instant::now() + std::time::Duration::from_secs(31));

        assert_eq!(emu.internal.handler.input_hold(), InputHold::Flowing);
        assert_eq!(emu.internal.handler.cursor_pos().x, 1, "Z was applied");
        assert_eq!(emu.time_until_image_consent_expires(), None);
    }

    #[test]
    fn no_repaint_publish_after_the_graphics_limit_wakes_and_draws() {
        let (mut emu, _rx) = mid_transfer_emulator();
        let arc_swap = ArcSwap::from_pointee(emu.build_snapshot());

        emu.advance_frame_hold_clock(MS_200 / 2);
        let request = publish_snapshot(&mut emu, &arc_swap, RepaintRequest::NotRequested);
        assert_eq!(request, RepaintRequest::NotRequested);
        assert!(arc_swap.load().skip_draw, "still held inside the limit");

        emu.advance_frame_hold_clock(MS_200);

        let request = publish_snapshot(&mut emu, &arc_swap, RepaintRequest::NotRequested);
        assert_eq!(
            request,
            RepaintRequest::Requested,
            "releasing the hold on its limit must wake the GUI even though the caller did not ask"
        );
        assert!(
            !arc_swap.load().skip_draw,
            "the stored snapshot is drawn once the limit passes"
        );

        let request = publish_snapshot(&mut emu, &arc_swap, RepaintRequest::NotRequested);
        assert_eq!(
            request,
            RepaintRequest::NotRequested,
            "the release is reported once"
        );
    }

    #[test]
    fn publish_after_a_transfer_completes_normally_adds_no_wake() {
        let (mut emu, _rx) = mid_transfer_emulator();
        let arc_swap = ArcSwap::from_pointee(emu.build_snapshot());

        for piece in ["m=1", "m=1"] {
            emu.handle_incoming_data(&graphics_apc(piece, IMAGE_PIECE));
        }
        emu.handle_incoming_data(&graphics_apc("m=0", IMAGE_PIECE));

        for requested in [RepaintRequest::NotRequested, RepaintRequest::PtyOutput] {
            let request = publish_snapshot(&mut emu, &arc_swap, requested);
            assert_eq!(
                request, requested,
                "a transfer that finished inside the limit must not upgrade the wake"
            );
            assert!(
                !arc_swap.load().skip_draw,
                "the completed transfer is drawn"
            );
        }
    }

    /// Spawns a child that places an image, sends the first chunk of its
    /// retransmission, prints a marker and then goes silent, and checks the
    /// consumer's idle arm publishes a drawn snapshot once the limit passes,
    /// without any further input or output.
    ///
    /// The marker is printed after the first chunk, so every snapshot that
    /// shows it was built after the transfer started. Nothing here depends on
    /// observing the held window itself, which lasts only about 200 ms.
    ///
    /// The child is left to the PTY: the consumer thread exits when the
    /// channels drop, the master closes and the kernel hangs up the child's
    /// session, which ends `sleep`.
    #[cfg(unix)]
    #[test]
    fn a_program_silent_mid_transfer_is_presented_when_the_limit_passes() {
        const MARKER: &str = "HOLDMARK";
        let whole = IMAGE_PIECE.repeat(4);
        let command = [
            String::from("/bin/sh"),
            String::from("-c"),
            format!(
                r"printf '\033_G{IMAGE_KEYS};{whole}\033\\'; \
                  printf '\033_G{IMAGE_KEYS},m=1;{IMAGE_PIECE}\033\\'; \
                  printf {MARKER}; sleep 30"
            ),
        ];
        let cwd = std::env::temp_dir();
        let args = <Args as clap::Parser>::parse_from(["freminal"]);
        let channels = spawn_pty_tab(
            &args,
            100,
            PtyTabInitialState {
                theme: (&freminal_common::themes::CATPPUCCIN_MOCHA).into(),
                url_detection: UrlDetection::Disabled,
                cursor_style: freminal_common::cursor::CursorVisualStyle::default(),
                host_capabilities: HostCapabilities::default(),
                file_transfer_password: None,
                background_transparency: freminal_common::colors::BackgroundTransparency::default(),
                color_scheme: ColorScheme::Dark,
                word_characters: Arc::default(),
            },
            &Arc::new(OnceLock::new()),
            SpawnSize {
                terminal: FreminalTerminalSize {
                    width: 80,
                    height: 24,
                    pixel_width: 80 * 7,
                    pixel_height: 24 * 15,
                },
                cell_px: (7, 15),
            },
            PtyTabConfig {
                spawn: PaneSpawnChoice {
                    program: PaneProgram::Command(&command),
                    exit_policy: PaneExitPolicy::Close,
                },
                cwd: Some(&cwd),
                shell_override: None,
                extra_env: None,
                recording_swap: RecordingSwap::default(),
                recording_pane_id: 0,
                term_program: TermProgramEnv::Omit,
                sudo_terminfo: SudoTerminfo::Unchanged,
                term: TermName::default(),
            },
        )
        .expect("spawn a PTY child");

        let poll = std::time::Duration::from_millis(10);
        let wait_until = |condition: &dyn Fn(&TerminalSnapshot) -> bool,
                          within: std::time::Duration| {
            let started = std::time::Instant::now();
            while started.elapsed() < within {
                if condition(&channels.arc_swap.load()) {
                    return true;
                }
                std::thread::sleep(poll);
            }
            false
        };

        assert!(
            wait_until(
                &|snap| visible_text(snap).contains(MARKER),
                std::time::Duration::from_secs(10)
            ),
            "a snapshot built after the transfer started shows the marker"
        );
        assert!(
            wait_until(
                &|snap| !snap.skip_draw && visible_text(snap).contains(MARKER),
                std::time::Duration::from_secs(2)
            ),
            "the idle arm must present the held frame once the limit passes, \
             long before the silent program exits"
        );
    }

    /// Spawns a trivial child through `spawn_pty_tab` at `initial_size` and
    /// returns the grid and the cell pixel size the tab reports.
    #[cfg(unix)]
    fn spawn_report_for(initial_size: SpawnSize) -> ((usize, usize), (usize, usize)) {
        let command = [
            String::from("/bin/sh"),
            String::from("-c"),
            String::from(":"),
        ];
        let cwd = std::env::temp_dir();
        let args = <Args as clap::Parser>::parse_from(["freminal"]);
        let channels = spawn_pty_tab(
            &args,
            100,
            PtyTabInitialState {
                theme: (&freminal_common::themes::CATPPUCCIN_MOCHA).into(),
                url_detection: UrlDetection::Disabled,
                cursor_style: freminal_common::cursor::CursorVisualStyle::default(),
                host_capabilities: HostCapabilities::default(),
                file_transfer_password: None,
                background_transparency: freminal_common::colors::BackgroundTransparency::default(),
                color_scheme: ColorScheme::Dark,
                word_characters: Arc::default(),
            },
            &Arc::new(OnceLock::new()),
            initial_size,
            PtyTabConfig {
                spawn: PaneSpawnChoice {
                    program: PaneProgram::Command(&command),
                    exit_policy: PaneExitPolicy::Close,
                },
                cwd: Some(&cwd),
                shell_override: None,
                extra_env: None,
                recording_swap: RecordingSwap::default(),
                recording_pane_id: 0,
                term_program: TermProgramEnv::Omit,
                sudo_terminfo: SudoTerminfo::Unchanged,
                term: TermName::default(),
            },
        )
        .expect("spawn a PTY child");
        (channels.spawn_grid, channels.spawn_cell_px)
    }

    /// Spawns a trivial child at `initial_size` and returns the grid the tab
    /// reports.
    #[cfg(unix)]
    fn spawn_grid_for(initial_size: FreminalTerminalSize) -> (usize, usize) {
        spawn_report_for(SpawnSize {
            terminal: initial_size,
            cell_px: (7, 15),
        })
        .0
    }

    /// `spawn_pty_tab` records the grid it starts the child at, as columns then
    /// rows, so the pane's first-frame size matches the PTY. The two axes
    /// differ here so a swapped pair cannot pass.
    #[cfg(unix)]
    #[test]
    fn spawn_pty_tab_reports_the_spawn_grid_as_columns_then_rows() {
        let grid = spawn_grid_for(FreminalTerminalSize {
            width: 132,
            height: 43,
            pixel_width: 132 * 7,
            pixel_height: 43 * 15,
        });

        assert_eq!(grid, (132, 43));
    }

    /// A zero axis makes the model start at the default grid, so nothing
    /// matching was sent: the reported grid is `(0, 0)`, not the non-zero axis.
    #[cfg(unix)]
    #[test]
    fn spawn_pty_tab_reports_no_grid_when_an_axis_is_zero() {
        let zero_width = spawn_grid_for(FreminalTerminalSize {
            width: 0,
            height: 43,
            pixel_width: 0,
            pixel_height: 43 * 15,
        });
        let zero_height = spawn_grid_for(FreminalTerminalSize {
            width: 132,
            height: 0,
            pixel_width: 132 * 7,
            pixel_height: 0,
        });

        assert_eq!(zero_width, (0, 0));
        assert_eq!(zero_height, (0, 0));
    }

    /// The reported cell size is the one the spawn was given, not a quotient of
    /// the pixel size: the two differ here (a pixel size that is not a whole
    /// multiple of the grid) so a division could not pass.
    #[cfg(unix)]
    #[test]
    fn spawn_pty_tab_reports_the_cell_size_it_was_given() {
        let (grid, cell_px) = spawn_report_for(SpawnSize {
            terminal: FreminalTerminalSize {
                width: 132,
                height: 43,
                pixel_width: 1000,
                pixel_height: 700,
            },
            cell_px: (7, 16),
        });

        assert_eq!(grid, (132, 43));
        assert_eq!(cell_px, (7, 16));
    }

    /// A zero axis reports no grid, so it reports no cell size either: the
    /// first frame sends both.
    #[cfg(unix)]
    #[test]
    fn spawn_pty_tab_reports_no_cell_size_when_it_reports_no_grid() {
        let (grid, cell_px) = spawn_report_for(SpawnSize {
            terminal: FreminalTerminalSize {
                width: 0,
                height: 43,
                pixel_width: 0,
                pixel_height: 43 * 15,
            },
            cell_px: (7, 15),
        });

        assert_eq!(grid, (0, 0));
        assert_eq!(cell_px, (0, 0));
    }

    // ── hidden-pane wake decisions ────────────────────────────────────────

    const VISIBILITIES: [PaneVisibility; 2] = [PaneVisibility::Shown, PaneVisibility::Hidden];

    /// Plain output from a pane that is not on screen, with nothing else to
    /// deliver, is the one case that does not wake the GUI.
    #[test]
    fn hidden_pane_plain_output_requests_no_repaint() {
        assert_eq!(
            resolve_pty_output_wake(
                RepaintRequest::PtyOutput,
                PaneVisibility::Hidden,
                DrainedOutput::Absent,
                EchoTransition::Unchanged,
                ProgramStatusTransition::Unchanged,
            ),
            RepaintRequest::NotRequested
        );
    }

    /// A shown pane wakes for its output whatever else the publish found.
    #[test]
    fn shown_pane_output_always_requests_a_repaint() {
        for drained in [DrainedOutput::Produced, DrainedOutput::Absent] {
            for echo in [EchoTransition::Changed, EchoTransition::Unchanged] {
                assert_eq!(
                    resolve_pty_output_wake(
                        RepaintRequest::PtyOutput,
                        PaneVisibility::Shown,
                        drained,
                        echo,
                        ProgramStatusTransition::Unchanged,
                    ),
                    RepaintRequest::Requested,
                    "drained={drained:?} echo={echo:?}"
                );
            }
        }
    }

    /// Window commands (including the ones that drive replies) and
    /// command-finished events are only handled in a frame, so a hidden pane
    /// that produced one still wakes.
    #[test]
    fn hidden_pane_output_with_a_window_command_or_event_requests_a_repaint() {
        assert_eq!(
            resolve_pty_output_wake(
                RepaintRequest::PtyOutput,
                PaneVisibility::Hidden,
                DrainedOutput::Produced,
                EchoTransition::Unchanged,
                ProgramStatusTransition::Unchanged,
            ),
            RepaintRequest::Requested
        );
    }

    /// The tab bar draws a lock from the live echo flag, so a hidden pane whose
    /// echo flipped wakes, both ways, and a pane whose echo did not flip does
    /// not.
    #[test]
    fn hidden_pane_echo_transition_requests_a_repaint_in_both_directions() {
        for (before, after, expected) in [
            (
                PtyEchoState::Echoing,
                PtyEchoState::EchoOff,
                RepaintRequest::Requested,
            ),
            (
                PtyEchoState::EchoOff,
                PtyEchoState::Echoing,
                RepaintRequest::Requested,
            ),
            (
                PtyEchoState::EchoOff,
                PtyEchoState::EchoOff,
                RepaintRequest::NotRequested,
            ),
            (
                PtyEchoState::Echoing,
                PtyEchoState::Echoing,
                RepaintRequest::NotRequested,
            ),
        ] {
            assert_eq!(
                resolve_pty_output_wake(
                    RepaintRequest::PtyOutput,
                    PaneVisibility::Hidden,
                    DrainedOutput::Absent,
                    EchoTransition::between(before, after),
                    ProgramStatusTransition::Unchanged,
                ),
                expected,
                "{before:?} -> {after:?}"
            );
        }
    }

    /// A request that is already definite is never changed by visibility: a
    /// child exit, an idle-arm timeout and a resize answer for a hidden tab's
    /// sizing all ask for `Requested` and keep it; a `NotRequested` publish
    /// (a key echo) stays quiet.
    #[test]
    fn a_definite_request_is_unchanged_by_visibility() {
        for visibility in VISIBILITIES {
            for drained in [DrainedOutput::Produced, DrainedOutput::Absent] {
                for echo in [EchoTransition::Changed, EchoTransition::Unchanged] {
                    assert_eq!(
                        resolve_pty_output_wake(
                            RepaintRequest::Requested,
                            visibility,
                            drained,
                            echo,
                            ProgramStatusTransition::Unchanged,
                        ),
                        RepaintRequest::Requested
                    );
                    assert_eq!(
                        resolve_pty_output_wake(
                            RepaintRequest::NotRequested,
                            visibility,
                            drained,
                            echo,
                            ProgramStatusTransition::Unchanged,
                        ),
                        RepaintRequest::NotRequested
                    );
                }
            }
        }
    }

    /// Only a publish caused by PTY output is conditional. An input event that
    /// needs a repaint (a `Resize`, whose answer a hidden tab's sizing waits
    /// for) always wakes.
    #[test]
    fn only_a_pty_read_publish_is_conditional_on_visibility() {
        assert_eq!(
            trailing_repaint_request(PublishCause::PtyRead),
            RepaintRequest::PtyOutput
        );
        assert_eq!(
            trailing_repaint_request(PublishCause::Input),
            RepaintRequest::Requested
        );
        assert!(input_event_needs_repaint(&resize(80)));
    }

    /// A hidden pane's output still wakes when the snapshot build changed
    /// time-driven state: the build upgrades the request to a definite one
    /// before the visibility decision runs, and that decision leaves it alone.
    #[test]
    fn hidden_pane_output_still_wakes_for_a_time_driven_change() {
        let before = time_state(SynchronizedUpdates::DontDraw, ProgressUpdate::Clear);
        let after = time_state(SynchronizedUpdates::Draw, ProgressUpdate::Clear);
        let hidden_quiet = |published| {
            resolve_pty_output_wake(
                published,
                PaneVisibility::Hidden,
                DrainedOutput::Absent,
                EchoTransition::Unchanged,
                ProgramStatusTransition::Unchanged,
            )
        };
        assert_eq!(
            hidden_quiet(effective_repaint_request(
                RepaintRequest::PtyOutput,
                &before,
                &after
            )),
            RepaintRequest::Requested
        );
        assert_eq!(
            hidden_quiet(effective_repaint_request(
                RepaintRequest::PtyOutput,
                &before,
                &before.clone()
            )),
            RepaintRequest::NotRequested
        );
    }

    /// The snapshot is stored before the consumer reads the pane's visibility.
    /// Read first, a frame that shows the pane could load the old snapshot
    /// between the read and the store and nothing would wake it for the new
    /// one.
    #[test]
    fn the_visibility_decision_runs_after_the_snapshot_is_stored() {
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        let arc_swap = ArcSwap::from_pointee(emu.build_snapshot());
        assert!(!visible_text(&arc_swap.load()).contains("published"));
        emu.handle_incoming_data(b"published");

        let mut stored_when_resolved = None;
        let request = publish_then_resolve_wake(
            &mut emu,
            &arc_swap,
            RepaintRequest::PtyOutput,
            |published| {
                stored_when_resolved = Some(visible_text(&arc_swap.load()).contains("published"));
                resolve_pty_output_wake(
                    published,
                    PaneVisibility::Hidden,
                    DrainedOutput::Absent,
                    EchoTransition::Unchanged,
                    ProgramStatusTransition::Unchanged,
                )
            },
        );

        assert_eq!(
            stored_when_resolved,
            Some(true),
            "the new snapshot must already be stored when visibility is read"
        );
        assert_eq!(request, RepaintRequest::NotRequested);
    }

    /// Resolving after the publish keeps the wakes `publish_snapshot` itself
    /// upgrades: a hidden pane whose synchronized update timed out and resumed
    /// drawing is woken, and the resolver is handed a definite request.
    #[test]
    fn a_wake_upgraded_by_the_publish_survives_a_hidden_pane() {
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        // Built before synchronized updates start, so the first publish below is
        // the first build that sees them and starts their timeout clock.
        let arc_swap = ArcSwap::from_pointee(emu.build_snapshot());
        emu.handle_incoming_data(b"\x1b[?2026hhello");
        let hidden_quiet = |published| {
            resolve_pty_output_wake(
                published,
                PaneVisibility::Hidden,
                DrainedOutput::Absent,
                EchoTransition::Unchanged,
                ProgramStatusTransition::Unchanged,
            )
        };

        // The first build in the suppressed-drawing mode starts the clock:
        // nothing has expired yet, so a hidden pane stays quiet.
        let request =
            publish_then_resolve_wake(&mut emu, &arc_swap, RepaintRequest::PtyOutput, hidden_quiet);
        assert_eq!(request, RepaintRequest::NotRequested);

        emu.backdate_time_driven_clocks(MS_200 + MS_50);
        let mut handed_to_resolver = None;
        let request = publish_then_resolve_wake(
            &mut emu,
            &arc_swap,
            RepaintRequest::PtyOutput,
            |published| {
                handed_to_resolver = Some(published);
                hidden_quiet(published)
            },
        );
        assert_eq!(handed_to_resolver, Some(RepaintRequest::Requested));
        assert_eq!(request, RepaintRequest::Requested);
    }

    /// The consumer's resolver reads the shared handle and the live echo flag,
    /// and tells an echo change from an unchanged one against the previous
    /// PTY-output publish.
    #[test]
    fn the_consumer_resolver_reads_visibility_and_tracks_echo_between_publishes() {
        let visibility = PaneVisibilityHandle::default();
        let echo_off = Arc::new(AtomicBool::new(false));
        let wake = PtyOutputWake::new(visibility.clone(), Arc::clone(&echo_off));
        let output = |wake: &PtyOutputWake| {
            wake.resolve(RepaintRequest::PtyOutput, DrainedOutput::Absent, 0)
        };

        // A shown pane wakes.
        assert_eq!(output(&wake), RepaintRequest::Requested);

        let _ = visibility.set(PaneVisibility::Hidden);
        assert_eq!(output(&wake), RepaintRequest::NotRequested, "unchanged");

        echo_off.store(true, Ordering::Relaxed);
        assert_eq!(output(&wake), RepaintRequest::Requested, "echo went off");
        assert_eq!(
            output(&wake),
            RepaintRequest::NotRequested,
            "the change is reported once"
        );

        echo_off.store(false, Ordering::Relaxed);
        assert_eq!(output(&wake), RepaintRequest::Requested, "echo came back");
        assert_eq!(output(&wake), RepaintRequest::NotRequested);
    }

    /// A publish that decides no PTY-output wake leaves an echo change for the
    /// next one to report.
    #[test]
    fn a_definite_request_does_not_consume_an_echo_change() {
        let visibility = PaneVisibilityHandle::new(PaneVisibility::Hidden);
        let echo_off = Arc::new(AtomicBool::new(false));
        let wake = PtyOutputWake::new(visibility, Arc::clone(&echo_off));

        echo_off.store(true, Ordering::Relaxed);
        assert_eq!(
            wake.resolve(RepaintRequest::NotRequested, DrainedOutput::Absent, 0),
            RepaintRequest::NotRequested
        );
        assert_eq!(
            wake.resolve(RepaintRequest::Requested, DrainedOutput::Absent, 0),
            RepaintRequest::Requested
        );
        assert_eq!(
            wake.resolve(RepaintRequest::PtyOutput, DrainedOutput::Absent, 0),
            RepaintRequest::Requested,
            "the change survived the publishes that decided no output wake"
        );
    }

    /// A program-status change is drawn on the tab bar, background tabs
    /// included, so it wakes a hidden pane that plain output would not.
    #[test]
    fn a_program_status_change_wakes_a_hidden_pane() {
        let wake = |program_status| {
            resolve_pty_output_wake(
                RepaintRequest::PtyOutput,
                PaneVisibility::Hidden,
                DrainedOutput::Absent,
                EchoTransition::Unchanged,
                program_status,
            )
        };
        assert_eq!(
            wake(ProgramStatusTransition::Changed),
            RepaintRequest::Requested
        );
        assert_eq!(
            wake(ProgramStatusTransition::Unchanged),
            RepaintRequest::NotRequested,
            "plain output of a hidden pane still does not wake"
        );
    }

    #[test]
    fn program_status_transition_compares_generations() {
        assert_eq!(
            ProgramStatusTransition::between(4, 4),
            ProgramStatusTransition::Unchanged
        );
        assert_eq!(
            ProgramStatusTransition::between(4, 5),
            ProgramStatusTransition::Changed
        );
    }

    /// The consumer's resolver reports a program-status change once, against
    /// the generation of the previous PTY-output publish, for a hidden pane,
    /// and a publish that decides no output wake leaves it for the next one.
    #[test]
    fn the_consumer_resolver_reports_a_program_status_change_once() {
        let echo_off = Arc::new(AtomicBool::new(false));
        let wake = PtyOutputWake::new(
            PaneVisibilityHandle::new(PaneVisibility::Hidden),
            Arc::clone(&echo_off),
        );
        let output =
            |generation| wake.resolve(RepaintRequest::PtyOutput, DrainedOutput::Absent, generation);

        assert_eq!(output(0), RepaintRequest::NotRequested, "no records yet");
        assert_eq!(output(1), RepaintRequest::Requested, "a report arrived");
        assert_eq!(output(1), RepaintRequest::NotRequested, "reported once");

        assert_eq!(
            wake.resolve(RepaintRequest::NotRequested, DrainedOutput::Absent, 2),
            RepaintRequest::NotRequested
        );
        assert_eq!(
            output(2),
            RepaintRequest::Requested,
            "survived a publish that decided no output wake"
        );
    }

    /// The generation the consumer hands the resolver moves when an OSC 7501
    /// report is processed, and stays put for plain output.
    #[test]
    fn a_report_moves_the_generation_the_consumer_reads() {
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        let generation =
            |emu: &TerminalEmulator| emu.internal.handler.program_status().generation();
        let start = generation(&emu);

        emu.handle_incoming_data(b"plain output");
        assert_eq!(generation(&emu), start);

        emu.handle_incoming_data(b"\x1b]7501;state=working\x07");
        assert_ne!(generation(&emu), start);
    }

    /// A held pane's child exit publishes a snapshot without the records that
    /// described the running program (`working`, `blocked`); `done` and
    /// `error` stay.
    #[test]
    fn a_held_panes_child_exit_drops_working_and_blocked_records() {
        let h = exit_harness(PaneExitPolicy::Hold);
        h.pty_read_tx
            .send(pty_read(
                "\x1b]7501;id=w:state=working\x07\
                 \x1b]7501;id=b:state=blocked\x07\
                 \x1b]7501;id=d:state=done\x07\
                 \x1b]7501;id=e:state=error\x07",
            ))
            .unwrap();
        let before = wait_for_snapshot(&h, |snap| snap.program_status.len() == 4);
        assert_eq!(before.program_status.len(), 4);

        h.child_exit_tx.send(ChildExitStatus::Exited(1)).unwrap();
        assert_eq!(
            h.pty_dead_rx.recv_timeout(EXIT_WAIT),
            Ok(PaneDeath::Held(ChildInput::Never))
        );

        let after = wait_for_snapshot(&h, |snap| snap.program_status.len() == 2);
        let states: Vec<_> = after.program_status.iter().map(|e| e.state).collect();
        assert_eq!(
            states,
            vec![ReportedState::Done, ReportedState::Error],
            "only done and error survive the child"
        );
    }

    /// A `PtyOutput` the build did not upgrade stays pending for the
    /// visibility decision rather than being settled early.
    #[test]
    fn an_unchanged_pty_output_request_stays_pending() {
        let state = time_state(SynchronizedUpdates::Draw, ProgressUpdate::Clear);
        assert_eq!(
            effective_repaint_request(RepaintRequest::PtyOutput, &state, &state),
            RepaintRequest::PtyOutput
        );
    }

    /// Skipping the wake must not skip the publish: a hidden pane's output
    /// still reaches the snapshot, so the frame that shows its tab draws the
    /// latest screen.
    #[test]
    fn a_hidden_pane_still_publishes_every_snapshot_and_a_shown_pane_resumes() {
        let h = exit_harness(PaneExitPolicy::Close);
        let _ = h.visibility.set(PaneVisibility::Hidden);

        h.pty_read_tx.send(pty_read("hidden")).unwrap();
        let snap = wait_for_snapshot(&h, |s| visible_text(s).contains("hidden"));
        assert!(visible_text(&snap).contains("hidden"));

        let _ = h.visibility.set(PaneVisibility::Shown);
        h.pty_read_tx.send(pty_read("shown")).unwrap();
        let snap = wait_for_snapshot(&h, |s| visible_text(s).contains("shown"));
        assert!(
            visible_text(&snap).contains("hidden"),
            "the earlier output is still on screen"
        );
    }

    /// Run `script` as a pane's program under the production consumer (the
    /// real reader thread, the real consumer loop, a snapshot per batch) and
    /// return the wall time from spawn until the pane reports its end, which is
    /// after the output has been read and parsed.
    #[cfg(unix)]
    fn flood_wall_time(script: &str) -> std::time::Duration {
        let started = std::time::Instant::now();
        let channels = spawn_script(script);
        let death = channels
            .pty_dead_rx
            .recv_timeout(std::time::Duration::from_secs(300))
            .expect("the pane ends once its output is parsed");
        let elapsed = started.elapsed();
        assert_eq!(death, PaneDeath::Closed(ChildInput::Never));
        elapsed
    }

    /// End-to-end flood: `seq 1 3000000` through a real PTY child, the real
    /// reader thread and the production consumer loop, with no window. Prints
    /// `flood_wall_ms=<n>`. It is the gate for the PTY read channel (its size
    /// and its `send`), measured in alternation against a base build on a quiet
    /// machine. Run with
    /// `cargo test --release -p freminal -- --ignored --nocapture flood_seq`.
    #[cfg(unix)]
    #[test]
    #[ignore = "a timing measurement; run by hand"]
    fn flood_seq() {
        let elapsed = flood_wall_time("seq 1 3000000");
        println!("flood_wall_ms={}", elapsed.as_millis());
    }

    /// End-to-end flood of 64 MiB of one letter with no line breaks. Prints
    /// `flood_wall_ms=<n>`. Run like `flood_seq`, with the filter `flood_zeros`.
    #[cfg(unix)]
    #[test]
    #[ignore = "a timing measurement; run by hand"]
    fn flood_zeros() {
        let elapsed = flood_wall_time("head -c 67108864 /dev/zero | tr '\\0' 'a'");
        println!("flood_wall_ms={}", elapsed.as_millis());
    }

    const PROMPT_AID: &str = "freminal-7";

    /// A 30 by 6 headless emulator showing one line of earlier output, then a
    /// shell prompt `$ ` with `abc` typed after it, marked as freminal's
    /// integration marks it. Whatever setup wrote to the child is discarded.
    fn emulator_at_a_prompt() -> (TerminalEmulator, crossbeam_channel::Receiver<PtyWrite>) {
        let (mut emu, write_rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(30, 6, 8, 16);
        emu.handle_incoming_data(
            format!(
                "earlier\r\n\x1b]133;A;aid={PROMPT_AID}\x07$ \x1b]133;B;aid={PROMPT_AID}\x07abc"
            )
            .as_bytes(),
        );
        let _ = write_rx.try_iter().count();
        (emu, write_rx)
    }

    #[test]
    fn reset_terminal_puts_an_open_prompt_back_at_the_top() {
        let (mut emu, _write_rx) = emulator_at_a_prompt();
        let _ = emu.build_snapshot();

        assert_eq!(
            reset_terminal(&mut emu, ChildLife::Running),
            TerminalResetOutcome::Reset
        );

        let snap = emu.build_snapshot();
        assert_eq!(visible_text(&snap), "$abc");
        assert_eq!(snap.cursor_pos.x, 5, "the cursor is right after `abc`");
        assert_eq!(snap.cursor_pos.y, 0);
    }

    #[test]
    fn reset_terminal_keeps_every_mode_reset_when_it_restores_a_prompt() {
        use freminal_common::buffer_states::modes::{mouse::MouseTrack, rl_bracket::RlBracket};

        let (mut emu, _write_rx) = emulator_at_a_prompt();
        emu.handle_incoming_data(b"\x1b[?1003h\x1b[?2004h");
        assert_ne!(emu.internal.modes.mouse_tracking, MouseTrack::default());

        assert_eq!(
            reset_terminal(&mut emu, ChildLife::Running),
            TerminalResetOutcome::Reset
        );

        assert_eq!(emu.internal.modes.mouse_tracking, MouseTrack::default());
        assert_eq!(emu.internal.modes.bracketed_paste, RlBracket::default());
        assert_eq!(visible_text(&emu.build_snapshot()), "$abc");
    }

    #[test]
    fn a_command_after_a_restored_prompt_makes_one_block_from_row_zero() {
        use freminal_common::buffer_states::command_block::CommandStatus;

        let (mut emu, _write_rx) = emulator_at_a_prompt();
        assert_eq!(
            reset_terminal(&mut emu, ChildLife::Running),
            TerminalResetOutcome::Reset
        );

        emu.handle_incoming_data(
            format!(
                "\r\n\x1b]133;C;aid={PROMPT_AID}\x07output\r\n\x1b]133;D;0;aid={PROMPT_AID}\x07"
            )
            .as_bytes(),
        );

        let snap = emu.build_snapshot();
        assert_eq!(snap.command_blocks.len(), 1);
        let block = &snap.command_blocks[0];
        assert_eq!(snap.retained_index_of(block.prompt_start_row), Some(0));
        assert_eq!(block.exit_code, Some(0));
        assert_eq!(block.status(), CommandStatus::Success);
    }

    #[test]
    fn reset_terminal_with_no_integration_leaves_a_blank_screen() {
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(30, 6, 8, 16);
        emu.handle_incoming_data(b"earlier\r\n$ abc");

        assert_eq!(
            reset_terminal(&mut emu, ChildLife::Running),
            TerminalResetOutcome::Reset
        );

        let snap = emu.build_snapshot();
        assert_eq!(visible_text(&snap), "");
        assert_eq!((snap.cursor_pos.x, snap.cursor_pos.y), (0, 0));
    }

    #[test]
    fn reset_terminal_while_a_command_runs_leaves_a_blank_screen() {
        let (mut emu, _write_rx) = emulator_at_a_prompt();
        emu.handle_incoming_data(format!("\r\n\x1b]133;C;aid={PROMPT_AID}\x07running").as_bytes());

        assert_eq!(
            reset_terminal(&mut emu, ChildLife::Running),
            TerminalResetOutcome::Reset
        );

        let snap = emu.build_snapshot();
        assert_eq!(visible_text(&snap), "");
        assert_eq!((snap.cursor_pos.x, snap.cursor_pos.y), (0, 0));
    }

    #[test]
    fn restoring_a_prompt_writes_nothing_to_the_child() {
        let (mut emu, write_rx) = emulator_at_a_prompt();

        assert_eq!(
            reset_terminal(&mut emu, ChildLife::Running),
            TerminalResetOutcome::Reset
        );

        assert_eq!(visible_text(&emu.build_snapshot()), "$abc");
        assert!(
            write_rx.try_recv().is_err(),
            "restoring a prompt must write nothing to the child"
        );
    }

    /// The snapshot built after a reset that restored a prompt carries the
    /// restored row, even when an earlier snapshot of the screen exists to be
    /// reused.
    #[test]
    fn a_snapshot_after_a_restore_publishes_the_restored_row() {
        let (mut emu, _write_rx) = emulator_at_a_prompt();
        let before = emu.build_snapshot();
        assert_eq!(visible_text(&before), "earlier$abc");

        assert_eq!(
            reset_terminal(&mut emu, ChildLife::Running),
            TerminalResetOutcome::Reset
        );
        let after = emu.build_snapshot();

        assert_eq!(visible_text(&after), "$abc");
        assert_ne!(
            after.row_epochs.first(),
            before.row_epochs.first(),
            "row 0 reports a content change"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_reset_that_is_held_back_restores_no_prompt() {
        use freminal_common::buffer_states::{
            ftcs::parse_ftcs_params, osc::AnsiOscType, terminal_output::TerminalOutput,
        };

        let (mut emu, _home, _write_rx) = emulator_holding_a_large_delta();
        assert_eq!(emu.internal.handler.file_transfer_hold(), InputHold::Held);
        // A prompt open on the second row, put in place directly because
        // bytes fed now would be held back too.
        let handler = &mut emu.internal.handler;
        handler.process_outputs(&[TerminalOutput::CarriageReturn, TerminalOutput::Newline]);
        let marker =
            |handler: &mut freminal_terminal_emulator::terminal_handler::TerminalHandler,
             body: &str| {
                let marker = parse_ftcs_params(body.as_bytes()).unwrap();
                handler.handle_osc(&AnsiOscType::Ftcs(marker));
            };
        marker(handler, &format!("A;aid={PROMPT_AID}"));
        handler.handle_data(b"$ ");
        marker(handler, &format!("B;aid={PROMPT_AID}"));
        handler.handle_data(b"abc");
        assert_eq!(emu.internal.handler.buffer().command_blocks().len(), 1);

        assert!(
            emu.capture_prompt_for_reset().is_none(),
            "a reset that will not take effect yet has nothing to restore"
        );
        assert_eq!(
            reset_terminal(&mut emu, ChildLife::Running),
            TerminalResetOutcome::Reset
        );

        let handler = &emu.internal.handler;
        assert_eq!(
            handler.buffer().command_blocks().len(),
            1,
            "no second block was opened"
        );
        let top = handler.buffer().screen_row_index(0).unwrap();
        assert!(
            handler.buffer().rows()[top].cells().iter().all(|cell| {
                cell.into_utf8(handler.buffer().clusters())
                    .trim()
                    .is_empty()
            }),
            "nothing was written to the top row"
        );
    }
}
