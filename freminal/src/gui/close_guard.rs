//! Close-on-running-command guard.
//!
//! When the user attempts to close a pane, tab, or window — or quit the
//! application — while a shell in the affected scope has a running foreground
//! command (per OSC 133 markers), a confirmation prompt lists what is running
//! and lets the user cancel or force-close.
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

use std::time::{Duration, SystemTime};

use freminal_common::buffer_states::command_block::{CommandBlock, CommandStatus};
use freminal_windowing::App as _;

use super::consent::ClosePrompt;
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

/// Build a [`RunningCommandInfo`] for `pane` if it has a running command.
///
/// Reads the pane's latest snapshot via `ArcSwap` (lock-free). Returns `None`
/// when the pane has no actively-running command.
pub(in crate::gui) fn pane_running_command(
    pane: &Pane,
    tab_id: TabId,
    tab_name: &str,
) -> Option<RunningCommandInfo> {
    let snap = pane.arc_swap.load();
    if !blocks_have_running_command(&snap.command_blocks) {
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
        elapsed: running_elapsed(&snap.command_blocks, SystemTime::now()),
    })
}

/// Returns `true` if `pane` has never received an OSC 133 prompt marker (its
/// command status is unknown). Used when `[close_guard] unknown_blocks = true`.
pub(in crate::gui) fn pane_is_unknown(pane: &Pane) -> bool {
    blocks_are_unknown(&pane.arc_swap.load().command_blocks)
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

    /// Returns the running commands across the whole window for a window-close
    /// guard.  Empty when the guard is disabled or nothing is running.
    pub(in crate::gui) fn window_close_running(
        &self,
        win: &super::window::PerWindowState,
    ) -> Vec<RunningCommandInfo> {
        self.gather_running_for_window(win)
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
