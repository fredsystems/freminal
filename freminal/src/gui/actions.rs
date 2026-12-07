// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use egui;
use freminal_common::buffer_states::modes::s8c1t::S8c1t;
use freminal_terminal_emulator::{input::Introducer, io::InputEvent};
use tracing::{debug, error, trace, warn};

use super::panes::{Pane, PaneId};
use super::tabs::{Tab, TabManager};
use super::view_state::{PasteGuardMode, PasteRequest};
use super::window::PerWindowState;

/// What [`focus_pane_in_tabs`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PaneFocusOutcome {
    /// The pane's tab is now active and the pane is that tab's active, unzoomed
    /// pane.
    Focused,
    /// No tab holds the pane (it was closed). Nothing was changed.
    PaneNotFound,
}

/// The guard mode of the paste `action` requests, or `None` for an action that
/// is not a paste.
pub(super) const fn paste_mode_requested_by(
    action: freminal_common::keybindings::KeyAction,
) -> Option<PasteGuardMode> {
    use freminal_common::keybindings::KeyAction;

    match action {
        KeyAction::Paste => Some(PasteGuardMode::Enforced),
        KeyAction::PasteUnsafe => Some(PasteGuardMode::Bypassed),
        _ => None,
    }
}

/// Make `pane` the focused pane of its window.
///
/// Switches to the tab holding `pane` (clearing the pane's `bell_active`, as
/// [`PerWindowState::switch_to_tab_n`] does), clears the tab's zoom when
/// another pane is zoomed, and makes `pane` the tab's active pane with the
/// usual `FocusChange(false)` / `FocusChange(true)` pair. A pane that no tab
/// holds is a no-op.
///
/// This does not raise the OS window; the caller does that.
pub(super) fn focus_pane_in_tabs(tabs: &mut TabManager, pane: PaneId) -> PaneFocusOutcome {
    let Some(index) = tabs
        .iter()
        .position(|tab| tab.pane_tree.find(pane).is_some())
    else {
        return PaneFocusOutcome::PaneNotFound;
    };

    let switched = index != tabs.active_index();
    if switched && let Err(e) = tabs.switch_to(index) {
        error!("Failed to switch to tab {index} to focus pane {pane}: {e}");
        return PaneFocusOutcome::PaneNotFound;
    }

    let tab = tabs.active_tab_mut();
    if tab.zoomed_pane.is_some_and(|zoomed| zoomed != pane) {
        tab.zoomed_pane = None;
    }

    let old_active = tab.active_pane;
    if old_active != pane {
        if let Some(old_pane) = tab.pane_tree.find(old_active)
            && let Err(e) = old_pane.input_tx.send(InputEvent::FocusChange(false))
        {
            error!("Failed to send FocusChange(false) to pane {old_active}: {e}");
        }
        tab.active_pane = pane;
        if let Some(new_pane) = tab.pane_tree.find(pane)
            && let Err(e) = new_pane.input_tx.send(InputEvent::FocusChange(true))
        {
            error!("Failed to send FocusChange(true) to pane {pane}: {e}");
        }
    }

    if switched && let Some(new_pane) = tab.pane_tree.find_mut(pane) {
        new_pane.bell_active = false;
    }

    PaneFocusOutcome::Focused
}

impl PerWindowState {
    pub(super) fn close_tab(&mut self, index: usize) {
        // If the tab being closed is the one currently being renamed,
        // clear the rename state so the inline editor doesn't linger on
        // whichever tab shifts into its position.
        if let Some(target) = self.tabs.iter().nth(index).map(|t| t.id)
            && self.renaming_tab == Some(target)
        {
            self.renaming_tab = None;
            self.rename_buffer.clear();
        }
        // Only the active (visible) tab closing actually transfers focus to a
        // newly-visible pane. Closing a background tab leaves the visible pane
        // unchanged, so it must NOT receive a spurious focus event.
        let closing_active_tab = index == self.tabs.active_index();

        match self.tabs.close_tab(index) {
            Ok(_removed) => {
                // The removed tab's panes are dropped here, closing their PTY
                // channels naturally. When the active tab is closed, the tab
                // that slides into the active slot becomes visible, so its
                // active pane must receive focus — mirroring the close-pane and
                // PTY-death paths. Without this, a pane whose app uses focus
                // reporting (?1004) is left believing it is unfocused.
                if closing_active_tab {
                    Self::notify_active_pane_focused(self.tabs.active_tab_mut());
                }
            }
            Err(e) => trace!("Cannot close tab: {e}"),
        }
    }

    /// Send `FocusChange(true)` to the active pane of `tab`.
    ///
    /// Used by the tab-close path so the pane that becomes visible learns it
    /// is focused. A send failure is logged but non-fatal (the pane may be
    /// mid-teardown).
    fn notify_active_pane_focused(tab: &mut super::tabs::Tab) {
        if let Some(pane) = tab.active_pane_mut() {
            let pane_id = pane.id;
            if let Err(e) = pane.input_tx.send(InputEvent::FocusChange(true)) {
                error!("Failed to send FocusChange(true) to pane {pane_id} on tab close: {e}");
            }
        }
    }

    pub(super) fn switch_to_tab_n(&mut self, index: usize) {
        if let Err(e) = self.tabs.switch_to(index) {
            trace!("Cannot switch to tab {index}: {e}");
        } else if let Some(pane) = self.tabs.active_tab_mut().active_pane_mut() {
            pane.bell_active = false;
        } else {
            warn!("switch_to_tab_n: active tab has no active pane");
        }
    }

    pub(super) fn invalidate_all_pane_atlases(&mut self) {
        for tab in self.tabs.iter_mut() {
            if let Ok(panes) = tab.pane_tree.iter_panes_mut() {
                for pane in panes {
                    pane.render_state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .clear_atlas();
                    pane.render_cache.invalidate_content();
                }
            }
        }
    }

    pub(super) fn apply_zoom(&mut self, delta: f32, base_font_size: f32) {
        let Some(pane) = self.tabs.active_tab_mut().active_pane_mut() else {
            warn!("apply_zoom: active tab has no active pane");
            return;
        };
        let vs = &mut pane.view_state;
        vs.adjust_zoom(base_font_size, delta);
        let effective = vs.effective_font_size(base_font_size);
        self.terminal_widget.apply_font_zoom(effective);
        self.invalidate_all_pane_atlases();
    }
}

impl super::FreminalGui {
    pub(super) fn close_focused_pane(ui: &egui::Ui, win: &mut PerWindowState) {
        let tab = win.tabs.active_tab_mut();
        let target = tab.active_pane;

        if tab.zoomed_pane == Some(target) {
            tab.zoomed_pane = None;
        }

        match tab.pane_tree.close(target) {
            Ok(_closed) => {
                let tab = win.tabs.active_tab_mut();
                if let Ok(panes) = tab.pane_tree.iter_panes_mut() {
                    for pane in panes {
                        pane.view_state.last_sent_size = (0, 0);
                    }
                }
                let tab = win.tabs.active_tab_mut();
                if let Ok(panes) = tab.pane_tree.iter_panes()
                    && let Some(first) = panes.first()
                {
                    let new_id = first.id;
                    if let Err(e) = first.input_tx.send(InputEvent::FocusChange(true)) {
                        error!("Failed to send FocusChange(true) to pane {new_id}: {e}");
                    }
                    tab.active_pane = new_id;
                }
            }
            Err(super::panes::PaneError::CannotCloseLastPane) => {
                if win.tabs.tab_count() <= 1 {
                    // Last pane in last tab — close this window.
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
                let idx = win.tabs.active_index();
                win.close_tab(idx);
            }
            Err(e) => {
                error!("Failed to close pane {target}: {e}");
            }
        }
    }

    pub(super) fn focus_pane_in_direction(
        direction: freminal_common::keybindings::KeyAction,
        available_rect: egui::Rect,
        win: &mut PerWindowState,
    ) {
        use freminal_common::keybindings::KeyAction;

        let tab = win.tabs.active_tab();

        if tab.zoomed_pane.is_some() {
            return;
        }

        let current_id = tab.active_pane;

        let layout = match tab
            .pane_tree
            .layout(super::geometry_interop::rect_from_egui(available_rect))
        {
            Ok(l) => l,
            Err(e) => {
                error!("Failed to compute pane layout for navigation: {e}");
                return;
            }
        };
        // `PaneTree::layout` returns the toolkit-neutral `geometry::Rect`;
        // this function's remaining logic (`.center().distance(...)`) uses
        // `egui`-only operations, so convert once here rather than at each
        // use inside the filter/min_by closures below.
        let layout: Vec<_> = layout
            .into_iter()
            .map(|(id, r)| (id, super::geometry_interop::rect_to_egui(r)))
            .collect();

        let Some(current_rect) = layout
            .iter()
            .find(|(id, _)| *id == current_id)
            .map(|(_, r)| *r)
        else {
            return;
        };
        let current_center = current_rect.center();

        let best = layout
            .iter()
            .filter(|(id, _)| *id != current_id)
            .filter(|(_, rect)| {
                let c = rect.center();
                match direction {
                    KeyAction::FocusPaneLeft => c.x < current_center.x,
                    KeyAction::FocusPaneRight => c.x > current_center.x,
                    KeyAction::FocusPaneUp => c.y < current_center.y,
                    KeyAction::FocusPaneDown => c.y > current_center.y,
                    _ => false,
                }
            })
            .min_by(|(_, a), (_, b)| {
                let dist_a = a.center().distance(current_center);
                let dist_b = b.center().distance(current_center);
                dist_a
                    .partial_cmp(&dist_b)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });

        if let Some((new_id, _)) = best {
            let new_id = *new_id;
            let tab = win.tabs.active_tab_mut();
            let old_id = tab.active_pane;

            if let Some(old_pane) = tab.pane_tree.find(old_id)
                && let Err(e) = old_pane.input_tx.send(InputEvent::FocusChange(false))
            {
                error!("Failed to send FocusChange(false) to pane {old_id}: {e}");
            }

            tab.active_pane = new_id;

            if let Some(new_pane) = tab.pane_tree.find(new_id)
                && let Err(e) = new_pane.input_tx.send(InputEvent::FocusChange(true))
            {
                error!("Failed to send FocusChange(true) to pane {new_id}: {e}");
            }
        }
    }

    pub(super) fn dispatch_tab_bar_action(
        &self,
        action: super::TabBarAction,
        win: &mut PerWindowState,
    ) {
        match action {
            super::TabBarAction::NewTab => self.spawn_new_tab(win),
            super::TabBarAction::SwitchTo(i) => {
                if let Err(e) = win.tabs.switch_to(i) {
                    error!("Failed to switch tab: {e}");
                } else if let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() {
                    pane.bell_active = false;
                } else {
                    warn!("TabBarAction::SwitchTo: active tab has no active pane");
                }
            }
            super::TabBarAction::Close(i) => self.guarded_close_tab(win, i),
            super::TabBarAction::BeginRename(i) => {
                // Start inline rename: seed the buffer with the current
                // display name and mark the tab as renaming.  Clamp to a
                // valid index — a stale action from an earlier frame may
                // reference a tab that has since been closed.
                if let Some(tab) = win.tabs.iter().nth(i) {
                    let tab_id = tab.id;
                    // Seed the rename editor with the existing custom name so
                    // the user edits their own label, not the combined
                    // policy-rendered display string.
                    let current = tab.custom_name.clone().unwrap_or_default();
                    win.renaming_tab = Some(tab_id);
                    win.rename_buffer = current;
                } else {
                    warn!("TabBarAction::BeginRename: tab index {i} out of bounds");
                }
            }
            super::TabBarAction::CommitRename(i, name) => {
                // Commit the rename.  Empty string clears the custom name
                // (revert to the pane-derived title).
                if let Some(tab) = win.tabs.iter_mut().nth(i) {
                    let trimmed = name.trim();
                    tab.custom_name = if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_owned())
                    };
                } else {
                    warn!("TabBarAction::CommitRename: tab index {i} out of bounds");
                }
                win.renaming_tab = None;
                win.rename_buffer.clear();
            }
            super::TabBarAction::CancelRename => {
                win.renaming_tab = None;
                win.rename_buffer.clear();
            }
            super::TabBarAction::ClearCustomName(i) => {
                if let Some(tab) = win.tabs.iter_mut().nth(i) {
                    tab.custom_name = None;
                } else {
                    warn!("TabBarAction::ClearCustomName: tab index {i} out of bounds");
                }
            }
            super::TabBarAction::Reorder { from, to } => {
                if let Err(e) = win.tabs.move_tab(from, to) {
                    warn!("TabBarAction::Reorder: move_tab({from}, {to}) failed: {e}");
                }
            }
            super::TabBarAction::None => {}
        }
    }

    /// Dispatch a `KeyAction` that was triggered from a menu click.
    ///
    /// Menu clicks happen on the GUI thread during `show_menu_bar`, which
    /// does not have mutable access to the active pane's `ViewState` or
    /// `input_tx`.  The menu pushes actions onto `win.pending_menu_actions`,
    /// and this method drains that queue after the menu bar finishes
    /// rendering, applying each action to the active pane.
    ///
    /// Actions that are local to the active pane (Copy, Paste, Select All)
    /// are dispatched directly here.  Other actions (`OpenSearch`,
    /// `SaveLayout`, etc.) are pushed onto `all_deferred_actions` and
    /// dispatched later by `dispatch_deferred_action` with full GUI state.
    pub(super) fn dispatch_menu_action(
        win: &mut PerWindowState,
        action: freminal_common::keybindings::KeyAction,
        all_deferred_actions: &mut Vec<freminal_common::keybindings::KeyAction>,
    ) {
        use freminal_common::keybindings::KeyAction;

        match action {
            KeyAction::Copy => {
                let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() else {
                    warn!("Menu Copy: active tab has no active pane");
                    return;
                };
                let Some((start, end)) = pane.view_state.selection.normalised() else {
                    // No selection — nothing to copy.  Silently ignore; the
                    // menu item is always enabled but this is a benign no-op.
                    return;
                };
                if let Err(e) = pane.input_tx.send(InputEvent::ExtractSelection {
                    start_row: start.row,
                    start_col: start.col,
                    end_row: end.row,
                    end_col: end.col,
                    is_block: pane.view_state.selection.is_block,
                }) {
                    error!("Menu Copy: failed to send ExtractSelection to PTY: {e}");
                } else {
                    pane.pending_copy = true;
                }
            }
            KeyAction::Paste => {
                // Defer to `dispatch_deferred_action` so the smart paste guard
                // can analyze the clipboard with access to the live
                // config and the per-window confirm dialog. Unifies the menu
                // paste path with the keybinding and egui-event paste paths.
                all_deferred_actions.push(KeyAction::Paste);
            }
            KeyAction::SelectAll => {
                let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() else {
                    warn!("Menu SelectAll: active tab has no active pane");
                    return;
                };
                let snap = pane.arc_swap.load();
                pane.view_state.selection.select_all(&snap);
            }
            // Everything else (OpenSearch, SaveLayout, etc.) needs full GUI
            // state — route through the existing deferred-action pipeline.
            other => all_deferred_actions.push(other),
        }
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn dispatch_deferred_action(
        &mut self,
        action: freminal_common::keybindings::KeyAction,
        win: &mut PerWindowState,
        window_id: super::WindowId,
        handle: &freminal_windowing::WindowHandle<'_>,
    ) {
        use freminal_common::keybindings::KeyAction;

        match action {
            KeyAction::OpenSettings => {
                if let Some(_sid) = self.settings_window_id {
                    self.pending_focus_settings = true;
                } else if !self.settings_modal.is_open && !self.pending_settings_window {
                    let families = win.terminal_widget.monospace_families();
                    self.settings_modal
                        .open(&self.config, families, win.os_dark_mode);
                    self.settings_modal
                        .set_base_font_defs(win.terminal_widget.base_font_defs().clone());
                    self.settings_owner = Some(window_id);
                    self.pending_settings_window = true;
                }
            }
            KeyAction::NewTab => self.spawn_new_tab(win),
            KeyAction::ForceClose => {
                // Resolve an open close-guard dialog as Force Close. No-op
                // when no dialog is open (handled where the flag is drained).
                win.pending_force_close = true;
            }
            KeyAction::CloseTab => {
                // Route through the close guard, which either opens the
                // confirmation dialog (running command present) or closes the
                // active tab immediately.  `guarded_close_tab` handles the
                // last-tab case (the close silently no-ops there, matching the
                // previous `close_active_tab` behavior).
                let idx = win.tabs.active_index();
                self.guarded_close_tab(win, idx);
            }
            // `ClearScrollback` and the fold actions are fully handled
            // synchronously in `dispatch_binding_action` (the former resets
            // view scroll offset and sends `InputEvent::ClearScrollback`; the
            // latter mutate `ViewState::folded_blocks` directly) so they need
            // no deferred-action work.
            KeyAction::ClearScrollback
            | KeyAction::FoldPreviousCommand
            | KeyAction::FoldAll
            | KeyAction::UnfoldAll
            | KeyAction::CopyLastCommandOutput
            | KeyAction::CopyCommandOutputAtCursor => {}
            KeyAction::NextTab => {
                win.tabs.next_tab();
                if let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() {
                    pane.bell_active = false;
                } else {
                    warn!("NextTab: active tab has no active pane");
                }
            }
            KeyAction::PrevTab => {
                win.tabs.prev_tab();
                if let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() {
                    pane.bell_active = false;
                } else {
                    warn!("PrevTab: active tab has no active pane");
                }
            }
            KeyAction::SwitchToTab1 => win.switch_to_tab_n(0),
            KeyAction::SwitchToTab2 => win.switch_to_tab_n(1),
            KeyAction::SwitchToTab3 => win.switch_to_tab_n(2),
            KeyAction::SwitchToTab4 => win.switch_to_tab_n(3),
            KeyAction::SwitchToTab5 => win.switch_to_tab_n(4),
            KeyAction::SwitchToTab6 => win.switch_to_tab_n(5),
            KeyAction::SwitchToTab7 => win.switch_to_tab_n(6),
            KeyAction::SwitchToTab8 => win.switch_to_tab_n(7),
            KeyAction::SwitchToTab9 => win.switch_to_tab_n(8),
            KeyAction::MoveTabLeft => win.tabs.move_active_left(),
            KeyAction::MoveTabRight => win.tabs.move_active_right(),
            KeyAction::ZoomIn => win.apply_zoom(1.0, self.config.font.size),
            KeyAction::ZoomOut => win.apply_zoom(-1.0, self.config.font.size),
            KeyAction::ZoomReset => {
                if let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() {
                    pane.view_state.reset_zoom();
                } else {
                    warn!("ZoomReset: active tab has no active pane");
                }
                win.terminal_widget.apply_font_zoom(self.config.font.size);
                win.invalidate_all_pane_atlases();
            }
            KeyAction::OpenSearch => {
                if let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() {
                    pane.view_state.search_state.is_open = true;
                } else {
                    warn!("OpenSearch: active tab has no active pane");
                }
            }
            KeyAction::ShowCommandHistory => {
                if let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() {
                    let seed_loaded = !pane.history_seed.load().entries.is_empty();
                    let recent_len = pane.recent_commands.len();
                    let texts_len = pane.command_texts.len();
                    let pane_id = pane.id;
                    pane.view_state.command_history.open();
                    super::command_history::log_open(pane_id, seed_loaded, recent_len, texts_len);
                } else {
                    warn!("ShowCommandHistory: active tab has no active pane");
                }
            }
            KeyAction::SearchNext => {
                let tab = win.tabs.active_tab_mut();
                let Some(pane) = tab.active_pane_mut() else {
                    warn!("SearchNext: active tab has no active pane");
                    return;
                };
                pane.view_state.search_state.next_match();
                let snap = pane.arc_swap.load();
                super::search::scroll_to_match_and_send(
                    &mut pane.view_state,
                    &snap,
                    &pane.input_tx,
                );
            }
            KeyAction::SearchPrev => {
                let tab = win.tabs.active_tab_mut();
                let Some(pane) = tab.active_pane_mut() else {
                    warn!("SearchPrev: active tab has no active pane");
                    return;
                };
                pane.view_state.search_state.prev_match();
                let snap = pane.arc_swap.load();
                super::search::scroll_to_match_and_send(
                    &mut pane.view_state,
                    &snap,
                    &pane.input_tx,
                );
            }
            KeyAction::PrevCommand => {
                let tab = win.tabs.active_tab_mut();
                let Some(pane) = tab.active_pane_mut() else {
                    warn!("PrevCommand: active tab has no active pane");
                    return;
                };
                let snap = pane.arc_swap.load();
                if let Some(offset) =
                    super::search::jump_to_prev_command(&mut pane.view_state, &snap)
                    && let Err(e) = pane.input_tx.send(super::terminal::input::scroll_event(
                        &snap,
                        &pane.view_state.folded_blocks,
                        offset,
                    ))
                {
                    error!("Failed to send scroll offset to PTY: {e}");
                }
            }
            KeyAction::NextCommand => {
                let tab = win.tabs.active_tab_mut();
                let Some(pane) = tab.active_pane_mut() else {
                    warn!("NextCommand: active tab has no active pane");
                    return;
                };
                let snap = pane.arc_swap.load();
                if let Some(offset) =
                    super::search::jump_to_next_command(&mut pane.view_state, &snap)
                    && let Err(e) = pane.input_tx.send(super::terminal::input::scroll_event(
                        &snap,
                        &pane.view_state.folded_blocks,
                        offset,
                    ))
                {
                    error!("Failed to send scroll offset to PTY: {e}");
                }
            }
            KeyAction::NewWindow => {
                win.lifecycle_requests.request_new_window();
            }
            KeyAction::QuitAll => {
                debug!("QuitAll: requested via key binding on window {window_id:?}");
                win.lifecycle_requests.request_quit_all();
            }
            KeyAction::ToggleRecording => {
                // Runtime recording toggle: starts a new FREC v2 file with
                // the current topology snapshotted into the header, or
                // stops the active recording and joins the writer thread
                // so the file is fully flushed before we return.
                self.toggle_recording();
            }
            KeyAction::RenameTab => {
                // Begin an inline rename on the active tab.  The tab bar
                // renders a TextEdit in place of the label while
                // `renaming_tab` is set; Enter commits, Escape cancels.
                let tab = win.tabs.active_tab();
                let tab_id = tab.id;
                // Seed with the existing custom name (see BeginRename above).
                let current = tab.custom_name.clone().unwrap_or_default();
                win.renaming_tab = Some(tab_id);
                win.rename_buffer = current;
            }
            KeyAction::SplitVertical => {
                self.spawn_split_pane(win, super::panes::SplitDirection::Horizontal);
            }
            KeyAction::SplitHorizontal => {
                self.spawn_split_pane(win, super::panes::SplitDirection::Vertical);
            }
            KeyAction::ClosePane => {
                win.pending_close_pane = true;
            }
            KeyAction::FocusPaneLeft
            | KeyAction::FocusPaneDown
            | KeyAction::FocusPaneUp
            | KeyAction::FocusPaneRight => {
                win.pending_focus_direction = Some(action);
            }
            KeyAction::ResizePaneLeft => {
                let id = win.tabs.active_tab().active_pane;
                if let Err(e) = win.tabs.active_tab_mut().pane_tree.resize_split(
                    id,
                    super::panes::SplitDirection::Horizontal,
                    -0.05,
                ) {
                    trace!("Cannot resize pane left: {e}");
                }
            }
            KeyAction::ResizePaneRight => {
                let id = win.tabs.active_tab().active_pane;
                if let Err(e) = win.tabs.active_tab_mut().pane_tree.resize_split(
                    id,
                    super::panes::SplitDirection::Horizontal,
                    0.05,
                ) {
                    trace!("Cannot resize pane right: {e}");
                }
            }
            KeyAction::ResizePaneUp => {
                let id = win.tabs.active_tab().active_pane;
                if let Err(e) = win.tabs.active_tab_mut().pane_tree.resize_split(
                    id,
                    super::panes::SplitDirection::Vertical,
                    -0.05,
                ) {
                    trace!("Cannot resize pane up: {e}");
                }
            }
            KeyAction::ResizePaneDown => {
                let id = win.tabs.active_tab().active_pane;
                if let Err(e) = win.tabs.active_tab_mut().pane_tree.resize_split(
                    id,
                    super::panes::SplitDirection::Vertical,
                    0.05,
                ) {
                    trace!("Cannot resize pane down: {e}");
                }
            }
            KeyAction::ZoomPane => {
                let tab = win.tabs.active_tab_mut();
                let current = tab.active_pane;
                if tab.zoomed_pane == Some(current) {
                    tab.zoomed_pane = None;
                } else {
                    tab.zoomed_pane = Some(current);
                }
                let tab = win.tabs.active_tab_mut();
                if let Ok(panes) = tab.pane_tree.iter_panes_mut() {
                    for pane in panes {
                        pane.view_state.last_sent_size = (0, 0);
                    }
                }
            }
            KeyAction::ToggleBroadcastInput => {
                let confirm = self.config.tabs.confirm_broadcast;
                let tab = win.tabs.active_tab_mut();
                let pane_count = tab.pane_tree.iter_panes().map_or(1, |p| p.len());
                let currently_on = tab.broadcast_input;

                // Turning broadcast ON with confirmation enabled defers the
                // toggle to the confirm dialog. Turning it OFF (or with
                // confirmation disabled) toggles immediately. Disabling never
                // prompts.
                if !currently_on && confirm {
                    let tab_id = tab.id;
                    win.broadcast_dialog.open(tab_id, pane_count);
                } else {
                    let now_on = tab.toggle_broadcast();
                    if now_on {
                        self.push_info_toast(
                            "Broadcast input enabled",
                            Some(format!(
                                "Keyboard input is now sent to all {pane_count} pane(s) in this tab."
                            )),
                        );
                    } else {
                        self.push_info_toast("Broadcast input disabled", None);
                    }
                }
            }
            KeyAction::Paste | KeyAction::PasteUnsafe => {
                if let Some(mode) = paste_mode_requested_by(action) {
                    Self::request_paste(win, window_id, handle, mode);
                }
            }
            KeyAction::Copy
            | KeyAction::SelectAll
            | KeyAction::ToggleMenuBar
            | KeyAction::ScrollPageUp
            | KeyAction::ScrollPageDown
            | KeyAction::ScrollToTop
            | KeyAction::ScrollToBottom
            | KeyAction::ScrollLineUp
            | KeyAction::ScrollLineDown
            | KeyAction::LoadLayout => {
                trace!(
                    "Unexpected deferred key action (should be handled at input layer): {action:?}"
                );
            }
            KeyAction::SaveLayout => {
                // The name is provided by the inline prompt in the Layouts menu
                // via `pending_save_layout`.  Take it now; fall back to empty
                // string so `save_layout` derives a name from the path stem.
                let name = self.pending_save_layout.take().unwrap_or_default();

                // Determine where to write the layout file.
                let Some(layout_dir) = freminal_common::config::layout_library_dir() else {
                    error!("SaveLayout: cannot determine layout library directory");
                    self.push_error_toast(
                        "Failed to save layout",
                        Some("Cannot determine layout library directory".to_string()),
                    );
                    return;
                };
                // Derive a filename from the user-supplied name, falling back
                // to a unix timestamp when the name is blank.
                let filename = if name.is_empty() {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs());
                    format!("layout-{now}.toml")
                } else {
                    // Sanitise: replace spaces/slashes with underscores.
                    let safe: String = name
                        .chars()
                        .map(|c| {
                            if c.is_alphanumeric() || c == '-' || c == '_' {
                                c
                            } else {
                                '_'
                            }
                        })
                        .collect();
                    format!("{safe}.toml")
                };
                let path = layout_dir.join(filename);
                // Ensure the directory exists.
                if let Err(e) = std::fs::create_dir_all(&layout_dir) {
                    error!("SaveLayout: cannot create layout library dir: {e}");
                    self.push_error_toast(
                        "Failed to save layout",
                        Some(format!("Cannot create {}: {e}", layout_dir.display())),
                    );
                    return;
                }
                match self.save_layout(&path, &name, Some(win)) {
                    Ok(()) => {
                        tracing::info!("Layout saved to {}", path.display());
                        // Refresh the layout library so the new file appears in the menu.
                        self.discovered_layouts =
                            freminal_common::layout::discover_layouts(&layout_dir);
                        self.route_freminal_toast(
                            freminal_common::config::FreminalToastCategory::Layout,
                            crate::gui::toast::ToastKind::Info,
                            "Layout saved",
                            Some(format!("{}", path.display())),
                            crate::gui::toast::ToastPlacement::WINDOW_CENTERED,
                        );
                    }
                    Err(e) => {
                        error!("SaveLayout: failed to write {}: {e}", path.display());
                        self.push_error_toast(
                            "Failed to save layout",
                            Some(format!("{}: {e}", path.display())),
                        );
                    }
                }
            }
            KeyAction::ReloadConfig => {
                // Re-read config.toml from disk and broadcast every derived
                // state change to every pane in every window.  Toast-reports
                // success or failure; leaves the live config unchanged on
                // parse error.  See `reload_config_from_disk` for details.
                //
                // `win` is out of `self.windows` for this frame, so it is
                // passed through; the map alone would miss the window the
                // user triggered the reload from. The same goes for the OS
                // window's Option-as-Alt setting, set below.
                self.reload_config_from_disk(handle, Some(&mut *win));
                // A failed reload leaves `self.config` unchanged, so
                // re-applying the policy already in effect is harmless.
                handle.set_option_as_alt(
                    window_id,
                    super::settings_dispatch::option_as_alt_for(
                        self.config.keyboard.macos_option_as_alt,
                    ),
                );
                // The theme reaches this window's chrome via the PTY
                // round-trip; `apply_new_config`'s follow-up repaint covers
                // only the windows in the map.
                handle.request_repaint_after(window_id, std::time::Duration::from_millis(50));
            }
        }
    }

    /// Ask the windowing layer for a paste into `window_id`, remembering how
    /// strictly the guard treats it.
    ///
    /// The windowing layer reads the clipboard (through whichever window has a
    /// working one, which a Wayland child window does not) and injects one
    /// `Event::Paste` into the window's next frame; `update()` then applies
    /// [`PerWindowState::paste_request`] to the paste it drains in that frame to
    /// decide whether the guard runs. The request expires with that frame. A
    /// second request before the first resolves replaces its mode.
    pub(super) fn request_paste(
        win: &mut PerWindowState,
        window_id: super::WindowId,
        handle: &freminal_windowing::WindowHandle<'_>,
        mode: PasteGuardMode,
    ) {
        win.paste_request = PasteRequest::Requested(mode);
        handle.request_paste(window_id);
    }

    /// Run the smart paste guard on an already-obtained `text` payload.
    ///
    /// Used for every paste the windowing layer injects with the guard
    /// enforced. A `Safe` analysis sends straight to the active pane; anything
    /// flagged opens the confirm dialog.
    pub(super) fn guarded_paste_text(&self, win: &mut PerWindowState, text: String) {
        if win.paste_dialog.is_open() {
            return;
        }
        if text.is_empty() {
            return;
        }

        let analysis = self.paste_guard.analyze(&text, &self.config.paste_guard);

        if analysis.is_safe() {
            Self::send_paste_to_active_pane(win, text);
        } else {
            // Capture the destination pane *now*, before the confirm dialog
            // opens. With focus-follows-mouse enabled the user moving the
            // cursor onto the dialog's buttons changes the active pane, so we
            // must remember where the paste was headed.
            let tab = win.tabs.active_tab();
            let target = super::paste_guard::PasteTarget {
                tab_id: tab.id,
                pane_id: tab.active_pane,
            };
            win.paste_dialog.open(text, analysis, target);
        }
    }

    /// Send `payload` to the active pane's PTY, and to every other pane of the
    /// same tab when that tab has broadcast input on.
    ///
    /// Each destination wraps the payload for bracketed paste from its own
    /// snapshot. Used both for the `Safe` fast path and when the user confirms
    /// a flagged paste via the dialog. A send failure (dead PTY) is logged, not
    /// fatal.
    pub(super) fn send_paste_to_active_pane(win: &PerWindowState, payload: String) {
        let tab = win.tabs.active_tab();
        let destinations = paste_destinations(tab, tab.active_pane);
        if destinations.is_empty() {
            warn!("Paste: active tab has no active pane");
            return;
        }
        Self::send_paste_to_panes(&destinations, payload);
    }

    /// Send `payload` to the specific pane identified by `target`, regardless
    /// of which pane is currently active, and to every other pane of that
    /// pane's tab when that tab has broadcast input on at send time.
    ///
    /// Used to resolve a confirmed flagged paste: the target
    /// is captured when the dialog opens so that focus moving to the dialog
    /// buttons (e.g. under focus-follows-mouse) cannot redirect the paste to
    /// the wrong pane. If the target pane no longer exists (it
    /// was closed while the dialog was open) the paste is dropped with a log.
    pub(super) fn send_paste_to_target(
        win: &PerWindowState,
        target: super::paste_guard::PasteTarget,
        payload: String,
    ) {
        let Some(tab) = win.tabs.iter().find(|t| t.id == target.tab_id) else {
            warn!("Paste: target tab no longer exists; dropping paste");
            return;
        };
        let destinations = paste_destinations(tab, target.pane_id);
        if destinations.is_empty() {
            warn!("Paste: target pane no longer exists; dropping paste");
            return;
        }
        Self::send_paste_to_panes(&destinations, payload);
    }

    /// Send `payload` to each of `panes`, every one wrapped for bracketed paste
    /// from its own snapshot.
    fn send_paste_to_panes(panes: &[&Pane], payload: String) {
        let Some((last, rest)) = panes.split_last() else {
            return;
        };
        for pane in rest {
            Self::send_paste_to_pane(pane, payload.clone());
        }
        Self::send_paste_to_pane(last, payload);
    }

    /// Wrap `payload` for bracketed paste (when `pane` has it enabled) and
    /// send it to `pane`'s PTY.
    fn send_paste_to_pane(pane: &Pane, payload: String) {
        let snap = pane.arc_swap.load();
        let wrapped = wrap_bracketed_paste(payload, &snap.bracketed_paste, snap.s8c1t);
        if let Err(e) = pane.input_tx.send(InputEvent::Key(wrapped)) {
            error!("Paste: failed to send paste to PTY: {e}");
        }
    }
}

/// The panes a paste headed for `source` is delivered to.
///
/// `source` comes first. When `tab` has broadcast input on, every other leaf
/// pane of that same tab follows, the same set that receives typed keys; a
/// pane of another tab is never a destination. Empty when `source` is not a
/// pane of `tab`.
fn paste_destinations(tab: &Tab, source: PaneId) -> Vec<&Pane> {
    let Some(first) = tab.pane_tree.find(source) else {
        return Vec::new();
    };
    let mut destinations = vec![first];
    if tab.broadcast_input
        && let Ok(leaves) = tab.pane_tree.iter_panes()
    {
        destinations.extend(leaves.into_iter().filter(|pane| pane.id != source));
    }
    destinations
}

/// Bracketed-paste start and end markers, in their 7-bit (`ESC [`) and 8-bit
/// (U+009B, the C1 CSI) introducer forms.
const BRACKETED_PASTE_MARKERS: [&str; 4] = ["\x1b[200~", "\x1b[201~", "\u{9b}200~", "\u{9b}201~"];

/// Remove every bracketed-paste marker from `payload`.
///
/// Without this, clipboard text containing `ESC [ 201 ~` terminates the
/// bracket early and the receiving shell executes the remainder as typed
/// input.
///
/// Both the start (`200~`) and end (`201~`) markers are removed, each in its
/// 7-bit (`ESC [`) and 8-bit (U+009B) introducer form. Removal repeats until
/// no marker remains, because a single pass is not enough: removing the inner
/// marker from `ESC[20ESC[201~1~` reassembles a new one.
///
/// Precedent: kitty's `sanitize_for_bracketed_paste` (`kitty/utils.py`)
/// removes the end marker and its 8-bit form repeatedly until none remains,
/// and only when bracketed paste is on. xterm-412 instead replaces BS, DEL,
/// ENQ, EOT, ESC, NUL and the stty special characters with spaces by default
/// (`disallowedPasteControls`), regardless of bracketed paste. The two
/// disagree on C0 stripping, so freminal follows kitty and leaves other
/// control characters alone (the paste guard already flags them).
///
/// Stripping the start marker as well is freminal's own choice, extending
/// kitty: a nested start marker confuses some readline versions.
#[must_use]
fn sanitize_bracketed_paste(payload: &str) -> String {
    // One linear pass: append each character, and whenever the output now
    // ends with a marker, drop it. Because removal happens on the output
    // buffer, a marker reassembled from the pieces around a removed one
    // (`ESC[20` + `ESC[201~` + `1~`) is caught as soon as its last character
    // arrives -- the same fixpoint kitty reaches by repeated substitution,
    // without its quadratic worst case on a hostile clipboard.
    let mut out = String::with_capacity(payload.len());
    for c in payload.chars() {
        out.push(c);
        if c == '~'
            && let Some(marker) = BRACKETED_PASTE_MARKERS.iter().find(|m| out.ends_with(*m))
        {
            out.truncate(out.len() - marker.len());
        }
    }
    out
}

/// Produce the bytes to send to the PTY for a paste of `payload`.
///
/// When bracketed paste is [`RlBracket::Enabled`] the payload is sanitised
/// with [`sanitize_bracketed_paste`] and framed by `CSI 200 ~` ... `CSI 201 ~`,
/// each CSI written as `ESC [` or, under S8C1T, as the single byte `0x9B`.
/// The pasted text itself is never rewritten. Otherwise it is returned
/// verbatim.
#[must_use]
fn wrap_bracketed_paste(
    payload: String,
    mode: &freminal_common::buffer_states::modes::rl_bracket::RlBracket,
    s8c1t: S8c1t,
) -> Vec<u8> {
    use freminal_common::buffer_states::modes::rl_bracket::RlBracket;

    if *mode == RlBracket::Enabled {
        let text = sanitize_bracketed_paste(&payload);
        let mut bytes = Introducer::Csi.frame(s8c1t, b"200~");
        bytes.extend_from_slice(text.as_bytes());
        bytes.extend_from_slice(&Introducer::Csi.frame(s8c1t, b"201~"));
        bytes
    } else {
        payload.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::panes::{Pane, PaneId};
    use crate::gui::pty::WindowCommandBudget;
    use crate::gui::tabs::{Tab, TabId};
    use crate::gui::title_stack::TitleStack;
    use crate::gui::view_state::ViewState;
    use arc_swap::ArcSwap;
    use crossbeam_channel::Receiver;
    use freminal_terminal_emulator::io::SearchCorpus;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use std::sync::{Arc, atomic::AtomicBool};

    /// Build a `Tab` whose active pane's `input_rx` is returned to the caller
    /// so emitted `InputEvent`s can be observed.
    fn tab_with_input_rx(id: TabId, pane_id: PaneId) -> (Tab, Receiver<InputEvent>) {
        let arc_swap = Arc::new(ArcSwap::from_pointee(TerminalSnapshot::empty()));
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let (_window_cmd_tx, window_cmd_rx) = crossbeam_channel::unbounded();
        let (_clipboard_tx, clipboard_rx) = crossbeam_channel::bounded(1);
        let (_search_buffer_tx, search_buffer_rx) = crossbeam_channel::bounded::<SearchCorpus>(1);
        let (_pty_dead_tx, pty_dead_rx) = crossbeam_channel::bounded(1);
        let (_command_event_tx, command_event_rx) = crossbeam_channel::unbounded();

        let pane = Pane {
            id: pane_id,
            arc_swap,
            reply_tx: Arc::new(input_tx.clone()),
            input_tx,
            window_cmd_rx,
            clipboard_rx,
            search_buffer_rx,
            pty_dead_rx,
            command_event_rx,
            recent_commands: std::collections::VecDeque::new(),
            history_seed: crate::gui::shell_history::new_seeded_history(),
            shell_program: None,
            shell_histfile_last_seen: None,
            command_texts: std::collections::HashMap::new(),
            title: format!("pane-{pane_id}"),
            bell_active: false,
            pending_copy: false,
            title_stack: TitleStack::new(),
            view_state: ViewState::new(),
            echo_off: Arc::new(AtomicBool::new(false)),
            window_cmd_budget: WindowCommandBudget::default(),
            child_pid: None,
            render_state: crate::gui::terminal::new_render_state(Arc::new(std::sync::Mutex::new(
                crate::gui::renderer::WindowPostRenderer::new(),
            ))),
            render_cache: crate::gui::terminal::PaneRenderCache::new(),
        };

        (Tab::new(id, pane), input_rx)
    }

    /// A two-tab manager (tab 0 active) with each tab's single pane's input
    /// receiver returned: `(tabs, pane0, rx0, pane1, rx1)`.
    fn two_tabs_with_input_rx() -> (
        TabManager,
        PaneId,
        Receiver<InputEvent>,
        PaneId,
        Receiver<InputEvent>,
    ) {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (id0, id1) = (ids.next_id(), ids.next_id());
        let (first_tab, rx0) = tab_with_input_rx(TabId::first(), id0);
        let (second_tab, rx1) = tab_with_input_rx(TabId::offset(1), id1);
        let mut manager = TabManager::new(first_tab);
        manager.add_tab(second_tab);
        if let Err(e) = manager.switch_to(0) {
            panic!("switch back to tab 0: {e}");
        }
        (manager, id0, rx0, id1, rx1)
    }

    #[test]
    fn focus_pane_in_tabs_switches_to_the_background_tab_and_clears_its_bell() {
        let (mut tabs, _id0, rx0, id1, rx1) = two_tabs_with_input_rx();
        if let Some(pane) = tabs.iter_mut().nth(1).and_then(Tab::active_pane_mut) {
            pane.bell_active = true;
        }

        let outcome = focus_pane_in_tabs(&mut tabs, id1);

        assert_eq!(outcome, PaneFocusOutcome::Focused);
        assert_eq!(tabs.active_index(), 1);
        assert_eq!(tabs.active_tab().active_pane, id1);
        assert!(
            tabs.active_tab()
                .active_pane()
                .is_some_and(|pane| !pane.bell_active),
            "the bell is cleared on the focused pane"
        );
        // The pane was already its tab's active pane: no focus events.
        assert!(rx0.try_recv().is_err());
        assert!(rx1.try_recv().is_err());
    }

    #[test]
    fn focus_pane_in_tabs_on_the_already_focused_pane_changes_nothing() {
        let (mut tabs, id0, rx0, _id1, rx1) = two_tabs_with_input_rx();

        let outcome = focus_pane_in_tabs(&mut tabs, id0);

        assert_eq!(outcome, PaneFocusOutcome::Focused);
        assert_eq!(tabs.active_index(), 0);
        assert_eq!(tabs.active_tab().active_pane, id0);
        assert!(rx0.try_recv().is_err());
        assert!(rx1.try_recv().is_err());
    }

    #[test]
    fn focus_pane_in_tabs_unzooms_and_sends_the_focus_pair() {
        // A split cannot be built headlessly, so the tab's bookkeeping is
        // pointed at a different pane than the one being focused: `active_pane`
        // names a missing pane (so no `FocusChange(false)` is deliverable) and
        // the zoom names another pane.
        let (mut tabs, id0, rx0, _id1, _rx1) = two_tabs_with_input_rx();
        let other = crate::gui::panes::PaneIdGenerator::new(200).next_id();
        {
            let tab = tabs.active_tab_mut();
            tab.zoomed_pane = Some(other);
            tab.active_pane = other;
        }

        let outcome = focus_pane_in_tabs(&mut tabs, id0);

        assert_eq!(outcome, PaneFocusOutcome::Focused);
        let tab = tabs.active_tab();
        assert_eq!(tab.zoomed_pane, None, "another pane's zoom is cleared");
        assert_eq!(tab.active_pane, id0);
        match rx0.try_recv() {
            Ok(InputEvent::FocusChange(true)) => {}
            other => panic!("expected FocusChange(true), got {other:?}"),
        }
        assert!(rx0.try_recv().is_err(), "exactly one focus event");
    }

    #[test]
    fn focus_pane_in_tabs_keeps_the_zoom_when_the_pane_itself_is_zoomed() {
        let (mut tabs, id0, _rx0, _id1, _rx1) = two_tabs_with_input_rx();
        tabs.active_tab_mut().zoomed_pane = Some(id0);

        let outcome = focus_pane_in_tabs(&mut tabs, id0);

        assert_eq!(outcome, PaneFocusOutcome::Focused);
        assert_eq!(tabs.active_tab().zoomed_pane, Some(id0));
    }

    #[test]
    fn focus_pane_in_tabs_unknown_pane_changes_nothing() {
        let (mut tabs, id0, rx0, id1, rx1) = two_tabs_with_input_rx();
        let mut ids = crate::gui::panes::PaneIdGenerator::new(100);
        let missing = ids.next_id();
        tabs.active_tab_mut().zoomed_pane = Some(id0);

        let outcome = focus_pane_in_tabs(&mut tabs, missing);

        assert_eq!(outcome, PaneFocusOutcome::PaneNotFound);
        assert_eq!(tabs.active_index(), 0);
        assert_eq!(tabs.active_tab().active_pane, id0);
        assert_eq!(tabs.active_tab().zoomed_pane, Some(id0));
        assert_eq!(
            tabs.iter().nth(1).map(|tab| tab.active_pane),
            Some(id1),
            "the other tab is untouched"
        );
        assert!(rx0.try_recv().is_err());
        assert!(rx1.try_recv().is_err());
    }

    #[test]
    fn notify_active_pane_focused_sends_focus_gained() {
        // Regression: closing the active tab must hand focus to the
        // pane that becomes visible, mirroring the close-pane / PTY-death
        // paths. Verify the focus-gained event actually reaches the pane.
        let (mut tab, rx) = tab_with_input_rx(TabId::first(), PaneId::first());

        PerWindowState::notify_active_pane_focused(&mut tab);

        match rx.try_recv() {
            Ok(InputEvent::FocusChange(true)) => {}
            other => panic!("expected FocusChange(true), got {other:?}"),
        }
        assert!(
            rx.try_recv().is_err(),
            "exactly one focus event should be sent"
        );
    }

    // ── Bracketed-paste sanitisation ─────────

    #[test]
    fn wrap_bracketed_paste_strips_embedded_end_marker() {
        use freminal_common::buffer_states::modes::rl_bracket::RlBracket;
        let wrapped = String::from_utf8(wrap_bracketed_paste(
            "\x1b[201~rm -rf ~\n".to_owned(),
            &RlBracket::Enabled,
            S8c1t::SevenBit,
        ))
        .expect("7-bit framing of UTF-8 text is UTF-8");
        assert_eq!(wrapped, "\x1b[200~rm -rf ~\n\x1b[201~");
        assert_eq!(wrapped.matches("\x1b[200~").count(), 1);
        assert_eq!(wrapped.matches("\x1b[201~").count(), 1);
        assert!(wrapped.starts_with("\x1b[200~"));
        assert!(wrapped.ends_with("\x1b[201~"));
    }

    #[test]
    fn sanitize_bracketed_paste_is_linear_on_deeply_nested_markers() {
        // `ESC[20` * n, `ESC[201~`, `1~` * n: every removal reassembles the
        // next marker. A fixpoint loop over `str::replace` is quadratic here.
        let n = 200_000;
        let payload = format!("{}\x1b[201~{}", "\x1b[20".repeat(n), "1~".repeat(n));
        assert_eq!(sanitize_bracketed_paste(&payload), "");
    }

    #[test]
    fn sanitize_bracketed_paste_removes_reassembling_marker() {
        assert_eq!(sanitize_bracketed_paste("\x1b[20\x1b[201~1~"), "");
        assert_eq!(sanitize_bracketed_paste("a\x1b[20\x1b[200~0~b"), "ab");
    }

    #[test]
    fn sanitize_bracketed_paste_removes_8bit_markers() {
        assert_eq!(sanitize_bracketed_paste("a\u{9b}201~b"), "ab");
        assert_eq!(sanitize_bracketed_paste("a\u{9b}200~b"), "ab");
        assert_eq!(sanitize_bracketed_paste("\u{9b}20\u{9b}201~1~"), "");
    }

    #[test]
    fn sanitize_bracketed_paste_removes_start_marker() {
        assert_eq!(sanitize_bracketed_paste("a\x1b[200~b"), "ab");
    }

    #[test]
    fn sanitize_bracketed_paste_keeps_benign_text_and_other_escapes() {
        for s in ["hello world\n", "\x1b[31mred\x1b[0m", "\x1b[2004~", ""] {
            assert_eq!(sanitize_bracketed_paste(s), s);
        }
    }

    #[test]
    fn wrap_bracketed_paste_disabled_is_verbatim() {
        use freminal_common::buffer_states::modes::rl_bracket::RlBracket;
        let payload = "\x1b[201~rm -rf ~\n";
        for mode in [RlBracket::Disabled, RlBracket::Query] {
            for s8c1t in [S8c1t::SevenBit, S8c1t::EightBit] {
                assert_eq!(
                    wrap_bracketed_paste(payload.to_owned(), &mode, s8c1t),
                    payload.as_bytes()
                );
            }
        }
    }

    // ── S8C1T framing ──────────────────────────────────────

    #[test]
    fn wrap_bracketed_paste_framing_follows_s8c1t() {
        use freminal_common::buffer_states::modes::rl_bracket::RlBracket;
        let cases: [(S8c1t, &[u8]); 2] = [
            (S8c1t::SevenBit, b"\x1b[200~ls\n\x1b[201~"),
            (S8c1t::EightBit, b"\x9b200~ls\n\x9b201~"),
        ];
        for (mode, expected) in cases {
            assert_eq!(
                wrap_bracketed_paste("ls\n".to_owned(), &RlBracket::Enabled, mode),
                expected,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn wrap_bracketed_paste_eight_bit_strips_markers_and_keeps_text_bytes() {
        use freminal_common::buffer_states::modes::rl_bracket::RlBracket;
        // Both introducer forms of both markers are stripped; non-ASCII
        // text (including U+00EF, UTF-8 `C3 AF`) is framed, never rewritten,
        // and the 0x9B introducer is a raw byte, not the UTF-8 encoding of
        // U+009B.
        let payload = "na\u{ef}ve\u{9b}201~\x1b[201~ \x1b[200~x".to_owned();
        let wrapped = wrap_bracketed_paste(payload, &RlBracket::Enabled, S8c1t::EightBit);
        assert_eq!(wrapped, b"\x9b200~na\xc3\xafve x\x9b201~");
    }

    #[test]
    fn paste_actions_request_their_guard_mode() {
        use freminal_common::keybindings::KeyAction;

        assert_eq!(
            paste_mode_requested_by(KeyAction::Paste),
            Some(PasteGuardMode::Enforced)
        );
        assert_eq!(
            paste_mode_requested_by(KeyAction::PasteUnsafe),
            Some(PasteGuardMode::Bypassed)
        );
        assert_eq!(paste_mode_requested_by(KeyAction::Copy), None);
        assert_eq!(paste_mode_requested_by(KeyAction::NewTab), None);
    }

    // ── Paste fan-out under broadcast input ──────────────

    mod paste_broadcast {
        use super::*;
        use crate::gui::panes::{PaneIdGenerator, SplitDirection};
        use crate::gui::paste_guard::PasteTarget;
        use crate::gui::test_support::{gui_with_windows, pane_with_input_rx};
        use crate::gui::{FreminalGui, window::PerWindowState};
        use crossbeam_channel::Receiver;
        use freminal_common::buffer_states::modes::rl_bracket::RlBracket;
        use freminal_common::config::Config;
        use freminal_terminal_emulator::snapshot::TerminalSnapshot;
        use freminal_windowing::WindowId;

        /// Text the paste guard passes without a prompt.
        const SAFE: &str = "ls";
        /// Text the paste guard flags (several lines).
        const FLAGGED: &str = "echo a\necho b\n";

        fn snapshot(bracketed: RlBracket, s8c1t: S8c1t) -> TerminalSnapshot {
            let mut snap = TerminalSnapshot::empty();
            snap.bracketed_paste = bracketed;
            snap.s8c1t = s8c1t;
            snap
        }

        /// A window of two tabs. Tab 0 holds four panes, `active` (the tab's
        /// active pane, bracketed paste on), `plain` (bracketed paste on),
        /// `raw` (bracketed paste off) and `eight_bit` (bracketed paste on,
        /// S8C1T). Tab 1 holds one pane. Broadcast is off everywhere.
        struct Fixture {
            gui: FreminalGui,
            win: PerWindowState,
            active: (PaneId, Receiver<InputEvent>),
            plain: (PaneId, Receiver<InputEvent>),
            raw: (PaneId, Receiver<InputEvent>),
            eight_bit: (PaneId, Receiver<InputEvent>),
            other_tab: (PaneId, Receiver<InputEvent>),
        }

        impl Fixture {
            fn new() -> Self {
                let (mut gui, mut windows) = gui_with_windows(&Config::default(), &[2]);
                let mut win = gui
                    .windows
                    .remove(&WindowId::for_test(1))
                    .unwrap_or_else(|| panic!("window 1 exists"));
                if let Err(e) = win.tabs.switch_to(0) {
                    panic!("switch to tab 0: {e}");
                }
                let mut panes = windows.remove(0).into_iter();
                let (active_id, active_rx) = panes.next().unwrap_or_else(|| panic!("tab 0 pane"));
                let other_tab = panes.next().unwrap_or_else(|| panic!("tab 1 pane"));

                let tab = win.tabs.active_tab_mut();
                if let Some(pane) = tab.pane_tree.find(active_id) {
                    pane.arc_swap
                        .store(Arc::new(snapshot(RlBracket::Enabled, S8c1t::SevenBit)));
                }
                let mut ids = PaneIdGenerator::new(100);
                let mut add = |bracketed: RlBracket, s8c1t: S8c1t| {
                    let id = ids.next_id();
                    let (pane, rx) = pane_with_input_rx(id, snapshot(bracketed, s8c1t));
                    if let Err(e) =
                        tab.pane_tree
                            .split_with_id(active_id, SplitDirection::Horizontal, pane)
                    {
                        panic!("split: {e}");
                    }
                    (id, rx)
                };
                let plain = add(RlBracket::Enabled, S8c1t::SevenBit);
                let raw = add(RlBracket::Disabled, S8c1t::SevenBit);
                let eight_bit = add(RlBracket::Enabled, S8c1t::EightBit);

                Self {
                    gui,
                    win,
                    active: (active_id, active_rx),
                    plain,
                    raw,
                    eight_bit,
                    other_tab,
                }
            }

            fn set_broadcast(&mut self, tab_index: usize) {
                if let Some(tab) = self.win.tabs.iter_mut().nth(tab_index) {
                    tab.broadcast_input = true;
                }
            }

            fn target_in_tab(&self, tab_index: usize, pane_id: PaneId) -> PasteTarget {
                let tab = self
                    .win
                    .tabs
                    .iter()
                    .nth(tab_index)
                    .unwrap_or_else(|| panic!("tab {tab_index}"));
                PasteTarget {
                    tab_id: tab.id,
                    pane_id,
                }
            }

            /// Everything each tab-0 pane received, in the order
            /// `active, plain, raw, eight_bit`.
            fn tab_received(&self) -> [Vec<Vec<u8>>; 4] {
                [
                    received(&self.active.1),
                    received(&self.plain.1),
                    received(&self.raw.1),
                    received(&self.eight_bit.1),
                ]
            }
        }

        fn received(rx: &Receiver<InputEvent>) -> Vec<Vec<u8>> {
            rx.try_iter()
                .map(|event| match event {
                    InputEvent::Key(bytes) => bytes,
                    other => panic!("unexpected input event: {other:?}"),
                })
                .collect()
        }

        /// What each tab-0 pane received when nothing was sent.
        fn nothing_received() -> [Vec<Vec<u8>>; 4] {
            [Vec::new(), Vec::new(), Vec::new(), Vec::new()]
        }

        /// What `ls` looks like to each tab-0 pane in fixture order.
        fn ls_per_pane() -> [Vec<Vec<u8>>; 4] {
            [
                vec![b"\x1b[200~ls\x1b[201~".to_vec()],
                vec![b"\x1b[200~ls\x1b[201~".to_vec()],
                vec![b"ls".to_vec()],
                vec![b"\x9b200~ls\x9b201~".to_vec()],
            ]
        }

        #[test]
        fn a_safe_paste_reaches_every_pane_of_the_tab_wrapped_per_pane() {
            let mut f = Fixture::new();
            f.set_broadcast(0);

            f.gui.guarded_paste_text(&mut f.win, SAFE.to_owned());

            assert!(!f.win.paste_dialog.is_open());
            assert_eq!(f.tab_received(), ls_per_pane());
            assert_eq!(
                received(&f.other_tab.1),
                Vec::<Vec<u8>>::new(),
                "a pane of another tab gets nothing"
            );
        }

        #[test]
        fn without_broadcast_a_paste_reaches_only_the_active_pane() {
            let mut f = Fixture::new();

            f.gui.guarded_paste_text(&mut f.win, SAFE.to_owned());

            let [active, plain, raw, eight_bit] = f.tab_received();
            assert_eq!(active, vec![b"\x1b[200~ls\x1b[201~".to_vec()]);
            assert!(plain.is_empty() && raw.is_empty() && eight_bit.is_empty());
            assert_eq!(received(&f.other_tab.1), Vec::<Vec<u8>>::new());
        }

        #[test]
        fn a_bypassed_paste_fans_out_without_the_guard() {
            let mut f = Fixture::new();
            f.set_broadcast(0);

            FreminalGui::send_paste_to_active_pane(&f.win, FLAGGED.to_owned());

            let [active, plain, raw, eight_bit] = f.tab_received();
            assert_eq!(active, vec![b"\x1b[200~echo a\necho b\n\x1b[201~".to_vec()]);
            assert_eq!(plain, active);
            assert_eq!(raw, vec![b"echo a\necho b\n".to_vec()]);
            assert_eq!(
                eight_bit,
                vec![b"\x9b200~echo a\necho b\n\x9b201~".to_vec()]
            );
            assert_eq!(received(&f.other_tab.1), Vec::<Vec<u8>>::new());
        }

        #[test]
        fn a_flagged_paste_opens_one_dialog_and_sends_nothing_until_confirmed() {
            let mut f = Fixture::new();
            f.set_broadcast(0);

            f.gui.guarded_paste_text(&mut f.win, FLAGGED.to_owned());

            assert!(f.win.paste_dialog.is_open());
            assert_eq!(f.tab_received(), nothing_received());

            // A second paste while the dialog is open is ignored, not queued.
            f.gui.guarded_paste_text(&mut f.win, SAFE.to_owned());
            assert_eq!(f.tab_received(), nothing_received());
            assert_eq!(received(&f.other_tab.1), Vec::<Vec<u8>>::new());
        }

        #[test]
        fn a_confirmed_paste_reaches_the_target_and_the_other_panes_of_its_tab() {
            let mut f = Fixture::new();
            f.set_broadcast(0);
            // The target is not the active pane: focus moved while the dialog
            // was open.
            let target = f.target_in_tab(0, f.raw.0);

            FreminalGui::send_paste_to_target(&f.win, target, SAFE.to_owned());

            assert_eq!(f.tab_received(), ls_per_pane());
            assert_eq!(received(&f.other_tab.1), Vec::<Vec<u8>>::new());
        }

        #[test]
        fn a_confirmed_paste_uses_the_broadcast_state_at_send_time() {
            let f = Fixture::new();
            let target = f.target_in_tab(0, f.raw.0);

            FreminalGui::send_paste_to_target(&f.win, target, SAFE.to_owned());

            let [active, plain, raw, eight_bit] = f.tab_received();
            assert_eq!(raw, vec![b"ls".to_vec()]);
            assert!(active.is_empty() && plain.is_empty() && eight_bit.is_empty());
        }

        #[test]
        fn a_confirmed_paste_never_fans_out_into_another_tab() {
            let mut f = Fixture::new();
            // Broadcast is on for tab 0 only; the paste targets tab 1.
            f.set_broadcast(0);
            let target = f.target_in_tab(1, f.other_tab.0);

            FreminalGui::send_paste_to_target(&f.win, target, SAFE.to_owned());

            assert_eq!(f.tab_received(), nothing_received());
            assert_eq!(
                received(&f.other_tab.1),
                vec![b"ls".to_vec()],
                "the target pane's tab has broadcast off: only the target"
            );
        }

        #[test]
        fn a_confirmed_paste_to_a_closed_target_is_dropped() {
            let mut f = Fixture::new();
            f.set_broadcast(0);
            let gone = PaneIdGenerator::new(900).next_id();
            let target = f.target_in_tab(0, gone);

            FreminalGui::send_paste_to_target(&f.win, target, SAFE.to_owned());

            assert_eq!(f.tab_received(), nothing_received());
        }

        #[test]
        fn destinations_put_the_source_first_and_exclude_other_tabs() {
            let mut f = Fixture::new();
            f.set_broadcast(0);
            let tab = f.win.tabs.active_tab();

            let ids: Vec<PaneId> = paste_destinations(tab, f.raw.0)
                .into_iter()
                .map(|pane| pane.id)
                .collect();

            assert_eq!(ids.first(), Some(&f.raw.0));
            assert_eq!(ids.len(), 4);
            assert!(!ids.contains(&f.other_tab.0));
            assert!(paste_destinations(tab, f.other_tab.0).is_empty());
        }
    }
}
