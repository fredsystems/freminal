//! Close-on-running-command guard.
//!
//! When the user attempts to close a pane, tab, or window, to quit the
//! application, or to load a layout over a window's tabs, while a shell in the
//! affected scope has a running foreground command (per OSC 133 markers), a
//! confirmation prompt lists what is running and lets the user cancel or go
//! ahead.
//!
//! This module provides:
//!
//! - The pure detection helpers ([`pane_running_command`],
//!   [`panes_with_running_commands`], [`unknown_command_panes`]) that read the
//!   latest [`TerminalSnapshot`] via the pane's `ArcSwap` without locking or
//!   mutating emulator state.
//! - The [`RunningCommandInfo`] descriptor surfaced to the prompt.
//! - The [`CloseScope`] naming what a prompt guards, and the guarded close
//!   entry points that open the window's
//!   [`ClosePrompt`](super::consent::ClosePrompt) on its consent queue. The
//!   prompt itself, and applying its answer, live in `consent`.
//!
//! "Running" means a [`CommandStatus::Running`] block that has additionally
//! received its `OSC 133 C` (output-start) marker — i.e. a command actually
//! began executing. A block that only saw `OSC 133 A` (the prompt was drawn
//! but nothing was run, then Ctrl-C) is *not* counted as running, which
//! avoids spurious "command running" prompts on an idle prompt.
//!
//! A pane whose program has ended runs nothing, whatever its last block says: a
//! shell that ends from inside a command (`exit`, `exec`, a kill) never reports
//! that command as finished, so the block stays `Running` for good.

use std::time::{Duration, SystemTime};

use freminal_common::buffer_states::command_block::{CommandBlock, CommandStatus};
use freminal_windowing::App as _;

use super::consent::ClosePrompt;
use super::layout_ops::RequestedLayout;
use super::panes::{Pane, PaneId};
use super::tab_groups::TabGroupId;
use super::tabs::TabId;

/// Information about one pane that has a running foreground command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::gui) struct RunningCommandInfo {
    /// The pane running the command.
    pub pane_id: PaneId,
    /// The tab the pane lives in (for display).
    pub tab_id: TabId,
    /// Display name of the tab (for the prompt's list).
    pub tab_name: String,
    /// A human label for the running command. Freminal's OSC 133 markers do
    /// not carry the command text, so this is the pane title when set (often
    /// the running program's name via OSC 0/2) or `"<unknown command>"`.
    pub command: String,
    /// Wall-clock time the command has been running, best-effort. `None` if
    /// the timestamp is missing or clock skew makes the math fail.
    pub elapsed: Option<Duration>,
}

/// What started a window close, as far as the close guard is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum WindowCloseOrigin {
    /// The window is closing as part of Quit All, which closes every window.
    QuitAll,
    /// Any other close of the window: its close button, the single-window
    /// Quit, or the OS.
    Window,
}

/// The close guard's answer for a window close.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum WindowCloseGuard {
    /// Nothing stops the close.
    Proceed,
    /// A running command was found; the confirmation prompt is open and the
    /// close must not happen yet.
    Vetoed,
}

/// The label used when no better command name is available.
const UNKNOWN_COMMAND: &str = "<unknown command>";

/// Returns `true` if `blocks`' most recent entry is an actually-executing
/// command (status `Running` *and* an `OSC 133 C` output-start marker seen).
///
/// Pure over the snapshot's command-block slice so it is unit-testable without
/// constructing a real [`Pane`].
fn blocks_have_running_command(blocks: &[CommandBlock]) -> bool {
    blocks
        .last()
        .is_some_and(|b| b.status() == CommandStatus::Running && b.output_start_row.is_some())
}

/// Returns `true` if `blocks` is empty — the pane has never received an OSC 133
/// prompt marker, so its command status is unknown.
const fn blocks_are_unknown(blocks: &[CommandBlock]) -> bool {
    blocks.is_empty()
}

/// Compute the elapsed runtime of the most recent (running) block in `blocks`,
/// measured from its execution start (`OSC 133 C`) to `now`.
fn running_elapsed(blocks: &[CommandBlock], now: SystemTime) -> Option<Duration> {
    let last = blocks.last()?;
    let anchor = last.executed_at.unwrap_or(last.started_at);
    now.duration_since(anchor).ok()
}

/// What closing a pane would interrupt, as far as its markers tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaneCommand {
    /// Nothing: the shell waits at a prompt, or the pane's program has ended.
    Nothing,
    /// A command that is executing.
    Running,
    /// The program has never sent an OSC 133 prompt marker, so nobody can tell.
    Unknown,
}

/// What closing `pane` would interrupt.
///
/// Reads the pane's latest snapshot via `ArcSwap` (lock-free).
fn pane_command(pane: &Pane) -> PaneCommand {
    if pane.ended.is_some() {
        return PaneCommand::Nothing;
    }
    let snap = pane.arc_swap.load();
    if blocks_have_running_command(&snap.command_blocks) {
        PaneCommand::Running
    } else if blocks_are_unknown(&snap.command_blocks) {
        PaneCommand::Unknown
    } else {
        PaneCommand::Nothing
    }
}

/// Build a [`RunningCommandInfo`] for `pane` if it has a running command.
///
/// Reads the pane's latest snapshot via `ArcSwap` (lock-free). Returns `None`
/// when the pane has no actively-running command.
pub(in crate::gui) fn pane_running_command(
    pane: &Pane,
    tab_id: TabId,
    tab_name: &str,
) -> Option<RunningCommandInfo> {
    if pane_command(pane) != PaneCommand::Running {
        return None;
    }

    let command = if pane.title.trim().is_empty() {
        UNKNOWN_COMMAND.to_owned()
    } else {
        pane.title.clone()
    };

    Some(RunningCommandInfo {
        pane_id: pane.id,
        tab_id,
        tab_name: tab_name.to_owned(),
        command,
        elapsed: running_elapsed(&pane.arc_swap.load().command_blocks, SystemTime::now()),
    })
}

/// Returns `true` if `pane`'s program runs and has never sent an OSC 133 prompt
/// marker (its command status is unknown). Used when `[close_guard] unknown_blocks = true`.
pub(in crate::gui) fn pane_is_unknown(pane: &Pane) -> bool {
    pane_command(pane) == PaneCommand::Unknown
}

/// Collect the running (and optionally unknown) commands across `panes`, all
/// of which belong to the tab identified by `tab_id` / `tab_name`.
///
/// `unknown_blocks` mirrors `[close_guard] unknown_blocks`: when `true`, a
/// pane that has never seen an OSC 133 prompt also blocks close and is listed
/// with the `"<unknown command>"` label.
pub(in crate::gui) fn gather_tab_running(
    panes: &[&Pane],
    tab_id: TabId,
    tab_name: &str,
    unknown_blocks: bool,
) -> Vec<RunningCommandInfo> {
    let mut out = Vec::new();
    for pane in panes {
        if let Some(info) = pane_running_command(pane, tab_id, tab_name) {
            out.push(info);
        } else if unknown_blocks && pane_is_unknown(pane) {
            out.push(RunningCommandInfo {
                pane_id: pane.id,
                tab_id,
                tab_name: tab_name.to_owned(),
                command: UNKNOWN_COMMAND.to_owned(),
                elapsed: None,
            });
        }
    }
    out
}

/// What close action a close prompt is guarding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::gui) enum CloseScope {
    /// Close this pane: the one focused when the prompt opened.
    ///
    /// Tabs and panes are named by id, never by position or focus, both of
    /// which can change while the prompt is open. A confirmation for one that
    /// has gone does nothing.
    Pane(PaneId),
    /// Close this tab.
    Tab(TabId),
    /// Close every tab of a tab group.
    ///
    /// The prompt names the tabs the user was told would close, and a
    /// confirmation closes those that still exist, whichever group they are
    /// in by then: a tab that joined the group while the prompt was open was
    /// not covered by it and stays, and one that left it was covered and
    /// closes.
    Group {
        /// The group the prompt was opened for, for its text.
        id: TabGroupId,
        /// The tabs the group held when the prompt opened, in tab order.
        tabs: Vec<TabId>,
    },
    /// Close this window (and, if it is the last, quit).
    Window,
    /// Close this window, which owns an open Settings modal with unsaved
    /// edits. Distinct from `Window` because it guards on
    /// unsaved config edits rather than a running foreground command, and
    /// resolving it also tears down the settings OS window.
    WindowUnsavedSettings,
    /// Replace every tab of this window with this layout, held as it was read
    /// when the prompt opened: confirming loads that, whatever has become of
    /// its file since.
    LoadLayout(RequestedLayout),
}

impl CloseScope {
    /// Whether confirming a prompt of this scope closes the window itself.
    pub(in crate::gui) const fn closes_window(&self) -> bool {
        match self {
            Self::Window | Self::WindowUnsavedSettings => true,
            Self::Pane(_) | Self::Tab(_) | Self::Group { .. } | Self::LoadLayout(_) => false,
        }
    }
}

// ---------------------------------------------------------------------------
//  Orchestration (FreminalGui methods)
// ---------------------------------------------------------------------------

impl super::FreminalGui {
    /// Gather running commands across one tab (by index), honoring config.
    /// Returns an empty vec when the guard is disabled or nothing is running.
    fn gather_running_for_tab(
        &self,
        win: &super::window::PerWindowState,
        tab_index: usize,
    ) -> Vec<RunningCommandInfo> {
        if !self.config.close_guard.enabled {
            return Vec::new();
        }
        let Some(tab) = win.tabs.iter().nth(tab_index) else {
            return Vec::new();
        };
        let tab_name = tab
            .display_name(
                self.config.tab_title.policy,
                &self.config.tab_title.separator,
            )
            .into_owned();
        let panes = tab.pane_tree.iter_panes().unwrap_or_default();
        gather_tab_running(
            &panes,
            tab.id,
            &tab_name,
            self.config.close_guard.unknown_blocks,
        )
    }

    /// Gather running commands across every tab in the window.
    fn gather_running_for_window(
        &self,
        win: &super::window::PerWindowState,
    ) -> Vec<RunningCommandInfo> {
        if !self.config.close_guard.enabled {
            return Vec::new();
        }
        let mut out = Vec::new();
        for index in 0..win.tabs.tab_count() {
            out.extend(self.gather_running_for_tab(win, index));
        }
        out
    }

    /// Gather the running command in the active tab's focused pane only.
    fn gather_running_for_focused_pane(
        &self,
        win: &super::window::PerWindowState,
    ) -> Vec<RunningCommandInfo> {
        if !self.config.close_guard.enabled {
            return Vec::new();
        }
        let tab = win.tabs.active_tab();
        let tab_name = tab
            .display_name(
                self.config.tab_title.policy,
                &self.config.tab_title.separator,
            )
            .into_owned();
        let target = tab.active_pane;
        let Ok(panes) = tab.pane_tree.iter_panes() else {
            return Vec::new();
        };
        let Some(pane) = panes.iter().find(|p| p.id == target) else {
            return Vec::new();
        };
        pane_running_command(pane, tab.id, &tab_name).map_or_else(
            || {
                if self.config.close_guard.unknown_blocks && pane_is_unknown(pane) {
                    vec![RunningCommandInfo {
                        pane_id: pane.id,
                        tab_id: tab.id,
                        tab_name,
                        command: UNKNOWN_COMMAND.to_owned(),
                        elapsed: None,
                    }]
                } else {
                    Vec::new()
                }
            },
            |info| vec![info],
        )
    }

    /// Close the focused pane, guarding on running commands.  When a running
    /// command is present, opens the confirmation prompt and suspends the
    /// close; otherwise closes immediately.
    pub(in crate::gui) fn guarded_close_pane(
        &self,
        ui: &egui::Ui,
        win: &mut super::window::PerWindowState,
    ) {
        let running = self.gather_running_for_focused_pane(win);
        let target = win.tabs.active_tab().active_pane;
        if running.is_empty() {
            Self::close_pane(ui, win, target);
        } else {
            win.consent.open_close(ClosePrompt {
                scope: CloseScope::Pane(target),
                running,
            });
        }
    }

    /// Close the tab at `index`, guarding on running commands.
    pub(in crate::gui) fn guarded_close_tab(
        &self,
        win: &mut super::window::PerWindowState,
        index: usize,
    ) {
        // The window's only tab is never closed, so asking about its running
        // commands would offer a confirmation that does nothing.
        if win.tabs.tab_count() <= 1 {
            return;
        }
        let running = self.gather_running_for_tab(win, index);
        if running.is_empty() {
            win.close_tab(index);
        } else if let Some(tab) = win.tabs.iter().nth(index) {
            let scope = CloseScope::Tab(tab.id);
            win.consent.open_close(ClosePrompt { scope, running });
        }
    }

    /// Close every tab of group `id`, guarding on running commands.
    ///
    /// One prompt covers the running commands of every pane in the group's
    /// tabs. Nothing happens for a group that does not exist, or one that
    /// holds every tab of the window: closing it would close the window, and
    /// the window has its own close.
    pub(in crate::gui) fn guarded_close_group(
        &self,
        win: &mut super::window::PerWindowState,
        id: TabGroupId,
    ) {
        let Some(range) = win.tabs.group_tab_indices(id) else {
            return;
        };
        if range.len() >= win.tabs.tab_count() {
            return;
        }
        let tabs: Vec<TabId> = win
            .tabs
            .iter()
            .filter(|tab| tab.group() == Some(id))
            .map(|tab| tab.id)
            .collect();
        let running: Vec<RunningCommandInfo> = range
            .flat_map(|index| self.gather_running_for_tab(win, index))
            .collect();
        if running.is_empty() {
            win.close_group(id);
        } else {
            win.consent.open_close(ClosePrompt {
                scope: CloseScope::Group { id, tabs },
                running,
            });
        }
    }

    /// Load a layout the user asked for into `win`, guarding on running
    /// commands: a layout replaces every tab of the window.
    ///
    /// A layout whose first window has no tabs replaces none, so it is loaded
    /// without asking.
    pub(in crate::gui) fn guarded_load_layout(
        &mut self,
        win: &mut super::window::PerWindowState,
        request: RequestedLayout,
    ) {
        let replaces_tabs = request
            .layout
            .layout
            .windows
            .first()
            .is_some_and(|window| !window.tabs.is_empty());
        let running = if replaces_tabs {
            self.gather_running_for_window(win)
        } else {
            Vec::new()
        };
        if running.is_empty() {
            self.load_requested_layout(request);
        } else {
            win.consent.open_close(ClosePrompt {
                scope: CloseScope::LoadLayout(request),
                running,
            });
        }
    }

    /// Returns the running commands across the whole window for a window-close
    /// guard.  Empty when the guard is disabled or nothing is running.
    pub(in crate::gui) fn window_close_running(
        &self,
        win: &super::window::PerWindowState,
    ) -> Vec<RunningCommandInfo> {
        self.gather_running_for_window(win)
    }

    /// Withdraw the question about losing unsaved settings from `win`, the
    /// window `window_id`, once it has no Settings window any more: the edit
    /// was saved or dropped there while the question waited.
    ///
    /// Left in place it would say something false, keep a window whose last
    /// program ended from closing, and, confirmed later, discard an edit made
    /// since from another window.
    ///
    /// Settings being open with nothing unsaved is not enough. A value dragged
    /// past the saved one matches it for a moment, and closing the window then
    /// would take Settings away under the user's hand.
    fn withdraw_settled_settings_question(
        &self,
        window_id: freminal_windowing::WindowId,
        win: &mut super::window::PerWindowState,
    ) {
        if self.settings_owner != Some(window_id) || !self.settings_modal.is_open {
            win.consent.withdraw_unsaved_settings_close();
        }
    }

    /// Close the dead panes of `win`, the window `window_id`, and say whether
    /// the window must close too. Every pass over a window goes through here,
    /// so a close question whose reason has gone never outlives it.
    pub(in crate::gui) fn close_ended_panes(
        &mut self,
        window_id: freminal_windowing::WindowId,
        win: &mut super::window::PerWindowState,
    ) -> super::frame_drain::DeadPaneOutcome {
        self.withdraw_settled_settings_question(window_id, win);
        super::app_impl::close_dead_panes_and_record_visibility(win, &mut self.restored_session)
    }

    /// Run the close-on-running-command guard for closing window `window_id`.
    ///
    /// A window the user already confirmed a force close for proceeds, and
    /// the confirmation is consumed. A window closing as part of Quit All
    /// proceeds without a check when `[close_guard] guard_app_quit` is off:
    /// Quit All is the application quit that option governs. Every other
    /// close, the single-window Quit included (it closes only its own
    /// window), is a window close and stays guarded. When the guard finds a
    /// running command it opens the window's confirmation prompt and vetoes
    /// the close; the prompt's Force Close re-issues it.
    pub(in crate::gui) fn guard_window_close(
        &mut self,
        window_id: freminal_windowing::WindowId,
        origin: WindowCloseOrigin,
    ) -> WindowCloseGuard {
        if self.force_close_windows.remove(&window_id) {
            return WindowCloseGuard::Proceed;
        }
        if origin == WindowCloseOrigin::QuitAll && !self.config.close_guard.guard_app_quit {
            return WindowCloseGuard::Proceed;
        }
        // A program may have ended since the window's last pass, and an ended
        // one is no reason to refuse.
        if let Some(win) = self.windows.get_mut(&window_id) {
            for tab in win.tabs.iter_mut() {
                for pane in tab.pane_tree.iter_panes_mut().into_iter().flatten() {
                    // The window's next pass closes the pane, if it has one.
                    let _ = pane.poll_exit();
                }
            }
        }
        let Some(win) = self.windows.get(&window_id) else {
            return WindowCloseGuard::Proceed;
        };
        let running = self.window_close_running(win);
        if running.is_empty() {
            return WindowCloseGuard::Proceed;
        }
        if let Some(win) = self.windows.get_mut(&window_id) {
            win.consent.open_close(ClosePrompt {
                scope: CloseScope::Window,
                running,
            });
        }
        WindowCloseGuard::Vetoed
    }

    /// Handle a `QuitAll` request: close every open window,
    /// having first snapshotted the complete multi-window session topology
    /// exactly once.
    ///
    /// Closing windows one at a time let each earlier close remove itself
    /// from `self.windows` before the "auto-save when I'm the last window"
    /// check in `on_close_requested` ran, so only the last-closed window's
    /// topology ever survived into `last_session.toml`. This saves the full
    /// topology up front instead — `current_window` is the window whose
    /// `update()` this runs inside, which `self.windows` does not currently
    /// contain (see `build_layout`'s doc comment), so it is passed
    /// separately — then seeds `quit_all_pending` with every window in this
    /// batch (including `current_window_id`) so `on_close_requested`'s
    /// per-window check does not re-fire for any of them and overwrite the
    /// correct save with a shrinking one as the batch proceeds. See
    /// `quit_all_pending`'s doc comment for why membership, not a sticky
    /// flag, is what lets a vetoed window's later, independent close still
    /// auto-save correctly.
    ///
    /// Every *other* open window (including an open Settings window) is
    /// closed here, synchronously, through the same `on_close_requested`
    /// guard a normal OS close uses — a running foreground command or
    /// unsaved settings edit still opens its confirmation prompt instead of
    /// being silently discarded. A vetoed window's prompt needs a repaint to
    /// appear, since this is not that window's own render pass.
    ///
    /// `current_window` itself is asked to close via
    /// `ViewportCommand::Close` so it goes through the ordinary
    /// winit-driven close path once `update()` returns — the same path the
    /// single-window "Quit" menu item already uses — rather than being
    /// closed directly here where `self.windows` does not yet contain it.
    pub(in crate::gui) fn quit_all_windows(
        &mut self,
        ctx: &egui::Context,
        current_window_id: freminal_windowing::WindowId,
        current_window: &super::window::PerWindowState,
        handle: &freminal_windowing::WindowHandle<'_>,
    ) {
        self.maybe_auto_save_session(Some(current_window));

        let other_window_ids: Vec<_> = self.windows.keys().copied().collect();
        tracing::debug!(
            "QuitAll: invoked from window {current_window_id:?}; other windows in self.windows: {other_window_ids:?}"
        );
        self.quit_all_pending
            .extend(other_window_ids.iter().copied());
        self.quit_all_pending.insert(current_window_id);

        for wid in other_window_ids {
            if self.on_close_requested(wid) {
                tracing::debug!("QuitAll: queueing close for window {wid:?}");
                handle.close_window(wid);
            } else {
                tracing::debug!("QuitAll: window {wid:?} vetoed its close; repainting it");
                // Vetoed: `on_close_requested` opened that window's own
                // close-guard (or unsaved-settings) prompt in place. Wake it
                // so the prompt actually renders.
                handle.request_repaint(wid);
            }
        }

        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::command_block::CommandBlock;
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_common::buffer_states::row_number::RowNumber;

    /// A block in the `Running` state that has executed (saw `C`).
    fn running_executed() -> CommandBlock {
        let mut b = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("aid"));
        b.output_start_row = Some(RowNumber::new(1));
        b.executed_at = Some(SystemTime::now());
        b
    }

    /// A block that saw only `A` (prompt drawn, nothing executed).
    fn running_not_executed() -> CommandBlock {
        CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("aid"))
    }

    /// A finished, successful block.
    fn finished_success() -> CommandBlock {
        let mut b = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("aid"));
        b.output_start_row = Some(RowNumber::new(1));
        b.executed_at = Some(SystemTime::now());
        b.end_row = Some(RowNumber::new(2));
        b.exit_code = Some(0);
        b.finished_at = Some(SystemTime::now());
        b
    }

    #[test]
    fn no_blocks_means_no_running_command() {
        assert!(!blocks_have_running_command(&[]));
    }

    #[test]
    fn executing_block_is_running() {
        assert!(blocks_have_running_command(&[running_executed()]));
    }

    #[test]
    fn prompt_only_block_is_not_running() {
        // A→(Ctrl-C) with no C must NOT count as a running command, so the
        // user is not nagged on an idle prompt.
        assert!(!blocks_have_running_command(&[running_not_executed()]));
    }

    #[test]
    fn finished_block_is_not_running() {
        assert!(!blocks_have_running_command(&[finished_success()]));
    }

    #[test]
    fn only_the_most_recent_block_matters() {
        // An earlier running block followed by a finished block ⇒ not running.
        let blocks = vec![running_executed(), finished_success()];
        assert!(!blocks_have_running_command(&blocks));
        // A finished block followed by a running one ⇒ running.
        let blocks = vec![finished_success(), running_executed()];
        assert!(blocks_have_running_command(&blocks));
    }

    #[test]
    fn empty_blocks_are_unknown() {
        assert!(blocks_are_unknown(&[]));
        assert!(!blocks_are_unknown(&[finished_success()]));
        assert!(!blocks_are_unknown(&[running_executed()]));
    }

    #[test]
    fn running_elapsed_measures_from_execution_start() {
        let mut b = running_executed();
        let start = SystemTime::now() - Duration::from_secs(5);
        b.executed_at = Some(start);
        let now = start + Duration::from_secs(5);
        let elapsed = running_elapsed(&[b], now).expect("elapsed");
        assert_eq!(elapsed.as_secs(), 5);
    }

    #[test]
    fn running_elapsed_falls_back_to_started_at() {
        let mut b = running_executed();
        let start = SystemTime::now() - Duration::from_secs(3);
        b.started_at = start;
        b.executed_at = None;
        let now = start + Duration::from_secs(3);
        let elapsed = running_elapsed(&[b], now).expect("elapsed");
        assert_eq!(elapsed.as_secs(), 3);
    }

    #[test]
    fn running_elapsed_none_for_empty() {
        assert!(running_elapsed(&[], SystemTime::now()).is_none());
    }

    /// An app with one window whose only pane has never seen an OSC 133
    /// marker, and a close guard that counts such a pane as running.
    fn app_guarding_unknown_panes(guard_app_quit: GuardAppQuit) -> super::super::FreminalGui {
        let mut config = freminal_common::config::Config::default();
        config.close_guard.unknown_blocks = true;
        config.close_guard.guard_app_quit = guard_app_quit == GuardAppQuit::On;
        super::super::test_support::gui_with_windows(&config, &[1]).0
    }

    /// The `[close_guard] guard_app_quit` setting a test runs with.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum GuardAppQuit {
        On,
        Off,
    }

    fn window() -> freminal_windowing::WindowId {
        freminal_windowing::WindowId::for_test(1)
    }

    /// The close prompt shown on the window, if any.
    fn queued_close(gui: &mut super::super::FreminalGui) -> Option<ClosePrompt> {
        let consent = &mut gui.windows.get_mut(&window())?.consent;
        // A prompt is taken only once it has been drawn.
        super::super::consent::headless_frame(consent, &egui::Context::default(), Vec::new());
        match consent.take_shown_close()? {
            super::super::consent::ConsentRequest::Close(prompt) => Some(prompt),
            super::super::consent::ConsentRequest::Broadcast(_)
            | super::super::consent::ConsentRequest::Paste(_)
            | super::super::consent::ConsentRequest::Protocol(_) => None,
        }
    }

    #[test]
    fn a_vetoed_close_while_a_paste_prompt_is_shown_shows_the_close_prompt() {
        let mut gui = app_guarding_unknown_panes(GuardAppQuit::On);
        let target = super::super::paste_guard::PasteTarget {
            tab_id: TabId::first(),
            pane_id: PaneId::first(),
        };
        let analysis = super::super::paste_guard::PasteAnalysis::Multiline {
            line_count: 2,
            byte_count: 3,
        };
        if let Some(win) = gui.windows.get_mut(&window()) {
            win.consent
                .open_paste(super::super::consent::PastePrompt::new(
                    "a\nb".to_owned(),
                    analysis,
                    target,
                ));
        }

        assert_eq!(
            gui.guard_window_close(window(), WindowCloseOrigin::Window),
            WindowCloseGuard::Vetoed
        );

        assert_eq!(
            queued_close(&mut gui).map(|prompt| prompt.scope),
            Some(CloseScope::Window),
            "the close prompt is the one shown"
        );
    }

    #[test]
    fn quit_all_skips_the_guard_when_guard_app_quit_is_off() {
        let mut gui = app_guarding_unknown_panes(GuardAppQuit::Off);
        assert_eq!(
            gui.guard_window_close(window(), WindowCloseOrigin::QuitAll),
            WindowCloseGuard::Proceed
        );
        assert!(queued_close(&mut gui).is_none());
    }

    #[test]
    fn quit_all_is_guarded_when_guard_app_quit_is_on() {
        let mut gui = app_guarding_unknown_panes(GuardAppQuit::On);
        assert_eq!(
            gui.guard_window_close(window(), WindowCloseOrigin::QuitAll),
            WindowCloseGuard::Vetoed
        );
        assert_eq!(
            queued_close(&mut gui).map(|prompt| prompt.scope),
            Some(CloseScope::Window)
        );
    }

    #[test]
    fn a_window_close_is_guarded_whatever_guard_app_quit_says() {
        for setting in [GuardAppQuit::On, GuardAppQuit::Off] {
            let mut gui = app_guarding_unknown_panes(setting);
            assert_eq!(
                gui.guard_window_close(window(), WindowCloseOrigin::Window),
                WindowCloseGuard::Vetoed,
                "{setting:?}"
            );
            assert_eq!(
                queued_close(&mut gui).map(|prompt| prompt.scope),
                Some(CloseScope::Window),
                "{setting:?}"
            );
        }
    }

    #[test]
    fn a_confirmed_force_close_proceeds_once() {
        let mut gui = app_guarding_unknown_panes(GuardAppQuit::On);
        gui.force_close_windows.insert(window());
        assert_eq!(
            gui.guard_window_close(window(), WindowCloseOrigin::Window),
            WindowCloseGuard::Proceed
        );
        assert_eq!(
            gui.guard_window_close(window(), WindowCloseOrigin::Window),
            WindowCloseGuard::Vetoed
        );
    }

    /// An app and its one window of `tabs` tabs, the close guard enabled and
    /// the first tab's pane running a command.
    fn app_running_in_first_tab(
        tabs: u64,
    ) -> (
        super::super::FreminalGui,
        super::super::window::PerWindowState,
    ) {
        let mut config = freminal_common::config::Config::default();
        config.close_guard.enabled = true;
        let mut gui = super::super::test_support::gui_with_windows(&config, &[tabs]).0;
        let win = gui
            .windows
            .remove(&window())
            .unwrap_or_else(|| panic!("window 1 exists"));
        let pane = win
            .tabs
            .iter()
            .next()
            .and_then(super::super::tabs::Tab::active_pane)
            .unwrap_or_else(|| panic!("the first tab has a pane"));
        let mut snapshot = (**pane.arc_swap.load()).clone();
        snapshot.command_blocks = vec![running_executed()].into();
        pane.arc_swap.store(std::sync::Arc::new(snapshot));
        (gui, win)
    }

    #[test]
    fn closing_the_only_tab_opens_no_prompt_and_keeps_the_tab() {
        let (gui, mut win) = app_running_in_first_tab(1);

        gui.guarded_close_tab(&mut win, 0);

        assert!(!win.consent.is_open(), "nothing to confirm");
        assert_eq!(win.tabs.tab_count(), 1);
    }

    #[test]
    fn closing_one_of_two_tabs_with_a_running_command_opens_the_prompt() {
        let (gui, mut win) = app_running_in_first_tab(2);

        gui.guarded_close_tab(&mut win, 0);

        assert!(win.consent.is_open());
        assert_eq!(win.tabs.tab_count(), 2, "nothing closes before an answer");
    }

    /// Closing the window through the windowing layer's close request, the
    /// path Quit All and every OS close take.
    fn close_through_on_close_requested(gui: &mut super::super::FreminalGui) -> bool {
        use freminal_windowing::App as _;
        gui.on_close_requested(window())
    }

    #[test]
    fn a_quit_all_window_closes_without_asking_when_guard_app_quit_is_off() {
        let mut gui = app_guarding_unknown_panes(GuardAppQuit::Off);
        gui.quit_all_pending.insert(window());

        assert!(
            close_through_on_close_requested(&mut gui),
            "the close proceeds"
        );
        assert!(!gui.windows.contains_key(&window()), "the window is gone");
    }

    #[test]
    fn the_same_window_outside_quit_all_is_vetoed_when_guard_app_quit_is_off() {
        let mut gui = app_guarding_unknown_panes(GuardAppQuit::Off);

        assert!(
            !close_through_on_close_requested(&mut gui),
            "the close is vetoed"
        );
        assert_eq!(
            queued_close(&mut gui).map(|prompt| prompt.scope),
            Some(CloseScope::Window),
            "the confirmation prompt is queued"
        );
    }
}

#[cfg(test)]
mod last_pane_tests {
    //! Closing a window whose last program has ended, and refusing to: every
    //! test takes the two steps the app takes, a pass that polls the panes and,
    //! when it asks for the window to close, the close request it leads to.

    use std::sync::Arc;
    #[cfg(unix)]
    use std::sync::Mutex;
    use std::time::Instant;

    use crossbeam_channel::Sender;
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_common::buffer_states::row_number::RowNumber;
    #[cfg(unix)]
    use freminal_common::buffer_states::tchar::TChar;
    use freminal_common::config::Config;
    use freminal_notify::PlainSink;
    #[cfg(unix)]
    use freminal_terminal_emulator::io::{InputEvent, ScrollTarget, SelectionShape};
    #[cfg(unix)]
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::WindowId;

    use super::*;
    use crate::gui::FreminalGui;
    use crate::gui::consent::{ConsentOutcome, ConsentRequest, headless_frame};
    use crate::gui::pane_exit::{ChildInput, PaneDeath};
    use crate::gui::panes::{PaneInputGate, PaneLife};
    #[cfg(unix)]
    use crate::gui::renderer::WindowPostRenderer;
    use crate::gui::test_support::{RecordingSink, gui_with_windows, pane_mut};

    /// What a pane's markers say when its program ends.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Markers {
        /// The shell ended from inside a command, as `exit` does in bash and
        /// zsh: the command started and never finished.
        OpenCommand,
        /// No marker was ever sent.
        Absent,
    }

    fn window() -> WindowId {
        WindowId::for_test(1)
    }

    /// An app with one window of `tabs` tabs, each pane saying `markers`, and
    /// per pane its id and the sender that reports its program's end.
    fn app(
        config: &Config,
        tabs: u64,
        markers: Markers,
    ) -> (FreminalGui, Vec<(PaneId, Sender<PaneDeath>)>) {
        let (mut gui, panes) = gui_with_windows(config, &[tabs]);
        let panes = panes[0]
            .iter()
            .map(|(id, _)| {
                let (death_tx, death_rx) = crossbeam_channel::bounded(1);
                let pane = pane_mut(&mut gui, window(), *id);
                pane.pty_dead_rx = death_rx;
                pane.child_pid = Some(4242);
                if markers == Markers::OpenCommand {
                    let mut block =
                        CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("a"));
                    block.output_start_row = Some(RowNumber::new(1));
                    let mut snapshot = (**pane.arc_swap.load()).clone();
                    snapshot.command_blocks = vec![block].into();
                    pane.arc_swap.store(Arc::new(snapshot));
                }
                (*id, death_tx)
            })
            .collect();
        (gui, panes)
    }

    fn guarded() -> Config {
        let mut config = Config::default();
        config.close_guard.enabled = true;
        config
    }

    fn end(death: &Sender<PaneDeath>) {
        death
            .send(PaneDeath::Closed(ChildInput::Received))
            .expect("the pane listens for its program's end");
    }

    /// Give the window an open Settings window with an edit nobody applied.
    fn edit_settings(gui: &mut FreminalGui) {
        let config = gui.config.clone();
        gui.settings_modal.open_with_unsaved_edit(&config);
        gui.settings_owner = Some(window());
        assert!(gui.settings_modal.has_unsaved_changes(), "setup");
    }

    /// What came of one pass.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Pass {
        /// The window asked for no close, so a frame draws it.
        Drawn,
        /// The window asked to close and did.
        Closed,
        /// The window asked to close and was refused, so nothing was drawn.
        Refused,
    }

    fn pass(gui: &mut FreminalGui) -> Pass {
        let host = RecordingSink::default();
        gui.withheld_frame_pass(window(), None, &host, Instant::now(), |_| {
            PlainSink::nowhere()
        });
        if host.close_requests().is_empty() {
            Pass::Drawn
        } else if gui.on_close_requested(window()) {
            Pass::Closed
        } else {
            Pass::Refused
        }
    }

    /// Draw the window's prompt twice, as it is never answered by the frame
    /// that first shows it, press `key` in the second, and apply the answer.
    fn press(gui: &mut FreminalGui, key: egui::Key, modifiers: egui::Modifiers) -> ConsentOutcome {
        let mut win = gui.windows.remove(&window()).expect("the window exists");
        let ctx = egui::Context::default();
        headless_frame(&mut win.consent, &ctx, Vec::new());
        let event = egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let outcome = headless_frame(&mut win.consent, &ctx, vec![event]);
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            gui.apply_consent_outcome(&outcome, &mut win, ui, window());
        });
        // No painter here: defuse the `TexturesDelta` drop-bomb.
        full_output.textures_delta.clear();
        gui.windows.insert(window(), win);
        outcome
    }

    /// End the Settings session with nothing left unsaved.
    fn settle_settings(gui: &mut FreminalGui) {
        gui.settings_modal.is_open = false;
        gui.settings_owner = None;
    }

    #[test]
    fn a_shell_that_ends_inside_a_command_closes_its_window() {
        let (mut gui, panes) = app(&guarded(), 1, Markers::OpenCommand);
        assert!(
            !gui.on_close_requested(window()),
            "setup: the guard refuses while the program runs"
        );
        let (mut gui_idle, panes_idle) = app(&guarded(), 1, Markers::OpenCommand);

        end(&panes[0].1);
        end(&panes_idle[0].1);

        assert_eq!(pass(&mut gui_idle), Pass::Closed);
        assert_eq!(
            pass(&mut gui),
            Pass::Closed,
            "the question whether to end the command is withdrawn with it"
        );
        assert!(gui.windows.is_empty());
    }

    #[test]
    fn an_ended_program_without_markers_closes_its_window_when_unknown_panes_are_guarded() {
        let mut config = guarded();
        config.close_guard.unknown_blocks = true;
        let (mut gui, panes) = app(&config, 1, Markers::Absent);
        assert!(!gui.on_close_requested(window()), "setup: guarded");

        end(&panes[0].1);

        assert_eq!(pass(&mut gui), Pass::Closed);
    }

    #[test]
    fn the_last_of_two_tabs_closes_the_window() {
        let (mut gui, panes) = app(&guarded(), 2, Markers::OpenCommand);

        end(&panes[1].1);
        assert_eq!(pass(&mut gui), Pass::Drawn, "one tab is left");
        assert_eq!(gui.windows[&window()].tabs.tab_count(), 1);

        end(&panes[0].1);
        assert_eq!(pass(&mut gui), Pass::Closed);
    }

    #[test]
    fn an_ended_program_does_not_excuse_one_that_runs() {
        let (mut gui, panes) = app(&guarded(), 2, Markers::OpenCommand);
        pane_mut(&mut gui, window(), panes[1].0).ended = Some(ChildInput::Received);

        assert!(!gui.on_close_requested(window()), "the close is refused");

        let ConsentOutcome::Cancelled(ConsentRequest::Close(prompt)) =
            press(&mut gui, egui::Key::Escape, egui::Modifiers::NONE)
        else {
            panic!("a close prompt is shown");
        };
        let listed: Vec<PaneId> = prompt.running.iter().map(|info| info.pane_id).collect();
        assert_eq!(listed, [panes[0].0], "only the running one is listed");
    }

    /// An app whose only program has just ended while Settings holds an edit,
    /// after the pass whose close was refused for it.
    fn refused_for_settings() -> (FreminalGui, PaneId) {
        let (mut gui, panes) = app(&guarded(), 1, Markers::OpenCommand);
        edit_settings(&mut gui);
        end(&panes[0].1);
        assert_eq!(pass(&mut gui), Pass::Refused, "the edit would be lost");
        (gui, panes[0].0)
    }

    #[test]
    fn a_refused_close_leaves_the_window_drawn_until_it_is_answered() {
        let (mut gui, pane) = refused_for_settings();

        for n in 0..3 {
            assert_eq!(pass(&mut gui), Pass::Drawn, "pass {n}");
        }

        assert!(gui.windows[&window()].consent.has_window_close());
        let pane = pane_mut(&mut gui, window(), pane);
        assert_eq!(pane.child_pid, None, "the reaped pid may be reused");
    }

    #[test]
    fn declining_the_close_keeps_the_ended_pane_until_the_next_key() {
        let (mut gui, pane) = refused_for_settings();
        assert_eq!(pass(&mut gui), Pass::Drawn);

        let outcome = press(&mut gui, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(matches!(outcome, ConsentOutcome::Cancelled(_)));
        settle_settings(&mut gui);
        for n in 0..3 {
            assert_eq!(pass(&mut gui), Pass::Drawn, "pass {n}");
        }
        assert!(!gui.windows[&window()].consent.is_open(), "not asked again");
        assert_eq!(pane_mut(&mut gui, window(), pane).life, PaneLife::Held);

        assert_eq!(
            pane_mut(&mut gui, window(), pane).gate_input(),
            PaneInputGate::CloseHeldPane
        );
        assert_eq!(pass(&mut gui), Pass::Closed);
    }

    /// Put a pane over a real `/bin/sh` running `script` in the place of
    /// `pane`.
    #[cfg(unix)]
    fn run_script_in(gui: &mut FreminalGui, pane: PaneId, script: &str) {
        let slot = pane_mut(gui, window(), pane);
        *slot = Pane::from_channels(
            pane,
            crate::gui::pty::script_pane::spawn_script(script),
            Arc::new(Mutex::new(WindowPostRenderer::new())),
            "script".to_owned(),
            crate::gui::pane_preset::PanePreset::default(),
        );
    }

    /// Repeat `step` until it returns something.
    #[cfg(unix)]
    fn eventually<T>(what: &str, mut step: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(done) = step() {
                return done;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[cfg(unix)]
    fn screen(snap: &TerminalSnapshot) -> Vec<String> {
        text_rows(&snap.visible_chars)
    }

    /// The rows of `chars`, without the blanks at their ends.
    #[cfg(unix)]
    fn text_rows(chars: &[TChar]) -> Vec<String> {
        let text: String = chars
            .iter()
            .map(|c| match c {
                TChar::Ascii(byte) => char::from(*byte),
                TChar::NewLine => '\n',
                _ => ' ',
            })
            .collect();
        text.lines().map(|row| row.trim_end().to_owned()).collect()
    }

    /// The pane kept by declining the close is a held one: it says how the
    /// program ended and still scrolls, searches, copies and reflows. Its
    /// thread goes with it.
    #[cfg(unix)]
    #[test]
    fn a_kept_pane_can_still_be_read_and_leaves_no_thread_when_it_goes() {
        const WIDE: usize = 100;

        let (mut gui, panes) = app(&guarded(), 1, Markers::Absent);
        let pane = panes[0].0;
        let script = format!("seq 1 200; printf '%0{WIDE}d\\n' 7; exit 3");
        run_script_in(&mut gui, pane, &script);
        let thread = Arc::downgrade(&pane_mut(&mut gui, window(), pane).arc_swap);
        edit_settings(&mut gui);
        eventually("the refused close", || {
            (pass(&mut gui) == Pass::Refused).then_some(())
        });
        assert_eq!(pass(&mut gui), Pass::Drawn);
        press(&mut gui, egui::Key::Escape, egui::Modifiers::NONE);

        let kept = pane_mut(&mut gui, window(), pane);
        let shown = eventually("the exit line", || {
            let snap = kept.arc_swap.load_full();
            screen(&snap)
                .iter()
                .any(|row| row == "[process exited with status 3]")
                .then_some(snap)
        });
        assert!(!screen(&shown).contains(&"1".to_owned()), "scrolled off");

        kept.input_tx
            .send(InputEvent::ScrollView {
                target: ScrollTarget::TopRow {
                    row: shown.row_base,
                    numbered_in: shown.reflow_latest,
                    history: shown.history_epoch,
                },
                extra_rows: 0,
            })
            .expect("the thread serves the kept pane");
        eventually("the top of the history", || {
            (screen(&kept.arc_swap.load()).first()? == "1").then_some(())
        });

        kept.input_tx
            .send(InputEvent::RequestSearchBuffer)
            .expect("the thread serves the kept pane");
        let corpus = kept
            .search_buffer_rx
            .recv_timeout(Duration::from_secs(30))
            .expect("the whole text is there to search");
        assert_eq!(
            text_rows(&corpus.chars)[..3],
            ["1", "2", "3"],
            "history included"
        );

        kept.input_tx
            .send(InputEvent::ExtractSelection {
                start_row: shown.row_base.saturating_add(1),
                start_col: 0,
                end_row: shown.row_base.saturating_add(2),
                end_col: 0,
                reflow: shown.reflow_latest,
                shape: SelectionShape::Linear,
            })
            .expect("the thread serves the kept pane");
        assert_eq!(
            kept.clipboard_rx
                .recv_timeout(Duration::from_secs(30))
                .as_deref(),
            Ok("2\n3")
        );

        kept.send_size_if_changed((60, 31), (7, 15));
        kept.input_tx
            .send(InputEvent::ScrollView {
                target: ScrollTarget::LiveBottom,
                extra_rows: 0,
            })
            .expect("the thread serves the kept pane");
        eventually("the long line on two rows", || {
            let rows = screen(&kept.arc_swap.load());
            (rows.contains(&"0".repeat(60))
                && rows.contains(&format!("{}7", "0".repeat(WIDE - 61))))
            .then_some(())
        });

        settle_settings(&mut gui);
        pane_mut(&mut gui, window(), pane).gate_input();
        assert_eq!(pass(&mut gui), Pass::Closed);
        eventually("the end of the thread", || {
            thread.upgrade().is_none().then_some(())
        });
    }

    /// A program that ends takes its pane with it in one pass, and the pane's
    /// thread goes too, when a tab closes and when the window does.
    #[cfg(unix)]
    #[test]
    fn a_pane_that_closes_leaves_no_thread_behind() {
        let (mut gui, panes) = app(&guarded(), 2, Markers::Absent);
        for (tab, expected) in [(1_usize, Pass::Drawn), (0, Pass::Closed)] {
            let pane = panes[tab].0;
            run_script_in(&mut gui, pane, "exit 0");
            let slot = pane_mut(&mut gui, window(), pane);
            let thread = Arc::downgrade(&slot.arc_swap);
            let ended = slot.pty_dead_rx.clone();
            eventually("the program's end", || (!ended.is_empty()).then_some(()));

            assert_eq!(pass(&mut gui), expected, "tab {tab}");

            let left = gui
                .windows
                .get(&window())
                .map_or(0, |win| win.tabs.tab_count());
            assert_eq!(left, tab, "closed in the first pass after its end");
            eventually("the end of the thread", || {
                thread.upgrade().is_none().then_some(())
            });
        }
    }

    #[test]
    fn a_key_to_the_kept_pane_asks_again_while_the_edit_is_unsaved() {
        let (mut gui, pane) = refused_for_settings();
        assert_eq!(pass(&mut gui), Pass::Drawn);
        press(&mut gui, egui::Key::Escape, egui::Modifiers::NONE);

        pane_mut(&mut gui, window(), pane).gate_input();

        assert_eq!(pass(&mut gui), Pass::Refused);
        assert_eq!(pass(&mut gui), Pass::Drawn);
        assert!(gui.windows[&window()].consent.has_window_close());
    }

    #[test]
    fn confirming_the_close_closes_the_window() {
        let (mut gui, _pane) = refused_for_settings();
        assert_eq!(pass(&mut gui), Pass::Drawn);

        let outcome = press(&mut gui, egui::Key::Enter, egui::Modifiers::CTRL);
        assert!(matches!(outcome, ConsentOutcome::Confirmed(_)));

        assert!(gui.on_close_requested(window()), "nothing refuses now");
    }

    #[test]
    fn closing_settings_closes_the_window_whose_shell_has_ended() {
        let (mut gui, _pane) = refused_for_settings();
        assert_eq!(pass(&mut gui), Pass::Drawn);

        gui.settings_modal.is_open = false;
        let sink = RecordingSink::default();
        gui.end_settings_session(&sink, None);
        assert!(
            sink.requests().contains(&window()),
            "the window learns of it in a pass of its own, so it is woken"
        );
        assert_eq!(gui.settings_owner, None);

        assert_eq!(pass(&mut gui), Pass::Closed);
    }

    #[test]
    fn a_draft_that_matches_the_saved_config_for_a_moment_closes_nothing() {
        let (mut gui, _pane) = refused_for_settings();
        let config = gui.config.clone();
        gui.settings_modal.open(&config, Vec::new());
        assert!(gui.settings_modal.is_open, "setup");
        assert!(!gui.settings_modal.has_unsaved_changes(), "setup");

        assert_eq!(pass(&mut gui), Pass::Drawn);

        assert!(gui.windows[&window()].consent.has_window_close());
    }

    #[test]
    fn a_settled_question_does_not_outlive_the_edit_while_the_shell_runs() {
        let (mut gui, panes) = app(&guarded(), 1, Markers::Absent);
        edit_settings(&mut gui);
        assert!(!gui.on_close_requested(window()), "the edit would be lost");

        // Settings now belongs to another window, with an edit of its own.
        gui.settings_owner = Some(WindowId::for_test(2));
        assert_eq!(pass(&mut gui), Pass::Drawn);
        assert!(!gui.windows[&window()].consent.is_open());

        end(&panes[0].1);
        assert_eq!(pass(&mut gui), Pass::Closed);
        assert!(gui.settings_modal.has_unsaved_changes(), "not touched");
    }

    #[test]
    fn a_program_that_ended_since_the_last_pass_does_not_refuse_the_close() {
        let (mut gui, panes) = app(&guarded(), 2, Markers::OpenCommand);
        end(&panes[0].1);
        end(&panes[1].1);

        assert!(gui.on_close_requested(window()));
    }

    #[test]
    fn a_prompt_goes_when_the_command_it_lists_ends_and_the_window_stays() {
        // Closed with its tab, and held open by its policy.
        for death in [PaneDeath::Closed, PaneDeath::Held] {
            let (mut gui, panes) = app(&guarded(), 2, Markers::OpenCommand);
            pane_mut(&mut gui, window(), panes[1].0).ended = Some(ChildInput::Received);
            assert!(!gui.on_close_requested(window()), "one still runs");

            panes[0]
                .1
                .send(death(ChildInput::Received))
                .expect("the pane listens");

            assert_eq!(pass(&mut gui), Pass::Drawn);
            assert!(!gui.windows[&window()].consent.is_open());
        }
    }

    #[test]
    fn a_question_about_a_command_still_running_is_drawn_too() {
        // Whatever refuses a close, and however it came to ask about this pane,
        // the question must be drawn rather than asked again.
        let (mut gui, panes) = app(&guarded(), 1, Markers::OpenCommand);
        pane_mut(&mut gui, window(), panes[0].0).life = PaneLife::CloseRequested;

        assert_eq!(pass(&mut gui), Pass::Refused);
        assert_eq!(pass(&mut gui), Pass::Drawn);
        assert!(gui.windows[&window()].consent.has_window_close());
    }
}
