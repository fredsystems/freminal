// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use egui;
use freminal_common::buffer_states::modes::s8c1t::S8c1t;
use freminal_common::config::{FreminalToastCategory, KittyClipboardReadPolicy};
use freminal_terminal_emulator::{input::Introducer, io::InputEvent};
use tracing::{debug, error, trace, warn};

use super::action_applicability::ActionApplicability;
use super::app_impl::TabBarVisibility;
use super::group_editor::GroupEditor;
use super::panes::copy_request::{CopyDestination, SelectionAfterCopy};
use super::panes::reflow_anchors::follow_reflow;
use super::panes::{
    MoveDirection, MoveOutcome, Pane, PaneError, PaneId, PaneInputGate, PaneLife, PaneTree,
};
use super::session::{LayoutFileName, layout_file_name};
use super::tab_groups::TabGroupId;
use super::tab_spawning::TabPlacement;
use super::tabs::{Tab, TabId, TabManager};
use super::terminal::input::{
    TerminalResetRequest, dispatch_binding_action, request_terminal_reset,
};
use super::terminal::primary_selection::publish_settled_selection;
use super::toast::{ToastKind, ToastPlacement};
use super::view_state::{PasteAudience, PasteGuardMode};
use super::window::PerWindowState;
use super::window_overlay::PaneSurface;

/// The headline of the toast that says Reset Terminal did nothing because the
/// pane's program has exited.
const HELD_PANE_RESET_TITLE: &str = "Program has exited";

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

    // The tab is the visible one now, so the pane the user lands on is seen
    // whether or not the tab changed; only a tab switch clears its bell.
    if let Some(new_pane) = tab.pane_tree.find_mut(pane) {
        if switched {
            new_pane.mark_seen();
        } else {
            new_pane.acknowledge_program_status();
        }
    }

    PaneFocusOutcome::Focused
}

/// Whether the tab that becomes active when a tab closes is being shown to the
/// user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabCloseActivation {
    /// The closing tab is the one in view, so the tab that takes its place
    /// becomes visible: its pane is acknowledged and told it is focused.
    RevealSuccessor,
    /// The closing tab was only made active temporarily, to operate on a tab
    /// in the background, and the caller restores the tab that was in view.
    /// Nothing that slides into the active slot is acknowledged or told it is
    /// focused, because it never becomes visible.
    Background,
}

/// What [`PerWindowState::select_all_in_active_pane`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SelectAllOutcome {
    /// The active pane's whole visible window is now selected.
    Selected,
    /// The active tab has no active pane. Nothing was changed.
    NoActivePane,
}

/// Whether a request to switch tabs brought a different tab into view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabArrival {
    /// A different tab is now active.
    Arrived,
    /// The tab that was in view still is.
    Stayed,
}

/// What one call to [`PerWindowState::sync_tab_font`] did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TabFontSync {
    /// The font size in points the window now draws at: the active tab's font
    /// zoom applied to the configured size.
    pub(super) effective_size: f32,
    /// Whether the display scale changed. Independent of `size_changed`: both
    /// can be true at once.
    pub(super) ppp_changed: bool,
    /// Whether the font size changed.
    pub(super) size_changed: bool,
}

impl PerWindowState {
    /// Select the visible window of the active pane.
    ///
    /// The one definition of Select All, shared by the menu entry and the
    /// `SelectAll` key binding. The selection settles at once, so it is also
    /// offered to the PRIMARY selection when that is enabled.
    ///
    /// The pane's row anchors first follow every reflow the newest snapshot
    /// carries. The selection is made in that snapshot's row numbers, so a
    /// reflow the view had not applied yet would otherwise be translated onto
    /// the new selection by the next frame.
    pub(super) fn select_all_in_active_pane(&mut self) -> SelectAllOutcome {
        let primary_selection = self.terminal_widget.primary_selection_policy();
        let Some(pane) = self.tabs.active_tab_mut().active_pane_mut() else {
            return SelectAllOutcome::NoActivePane;
        };
        let snap = pane.arc_swap.load();
        follow_reflow(&mut pane.view_state, &snap, &pane.input_tx);
        pane.view_state.selection.select_all(&snap);
        publish_settled_selection(primary_selection, &mut pane.view_state, &pane.input_tx);
        SelectAllOutcome::Selected
    }

    /// Close the tab at `index`. When it is the visible tab, the tab that
    /// takes its place is revealed: see [`TabCloseActivation::RevealSuccessor`].
    pub(super) fn close_tab(&mut self, index: usize) {
        self.close_tab_with(index, TabCloseActivation::RevealSuccessor);
    }

    /// Close the tab at `index` and, per `activation`, say whether the tab
    /// that ends up active is being shown to the user.
    pub(super) fn close_tab_with(&mut self, index: usize, activation: TabCloseActivation) {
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
        // unchanged, so it must NOT receive a spurious focus event. A caller
        // that made the tab active only to operate on it says so with
        // `Background`: the tab that slides into its place is not shown.
        let closing_active_tab =
            index == self.tabs.active_index() && activation == TabCloseActivation::RevealSuccessor;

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

    /// Close every tab of group `id`, each the way [`Self::close_tab`] closes a
    /// single tab. The prompt, if any, has already been answered.
    ///
    /// The tabs are collected by id first, because indices shift as tabs
    /// close, and the active tab goes last so only the final close hands focus
    /// to a tab that stays. A group that no longer exists, or that holds every
    /// tab of the window, changes nothing: the window is never closed here.
    pub(super) fn close_group(&mut self, id: TabGroupId) {
        let members: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|t| t.group() == Some(id))
            .map(|t| t.id)
            .collect();
        self.close_tabs_by_id(&members);
    }

    /// Close the tabs `ids` that still exist, each the way
    /// [`Self::close_tab`] closes a single tab.
    ///
    /// Indices shift as tabs close, so the tabs are looked up by id, and the
    /// active tab goes last so only the final close hands focus to a tab that
    /// stays. If that would close every tab of the window nothing changes: the
    /// window is never closed here.
    pub(super) fn close_tabs_by_id(&mut self, ids: &[TabId]) {
        let mut present: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|t| ids.contains(&t.id))
            .map(|t| t.id)
            .collect();
        if present.is_empty() || present.len() >= self.tabs.tab_count() {
            return;
        }
        let active = self.tabs.active_tab().id;
        present.sort_by_key(|tab| *tab == active);
        for tab in present {
            if let Some(index) = self.tabs.iter().position(|t| t.id == tab) {
                self.close_tab(index);
            }
        }
    }

    /// Put the tab at `index` in a new group. A tab index that does not exist
    /// is logged and changes nothing.
    fn add_tab_to_new_group(&mut self, index: usize) {
        let result = self.settling_active_tab_change("AddToNewGroup", |win| {
            win.tabs.create_group_from_tab(index)
        });
        match result {
            // The new group is unnamed: its editor opens at once to name it.
            Ok(id) => self.group_editor = Some(GroupEditor::open(id, "")),
            Err(e) => {
                warn!("TabBarAction::AddToNewGroup: create_group_from_tab({index}) failed: {e}");
            }
        }
    }

    /// Move the tab at `index` to the end of group `id`. An unknown tab or
    /// group is logged and changes nothing.
    fn add_tab_to_existing_group(&mut self, index: usize, id: TabGroupId) {
        let result = self
            .settling_active_tab_change("AddToGroup", |win| win.tabs.add_tab_to_group(index, id));
        if let Err(e) = result {
            warn!("TabBarAction::AddToGroup: add_tab_to_group({index}) failed: {e}");
        }
    }

    /// Take the tab at `index` out of its group. A tab index that does not
    /// exist is logged and changes nothing.
    fn remove_tab_from_its_group(&mut self, index: usize) {
        let result = self.settling_active_tab_change("RemoveFromGroup", |win| {
            win.tabs.remove_tab_from_group(index)
        });
        if let Err(e) = result {
            warn!("TabBarAction::RemoveFromGroup: remove_tab_from_group({index}) failed: {e}");
        }
    }

    /// Run `change` on the window and settle a tab switch if it changed which
    /// tab is active.
    ///
    /// The comparison is by tab id, not index: moving a tab or a group shifts
    /// indices while the same tab stays in view, and settling acknowledges the
    /// program status of the tab arrived at.
    fn settling_active_tab_change<T>(
        &mut self,
        site: &str,
        change: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let previous_id = self.tabs.active_tab().id;
        let result = change(self);
        if self.tabs.active_tab().id != previous_id {
            // A different tab is in view, whatever index it has: a tab placed
            // at the previous active tab's index is an arrival too.
            self.settle_arrival(TabArrival::Arrived, site);
        }
        result
    }

    /// Send `FocusChange(true)` to the active pane of `tab`.
    ///
    /// Used by the tab-close path so the pane that becomes visible learns it
    /// is focused. A send failure is logged but non-fatal (the pane may be
    /// mid-teardown).
    fn notify_active_pane_focused(tab: &mut super::tabs::Tab) {
        if let Some(pane) = tab.active_pane_mut() {
            // The tab that slid into view is the one the user now sees.
            pane.mark_seen();
            let pane_id = pane.id;
            if let Err(e) = pane.input_tx.send(InputEvent::FocusChange(true)) {
                error!("Failed to send FocusChange(true) to pane {pane_id} on tab close: {e}");
            }
        }
    }

    pub(super) fn switch_to_tab_n(&mut self, index: usize) {
        let previous = self.tabs.active_index();
        if let Err(e) = self.tabs.switch_to(index) {
            trace!("Cannot switch to tab {index}: {e}");
        } else {
            self.settle_tab_switch(previous, "switch_to_tab_n");
        }
    }

    /// A request to switch tabs succeeded while the tab at `previous` was
    /// active. The bell of the active tab's pane clears either way, as it
    /// always has. Its program-status records are acknowledged only if the
    /// request really moved to another tab: asking for the tab already in view
    /// (or stepping to the next one in a window of one) arrives nowhere, so an
    /// unseen `done` or `error` stays showing.
    pub(super) fn settle_tab_switch(&mut self, previous: usize, site: &str) {
        let arrival = if self.tabs.active_index() == previous {
            TabArrival::Stayed
        } else {
            TabArrival::Arrived
        };
        self.settle_arrival(arrival, site);
    }

    /// Settle the active tab's pane after a request to switch tabs: marked
    /// seen on an arrival, its bell cleared otherwise.
    fn settle_arrival(&mut self, arrival: TabArrival, site: &str) {
        let Some(pane) = self.tabs.active_tab_mut().active_pane_mut() else {
            warn!("{site}: active tab has no active pane");
            return;
        };
        match arrival {
            TabArrival::Arrived => pane.mark_seen(),
            TabArrival::Stayed => pane.clear_bell(),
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
        let zoom = &mut self.tabs.active_tab_mut().font_zoom;
        zoom.adjust(base_font_size, delta);
        let effective = zoom.effective_size(base_font_size);
        self.terminal_widget.apply_font_zoom(effective);
        self.invalidate_all_pane_atlases();
    }

    /// Bring the window's font manager to the display scale and to the font
    /// size of the active tab: the configured size with that tab's zoom.
    ///
    /// Call this before `cell_size()` is read in a frame: otherwise the first
    /// frame after a display scale change, or after switching to a tab of
    /// another font size, lays out with stale metrics. The font manager holds
    /// one size at a time per window, so the size follows the tab in view. It
    /// runs every frame and is cheap when nothing changed. On a change every
    /// pane's atlas and cached content are dropped, so glyphs are rasterised
    /// at the new size.
    pub(super) fn sync_tab_font(
        &mut self,
        base_font_size: f32,
        pixels_per_point: f32,
    ) -> TabFontSync {
        let ppp_changed = self.terminal_widget.sync_pixels_per_point(pixels_per_point);
        let effective_size = self
            .tabs
            .active_tab()
            .font_zoom
            .effective_size(base_font_size);
        let size_changed = self.terminal_widget.apply_font_zoom(effective_size);
        let sync = TabFontSync {
            effective_size,
            ppp_changed,
            size_changed,
        };
        if sync.ppp_changed || sync.size_changed {
            self.invalidate_all_pane_atlases();
        }
        sync
    }

    /// Make `pane` the active pane of the active tab.
    ///
    /// Sends the usual `FocusChange(false)` to the pane that loses focus and
    /// `FocusChange(true)` to the pane that gains it. A pane that is already
    /// active changes nothing and requests nothing.
    ///
    /// Every caller runs after the active-pane border and cursor were drawn
    /// (a click or hover over an inactive pane, the end of a divider drag, a
    /// directional focus key), so a real switch requests a follow-up frame.
    pub(super) fn focus_pane_in_active_tab(&mut self, pane: PaneId) {
        let tab = self.tabs.active_tab_mut();
        let old_active = tab.active_pane;
        if old_active == pane {
            return;
        }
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
        // The active tab is the one in view, so the pane focused is seen.
        if let Some(new_pane) = tab.pane_tree.find_mut(pane) {
            new_pane.acknowledge_program_status();
        }
        self.follow_up.request();
    }

    /// Take the oldest queued paste of the active pane, if any.
    ///
    /// Only the active pane's queue is read: a pane that is not active keeps
    /// its pastes until the user returns to it. Nothing is taken while the
    /// paste prompt is queued: the paste being confirmed owns the prompt,
    /// and a queued one waits behind it (in order, whatever its guard mode)
    /// instead of being dropped. Other consent prompts do not hold pastes
    /// back. A caller drains by calling this until it returns `None`; handling
    /// a flagged paste opens the prompt, which ends the drain until the user
    /// resolves it, and the frame that resolves it runs the drain again after
    /// the prompt was shown.
    ///
    /// A taken paste opens the paste prompt or reaches the PTY after the
    /// prompt was drawn, so it requests a follow-up frame; no paste requests
    /// nothing, so a prompt left open does not repaint on its own.
    pub(super) fn take_pending_paste(&mut self) -> Option<super::view_state::PendingPaste> {
        if self.consent.has_paste() {
            return None;
        }
        let pending = self
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .and_then(|pane| pane.view_state.pending_pastes.pop_front());
        if pending.is_some() {
            self.follow_up.request();
        }
        pending
    }

    /// Take the close-pane request set by the menu or the key binding, and
    /// say whether one was pending. A pending close changes the pane set
    /// after it was drawn, so it requests a follow-up frame.
    pub(super) fn take_pending_close_pane(&mut self) -> PendingClosePane {
        if std::mem::take(&mut self.pending_close_pane) {
            self.follow_up.request();
            PendingClosePane::Pending
        } else {
            PendingClosePane::NotPending
        }
    }

    /// Take the directional focus request set by a key binding, if any. A
    /// pending request moves focus after the active border was drawn, so it
    /// requests a follow-up frame.
    pub(super) const fn take_pending_focus_direction(
        &mut self,
    ) -> Option<freminal_common::keybindings::KeyAction> {
        let direction = self.pending_focus_direction.take();
        if direction.is_some() {
            self.follow_up.request();
        }
        direction
    }
}

/// Whether a close-pane request was pending when
/// [`PerWindowState::take_pending_close_pane`] ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PendingClosePane {
    /// A close-pane request was pending and is now consumed.
    Pending,
    /// No close-pane request was pending.
    NotPending,
}

impl super::FreminalGui {
    /// Close pane `target`, in whichever tab holds it. A pane no tab holds
    /// any more changes nothing.
    pub(super) fn close_pane(ui: &egui::Ui, win: &mut PerWindowState, target: PaneId) {
        let visible = win.tabs.active_index();
        let Some((index, tab)) =
            (win.tabs.iter_mut().enumerate()).find(|(_, tab)| tab.pane_tree.find(target).is_some())
        else {
            return;
        };

        match tab.pane_tree.close(target) {
            Ok(_closed) => {
                tab.end_zoom_that_hides_nothing();
                if let Ok(panes) = tab.pane_tree.iter_panes_mut() {
                    for pane in panes {
                        pane.view_state.forget_sent_size();
                    }
                }
                if tab.active_pane == target
                    && let Ok(panes) = tab.pane_tree.iter_panes()
                    && let Some(first) = panes.first()
                {
                    let new_id = first.id;
                    if let Err(e) = first.input_tx.send(InputEvent::FocusChange(true)) {
                        error!("Failed to send FocusChange(true) to pane {new_id}: {e}");
                    }
                    tab.active_pane = new_id;
                    // The pane left in view is the one the user now sees; a
                    // background tab's keeps what it has not been shown.
                    if index == visible
                        && let Some(new_pane) = tab.pane_tree.find_mut(new_id)
                    {
                        new_pane.acknowledge_program_status();
                    }
                }
            }
            Err(super::panes::PaneError::CannotCloseLastPane) => {
                if win.tabs.tab_count() <= 1 {
                    // Last pane in last tab — close this window.
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
                win.close_tab(index);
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
            win.focus_pane_in_active_tab(*new_id);
        }
    }

    pub(super) fn dispatch_tab_bar_action(
        &self,
        action: super::TabBarAction,
        win: &mut PerWindowState,
    ) {
        // The menu and tab bar were drawn before this action applies, so any
        // real action leaves them showing the old state until the next frame.
        if !matches!(action, super::TabBarAction::None) {
            win.follow_up.request();
        }

        match action {
            super::TabBarAction::NewTab => self.spawn_new_tab(win),
            super::TabBarAction::SwitchTo(i) => {
                let previous = win.tabs.active_index();
                if let Err(e) = win.tabs.switch_to(i) {
                    error!("Failed to switch tab: {e}");
                } else {
                    win.settle_tab_switch(previous, "TabBarAction::SwitchTo");
                }
            }
            super::TabBarAction::NextTab => {
                let previous = win.tabs.active_index();
                win.tabs.next_tab();
                win.settle_tab_switch(previous, "TabBarAction::NextTab");
            }
            super::TabBarAction::PrevTab => {
                let previous = win.tabs.active_index();
                win.tabs.prev_tab();
                win.settle_tab_switch(previous, "TabBarAction::PrevTab");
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
            super::TabBarAction::MoveGroup { group, to } => {
                if let Err(e) = win.tabs.move_group(group, to) {
                    warn!("TabBarAction::MoveGroup: move_group({group:?}, {to}) failed: {e}");
                }
            }
            super::TabBarAction::ToggleGroupCollapsed(id) => {
                // Collapsing the group that holds the active tab moves the
                // active tab out of it, so the switch is settled like any
                // other (compared by tab id). A collapse that leaves no tab to
                // show, or a group that no longer exists, changes nothing.
                win.settling_active_tab_change("ToggleGroupCollapsed", |win| {
                    toggle_group_collapsed(win, id);
                });
            }
            super::TabBarAction::AddToNewGroup(i) => win.add_tab_to_new_group(i),
            super::TabBarAction::AddToGroup(i, id) => win.add_tab_to_existing_group(i, id),
            super::TabBarAction::RemoveFromGroup(i) => win.remove_tab_from_its_group(i),
            super::TabBarAction::NewTabInGroup(id) => {
                win.settling_active_tab_change("NewTabInGroup", |win| {
                    self.spawn_tab_placed(win, TabPlacement::EndOfGroup(id));
                });
            }
            super::TabBarAction::RenameGroup(id, name) => {
                // The model trims the name and treats a blank one as none.
                if let Err(e) = win.tabs.set_group_name(id, Some(name)) {
                    warn!("TabBarAction::RenameGroup: set_group_name failed: {e}");
                }
            }
            super::TabBarAction::SetGroupColor(id, color) => {
                if let Err(e) = win.tabs.set_group_color(id, color) {
                    warn!("TabBarAction::SetGroupColor: set_group_color failed: {e}");
                }
            }
            super::TabBarAction::Ungroup(id) => {
                if let Err(e) = win.tabs.ungroup(id) {
                    warn!("TabBarAction::Ungroup: ungroup failed: {e}");
                }
            }
            super::TabBarAction::CloseGroup(id) => self.guarded_close_group(win, id),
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
    /// This is also the way to run any [`KeyAction`] that did not come from a
    /// key: pushing it onto that queue has the effect its bound key has in the
    /// active pane. Actions local to the active pane (Copy, Select All, scrolling,
    /// folds, copies of a command's output, clearing and resetting) are applied
    /// here. Every other action
    /// (`OpenSearch`, `SaveLayout`, etc.) is pushed onto `all_deferred_actions`
    /// and dispatched later by `dispatch_deferred_action` with full GUI state.
    /// The match names every action, so a new one has to choose its route.
    ///
    /// Actions applied at the input layer do not build on each other within a
    /// frame. Each one first resets the view's scroll offset to the published
    /// snapshot's, and so does the pane loop before it handles that frame's
    /// keys and wheel. What an earlier one did to the offset is therefore lost
    /// to whatever comes next, until the PTY thread has published a snapshot
    /// that includes it.
    ///
    /// [`KeyAction`]: freminal_common::keybindings::KeyAction
    pub(super) fn dispatch_menu_action(
        win: &mut PerWindowState,
        action: freminal_common::keybindings::KeyAction,
        all_deferred_actions: &mut Vec<freminal_common::keybindings::KeyAction>,
    ) {
        use freminal_common::keybindings::KeyAction;

        match action {
            KeyAction::Copy => Self::copy_active_pane_selection(win),
            KeyAction::Paste => {
                // Defer to `dispatch_deferred_action` so the smart paste guard
                // can analyze the clipboard with access to the live
                // config and the per-window confirm dialog. Unifies the menu
                // paste path with the keybinding and egui-event paste paths.
                all_deferred_actions.push(KeyAction::Paste);
            }
            KeyAction::SelectAll => {
                if win.select_all_in_active_pane() == SelectAllOutcome::NoActivePane {
                    warn!("Menu SelectAll: active tab has no active pane");
                }
            }
            KeyAction::ResetTerminal => {
                // The same request the bound key makes at the input layer, so
                // the menu entry and the key cannot diverge. It acts on the
                // active pane only.
                let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() else {
                    warn!("Menu ResetTerminal: active tab has no active pane");
                    return;
                };
                // A pane whose program has exited was sent nothing: record
                // which pane it was so the frame step that raises the toast
                // (which this associated function cannot do) anchors it
                // there, whatever is active by then.
                let pane_id = pane.id;
                if request_terminal_reset(&pane.input_tx, pane.life)
                    == TerminalResetRequest::PaneHeld
                {
                    win.refused_resets.push(pane_id);
                }
            }
            // Handled only at the input layer: the deferred pipeline drops
            // them, because by then the active pane need not be the one a key
            // was pressed in.
            KeyAction::ScrollPageUp
            | KeyAction::ScrollPageDown
            | KeyAction::ScrollToTop
            | KeyAction::ScrollToBottom
            | KeyAction::ScrollLineUp
            | KeyAction::ScrollLineDown
            | KeyAction::ClearScrollback
            | KeyAction::FoldPreviousCommand
            | KeyAction::FoldAll
            | KeyAction::UnfoldAll
            | KeyAction::CopyLastCommandOutput
            | KeyAction::CopyCommandOutputAtCursor => {
                Self::dispatch_input_layer_action(win, action, all_deferred_actions);
            }
            // Everything else needs full GUI state — route through the
            // existing deferred-action pipeline.
            KeyAction::NewTab
            | KeyAction::NewTabWithPreset
            | KeyAction::SwitchPreset
            | KeyAction::CloseTab
            | KeyAction::NextTab
            | KeyAction::PrevTab
            | KeyAction::SwitchToTab1
            | KeyAction::SwitchToTab2
            | KeyAction::SwitchToTab3
            | KeyAction::SwitchToTab4
            | KeyAction::SwitchToTab5
            | KeyAction::SwitchToTab6
            | KeyAction::SwitchToTab7
            | KeyAction::SwitchToTab8
            | KeyAction::SwitchToTab9
            | KeyAction::MoveTabLeft
            | KeyAction::MoveTabRight
            | KeyAction::RenameTab
            | KeyAction::AddTabToNewGroup
            | KeyAction::RemoveTabFromGroup
            | KeyAction::ToggleTabGroupCollapsed
            | KeyAction::PasteUnsafe
            | KeyAction::OpenSearch
            | KeyAction::SearchNext
            | KeyAction::SearchPrev
            | KeyAction::PrevCommand
            | KeyAction::NextCommand
            | KeyAction::ZoomIn
            | KeyAction::ZoomOut
            | KeyAction::ZoomReset
            | KeyAction::ToggleMenuBar
            | KeyAction::OpenSettings
            | KeyAction::NewWindow
            | KeyAction::QuitAll
            | KeyAction::ToggleRecording
            | KeyAction::ShowCommandHistory
            | KeyAction::OpenCommandPalette
            | KeyAction::EnterHintsMode
            | KeyAction::ToggleLigatures
            | KeyAction::SplitVertical
            | KeyAction::SplitHorizontal
            | KeyAction::ClosePane
            | KeyAction::ForceClose
            | KeyAction::FocusPaneLeft
            | KeyAction::FocusPaneDown
            | KeyAction::FocusPaneUp
            | KeyAction::FocusPaneRight
            | KeyAction::ResizePaneLeft
            | KeyAction::ResizePaneDown
            | KeyAction::ResizePaneUp
            | KeyAction::ResizePaneRight
            | KeyAction::MovePaneLeft
            | KeyAction::MovePaneDown
            | KeyAction::MovePaneUp
            | KeyAction::MovePaneRight
            | KeyAction::StackPaneWithNeighbor
            | KeyAction::ZoomPane
            | KeyAction::ToggleBroadcastInput
            | KeyAction::LoadLayout
            | KeyAction::SaveLayout
            | KeyAction::ReloadConfig => all_deferred_actions.push(action),
        }
    }

    /// Copy the active pane's selection to the clipboard. With no selection
    /// there is nothing to copy and nothing happens.
    fn copy_active_pane_selection(win: &mut PerWindowState) {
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
            reflow: pane.view_state.applied_reflow,
            shape: pane.view_state.selection.shape,
        }) {
            error!("Menu Copy: failed to send ExtractSelection to PTY: {e}");
        } else {
            // Register the copy now, with the selection as it is at
            // this send: the pane may not be drawn for several frames
            // (background tab, hidden by a zoom), and a selection made
            // meanwhile must not be mistaken for the one copied.
            pane.view_state.copy_request.begin(
                CopyDestination::Clipboard,
                SelectionAfterCopy::ClearIfUnchanged(pane.view_state.selection.clone()),
                std::time::Instant::now(),
            );
        }
    }

    /// Apply `action` to the active pane through the same code its bound key
    /// runs.
    ///
    /// This runs before the frame's pane loop, which is what normally brings a
    /// pane's view up to its newest snapshot before any key is handled. The
    /// same two steps are made here first: the view follows the snapshot's
    /// reflows, or the rows an action names would be numbered in one
    /// generation and labelled with another; and it takes the snapshot's
    /// scroll offset, or a scroll would start from a stale position. The offset
    /// an earlier action set in this frame is overwritten by that second step
    /// (see [`Self::dispatch_menu_action`]).
    fn dispatch_input_layer_action(
        win: &mut PerWindowState,
        action: freminal_common::keybindings::KeyAction,
        all_deferred_actions: &mut Vec<freminal_common::keybindings::KeyAction>,
    ) {
        let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() else {
            warn!("Menu {action:?}: active tab has no active pane");
            return;
        };
        let snap = pane.arc_swap.load();
        follow_reflow(&mut pane.view_state, &snap, &pane.input_tx);
        pane.view_state.scroll_offset = snap.scroll_offset;
        // The refusal it returns is only ever about Reset Terminal, which has
        // its own arm in `dispatch_menu_action`.
        let _ = dispatch_binding_action(
            action,
            &mut pane.view_state,
            &pane.input_tx,
            &snap,
            pane.life,
            all_deferred_actions,
        );
    }

    /// Dispatch a key action that could not run at the input layer.
    ///
    /// Every action is applied after the frame's menu bar, tab bar and panes
    /// were drawn, so [`Self::apply_deferred_action`] requests a follow-up
    /// frame for each one that changed anything. `ReloadConfig` (which
    /// schedules a wake for the theme's PTY round trip) and the paste
    /// actions (which ask the windowing layer for the clipboard) need the
    /// window handle, so they are handled here and every other action is
    /// delegated.
    pub(super) fn dispatch_deferred_action(
        &mut self,
        action: freminal_common::keybindings::KeyAction,
        win: &mut PerWindowState,
        window_id: super::WindowId,
        handle: &freminal_windowing::WindowHandle<'_>,
    ) {
        if matches!(
            action,
            freminal_common::keybindings::KeyAction::ReloadConfig
        ) {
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
            win.follow_up.request();
            return;
        }
        if let Some(mode) = paste_mode_requested_by(action) {
            // The paste itself lands when the clipboard read finishes, which
            // schedules the frame that runs it.
            Self::request_paste(
                win,
                window_id,
                handle,
                mode,
                self.config.security.kitty_clipboard_read,
            );
            return;
        }
        self.apply_deferred_action(action, win, window_id);
        if action == freminal_common::keybindings::KeyAction::ToggleMenuBar {
            // `win` is out of the map; every other window re-lays out around
            // the bar too.
            for &other in self.windows.keys() {
                handle.request_repaint(other);
            }
        }
    }

    /// Raise the "Program has exited" toast for each pane where Reset
    /// Terminal was refused since the last frame (see
    /// [`PerWindowState::refused_resets`]).
    ///
    /// A pane that has since closed, is running again, or is about to close
    /// (the next frame's death poll closes a `CloseRequested` pane) gets none,
    /// and a pane gets at most one a frame. A refusal while that pane's earlier
    /// toast is still on screen keeps that toast up for longer, so holding the
    /// key does not stack toasts. The toasts are drawn in this same frame, and
    /// the stack's own record of what changed wakes the windows, so no
    /// follow-up frame is requested here. This only ever raises toasts and never
    /// sends a reset.
    pub(super) fn raise_held_pane_reset_toasts(
        &self,
        win: &mut PerWindowState,
        window_id: super::WindowId,
    ) {
        let refused = std::mem::take(&mut win.refused_resets);
        let mut handled: Vec<PaneId> = Vec::with_capacity(refused.len());
        for pane_id in refused {
            if handled.contains(&pane_id) {
                continue;
            }
            handled.push(pane_id);
            let still_ended = win
                .tabs
                .iter()
                .find_map(|tab| tab.pane_tree.find(pane_id))
                .is_some_and(|pane| pane.life == PaneLife::Held);
            if !still_ended {
                continue;
            }
            if !self
                .config
                .notifications
                .routing_for_category(FreminalToastCategory::HeldPaneReset)
                .wants_toast()
            {
                continue;
            }
            // Reset Terminal acts on the active pane of the window it came
            // from, so no other window can say which pane the toast is about.
            let placement = ToastPlacement::pane_centered_in_origin_window(window_id, pane_id);
            self.route_freminal_toast(
                FreminalToastCategory::HeldPaneReset,
                ToastKind::Info,
                HELD_PANE_RESET_TITLE,
                Some("Reset Terminal does nothing in a pane whose program has exited.".to_owned()),
                placement,
            );
        }
    }

    /// Apply a deferred key action to `win`, requesting a follow-up frame
    /// when it changed anything.
    ///
    /// The request is made after the match so the arms that change nothing
    /// (an action the input layer already handled, or one with no active
    /// pane to act on) return early without it: a key press that does nothing
    /// must not cost a frame. `KeyAction::ReloadConfig` is handled by
    /// [`Self::dispatch_deferred_action`], which owns the window handle it
    /// needs, and so are the paste actions.
    #[allow(clippy::too_many_lines)]
    pub(super) fn apply_deferred_action(
        &mut self,
        action: freminal_common::keybindings::KeyAction,
        win: &mut PerWindowState,
        window_id: super::WindowId,
    ) {
        use freminal_common::keybindings::KeyAction;

        match action {
            KeyAction::OpenSettings => {
                if let Some(_sid) = self.settings_window_id {
                    self.pending_focus_settings = true;
                } else if !self.settings_modal.is_open && !self.pending_settings_window {
                    let families = win.terminal_widget.monospace_families();
                    self.settings_modal.open(&self.config, families);
                    self.settings_owner = Some(window_id);
                    self.pending_settings_window = true;
                }
            }
            KeyAction::NewTab => self.spawn_new_tab(win),
            // Opening an open list resets its filter and selection.
            KeyAction::NewTabWithPreset => win.preset_picker.open(),
            KeyAction::SwitchPreset => {
                let Some(pane) = win.tabs.active_tab().active_pane() else {
                    return;
                };
                win.preset_picker
                    .open_switch(pane.id, &self.config.presets, pane.preset.name());
            }
            KeyAction::ForceClose => {
                // Resolve the close prompt as Force Close when it is the one
                // on screen. No-op otherwise (handled where the flag is
                // drained).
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
            // `ClearScrollback`, `ResetTerminal` and the fold actions are fully
            // handled synchronously in `dispatch_binding_action` (the first
            // sends `InputEvent::ClearScrollback` after resetting the view
            // scroll offset; the second sends the reset, or reports the pane
            // it refused it in through `PerWindowState::refused_resets`; the
            // folds mutate `ViewState::folded_blocks` directly) so they need
            // no deferred-action work. In particular nothing here may send a
            // reset: the active pane at this point need not be the one the
            // key was pressed in.
            KeyAction::ClearScrollback
            | KeyAction::ResetTerminal
            | KeyAction::FoldPreviousCommand
            | KeyAction::FoldAll
            | KeyAction::UnfoldAll
            | KeyAction::CopyLastCommandOutput
            | KeyAction::CopyCommandOutputAtCursor => return,
            KeyAction::NextTab => {
                let previous = win.tabs.active_index();
                win.tabs.next_tab();
                win.settle_tab_switch(previous, "NextTab");
            }
            KeyAction::PrevTab => {
                let previous = win.tabs.active_index();
                win.tabs.prev_tab();
                win.settle_tab_switch(previous, "PrevTab");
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
            KeyAction::MoveTabLeft => {
                win.tabs.move_active_left();
            }
            KeyAction::MoveTabRight => {
                win.tabs.move_active_right();
            }
            KeyAction::ZoomIn => win.apply_zoom(1.0, self.config.font.size),
            KeyAction::ZoomOut => win.apply_zoom(-1.0, self.config.font.size),
            KeyAction::ZoomReset => {
                win.tabs.active_tab_mut().font_zoom.reset();
                win.terminal_widget.apply_font_zoom(self.config.font.size);
                win.invalidate_all_pane_atlases();
            }
            KeyAction::OpenSearch => {
                if let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() {
                    PaneSurface::SearchBar.open(&mut pane.view_state);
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
                    PaneSurface::CommandHistory.open(&mut pane.view_state);
                    super::command_history::log_open(pane_id, seed_loaded, recent_len, texts_len);
                } else {
                    warn!("ShowCommandHistory: active tab has no active pane");
                }
            }
            KeyAction::EnterHintsMode => {
                if let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() {
                    PaneSurface::Hints.open(&mut pane.view_state);
                } else {
                    warn!("EnterHintsMode: active tab has no active pane");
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
                // Carried out at the end of the pass, when `win` is back in
                // the window map (see `recording::RecordingToggle`).
                self.request_recording_toggle();
            }
            KeyAction::RenameTab => {
                // With no tab bar the editor could not be seen, and would
                // hold the keyboard until the next frame closed it.
                if self.action_applicability(action, win) == ActionApplicability::DoesNothing {
                    return;
                }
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
            KeyAction::AddTabToNewGroup => {
                let index = win.tabs.active_index();
                win.add_tab_to_new_group(index);
                // The group's editor is in the tab bar. The group is made
                // all the same; its editor is not left to hold the keyboard
                // unseen.
                if self.tab_bar_visibility(win) == TabBarVisibility::Hidden {
                    win.close_group_editor();
                }
            }
            KeyAction::RemoveTabFromGroup => {
                // An ungrouped tab has nothing to leave: stay quiet rather
                // than log on every keypress.
                if win.tabs.active_tab().group().is_none() {
                    return;
                }
                let index = win.tabs.active_index();
                win.remove_tab_from_its_group(index);
            }
            KeyAction::ToggleTabGroupCollapsed => {
                let Some(id) = win.tabs.active_tab().group() else {
                    return;
                };
                // The same path as the chip click: collapsing moves the
                // active tab out of the group and settles the switch.
                self.dispatch_tab_bar_action(super::TabBarAction::ToggleGroupCollapsed(id), win);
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
            KeyAction::MovePaneLeft => {
                rearrange_active_pane(win, |tree, id| tree.move_pane(id, MoveDirection::Left));
            }
            KeyAction::MovePaneDown => {
                rearrange_active_pane(win, |tree, id| tree.move_pane(id, MoveDirection::Down));
            }
            KeyAction::MovePaneUp => {
                rearrange_active_pane(win, |tree, id| tree.move_pane(id, MoveDirection::Up));
            }
            KeyAction::MovePaneRight => {
                rearrange_active_pane(win, |tree, id| tree.move_pane(id, MoveDirection::Right));
            }
            KeyAction::StackPaneWithNeighbor => {
                rearrange_active_pane(win, PaneTree::stack_with_neighbor);
            }
            KeyAction::ZoomPane => win.tabs.active_tab_mut().toggle_zoom(),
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
                    win.consent
                        .open_broadcast(super::consent::BroadcastPrompt { tab_id, pane_count });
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
                trace!(
                    "{action:?} reached apply_deferred_action (it is handled by \
                     dispatch_deferred_action, which owns the window handle)"
                );
                return;
            }
            KeyAction::SelectAll => {
                if win.select_all_in_active_pane() == SelectAllOutcome::NoActivePane {
                    return;
                }
            }
            // Session-only: see `menu_bar_visibility` for why the toggle is
            // kept out of the config.
            KeyAction::ToggleMenuBar => self.toggle_menu_bar(),
            KeyAction::Copy
            | KeyAction::ScrollPageUp
            | KeyAction::ScrollPageDown
            | KeyAction::ScrollToTop
            | KeyAction::ScrollToBottom
            | KeyAction::ScrollLineUp
            | KeyAction::ScrollLineDown => {
                trace!(
                    "Unexpected deferred key action (should be handled at input layer): {action:?}"
                );
                return;
            }
            // Opening an open picker resets its filter and selection.
            KeyAction::LoadLayout => win.layout_picker.open(),
            // The layout is saved once the prompt has a name for it.
            KeyAction::SaveLayout => self.open_save_layout_prompt(),
            // Opening an open palette resets its filter and selection. Where
            // it would not be seen, it is not opened.
            KeyAction::OpenCommandPalette => {
                if self.action_applicability(action, win) == ActionApplicability::DoesNothing {
                    return;
                }
                win.command_palette.open(win.tabs.active_tab().active_pane);
            }
            // The opposite of what the focused pane is showing, a previewed
            // setting included.
            KeyAction::ToggleLigatures => {
                let global = self.applied_preview.ligatures;
                let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() else {
                    return;
                };
                pane.ligature_toggle.toggle(pane.preset.ligatures(global));
            }
            KeyAction::ReloadConfig => {
                trace!(
                    "ReloadConfig reached apply_deferred_action (it is handled by \
                     dispatch_deferred_action, which owns the window handle)"
                );
                return;
            }
        }

        win.follow_up.request();
    }

    /// Save every open window as a layout called `name` in the layout library,
    /// where `win` is the window the name was asked in.
    pub(super) fn save_layout_to_library(&mut self, name: &str, win: &mut PerWindowState) {
        // Determine where to write the layout file.
        let Some(layout_dir) = self.layout_library_dir.clone() else {
            error!("SaveLayout: cannot determine layout library directory");
            self.push_error_toast(
                "Failed to save layout",
                Some("Cannot determine layout library directory".to_string()),
            );
            return;
        };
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
        let filename = format!("{safe}.toml");
        if layout_file_name(&filename) == LayoutFileName::UsedByAutoSave {
            self.push_error_toast(
                "Layout not saved",
                Some(format!(
                    "Freminal saves your last session as \"{name}\". \
                     Choose another name."
                )),
            );
            return;
        }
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
        match self.save_layout(&path, name, Some(win)) {
            Ok(()) => {
                tracing::info!("Layout saved to {}", path.display());
                // Refresh the layout library so the new file appears in the menu.
                self.discovered_layouts = freminal_common::layout::discover_layouts(&layout_dir);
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

        win.follow_up.request();
    }

    /// Ask the windowing layer to read the clipboard for a paste into
    /// `window_id`'s active pane, remembering how strictly the guard treats it.
    ///
    /// A pane with paste events (`?5522`) on is not sent the text: the list of
    /// types is read for it instead and reported as a paste event (see
    /// [`super::paste_events`]), and the paste guard does not run for it.
    ///
    /// The read can finish frames later (another Wayland client has to send the
    /// text), so the guard mode and the pane are kept with the read's token in
    /// [`PerWindowState::clipboard_reads`] rather than against a frame. When the
    /// read finishes, [`complete_clipboard_read`] stashes the text for that pane
    /// with that mode and `update()` drains it. Each request is its own
    /// record: a second request before the first finishes does not change the
    /// first's mode, and a read that never finishes leaves nothing behind to
    /// change the guard of a later paste.
    ///
    /// [`complete_clipboard_read`]: super::clipboard_reads::complete_clipboard_read
    pub(super) fn request_paste(
        win: &mut PerWindowState,
        window_id: super::WindowId,
        handle: &freminal_windowing::WindowHandle<'_>,
        mode: PasteGuardMode,
        read_policy: KittyClipboardReadPolicy,
    ) {
        use super::paste_events::{PasteRead, request_paste_reads};
        use freminal_windowing::SelectionKind::Clipboard;
        let pane = win.tabs.active_tab().active_pane;
        request_paste_reads(
            win,
            pane,
            mode,
            read_policy,
            freminal_common::buffer_states::kitty_clipboard::ClipboardLocation::Clipboard,
            |read| match read {
                PasteRead::Text => handle.request_clipboard_text(window_id, Clipboard),
                PasteRead::MimeList => handle.request_clipboard_mime_list(window_id, Clipboard),
            },
        );
    }

    /// Run the smart paste guard on an already-obtained `text` payload.
    ///
    /// Used for every paste the windowing layer injects with the guard
    /// enforced. A `Safe` analysis sends straight to the active pane; anything
    /// flagged opens the paste prompt. A paste arriving while a paste prompt
    /// is queued is ignored.
    pub(super) fn guarded_paste_text(
        &self,
        win: &mut PerWindowState,
        text: String,
        audience: PasteAudience,
    ) {
        if win.consent.has_paste() {
            return;
        }
        if text.is_empty() {
            return;
        }

        let analysis = self.paste_guard.analyze(&text, &self.config.paste_guard);

        if analysis.is_safe() {
            Self::send_paste_to_active_pane(win, text, &audience);
        } else {
            // Capture the destination pane *now*, before the paste prompt
            // opens. With focus-follows-mouse enabled the user moving the
            // cursor onto the prompt's buttons changes the active pane, so we
            // must remember where the paste was headed.
            let tab = win.tabs.active_tab();
            let target = super::paste_guard::PasteTarget {
                tab_id: tab.id,
                pane_id: tab.active_pane,
            };
            win.consent.open_paste(
                super::consent::PastePrompt::new(text, analysis, target)
                    .map(|prompt| prompt.with_audience(audience)),
            );
        }
    }

    /// Send `payload` to the active pane's PTY, and to every other pane of the
    /// same tab when that tab has broadcast input on.
    ///
    /// Each destination wraps the payload for bracketed paste from its own
    /// snapshot. Used both for the `Safe` fast path and when the user confirms
    /// a flagged paste via the prompt. A send failure (dead PTY) is logged, not
    /// fatal.
    ///
    /// A paste for a held pane's ended program is not sent: it marks the pane
    /// to close, and the next frame closes it.
    pub(super) fn send_paste_to_active_pane(
        win: &mut PerWindowState,
        payload: String,
        audience: &PasteAudience,
    ) {
        let tab = win.tabs.active_tab_mut();
        let source = tab.active_pane;
        let Some(life) = Self::send_paste_from(tab, source, payload, audience) else {
            warn!("Paste: active tab has no active pane");
            return;
        };
        // The close is performed by the next frame's dead-pane poll, so make
        // sure that frame runs.
        win.follow_up.request_for_held_close(life, &win.consent);
    }

    /// Send `payload` to the specific pane identified by `target`, regardless
    /// of which pane is currently active, and to every other pane of that
    /// pane's tab when that tab has broadcast input on at send time.
    ///
    /// Used to resolve a confirmed flagged paste: the target
    /// is captured when the prompt opens so that focus moving to the prompt
    /// buttons (e.g. under focus-follows-mouse) cannot redirect the paste to
    /// the wrong pane. If the target pane no longer exists (it
    /// was closed while the prompt was open) the paste is dropped with a log.
    pub(super) fn send_paste_to_target(
        win: &mut PerWindowState,
        target: super::paste_guard::PasteTarget,
        payload: String,
        audience: &PasteAudience,
    ) {
        let Some(tab) = win.tabs.iter_mut().find(|t| t.id == target.tab_id) else {
            warn!("Paste: target tab no longer exists; dropping paste");
            return;
        };
        let Some(life) = Self::send_paste_from(tab, target.pane_id, payload, audience) else {
            warn!("Paste: target pane no longer exists; dropping paste");
            return;
        };
        win.follow_up.request_for_held_close(life, &win.consent);
    }

    /// Deliver a paste the user made on pane `source` of `tab`: to `source`
    /// and, when the tab has broadcast input on, to every other pane of the
    /// tab.
    ///
    /// The held-pane gate applies to `source` only, the pane the user pasted
    /// into: a paste for a held pane sends nothing to any pane and marks the
    /// pane to close. A broadcast destination that is held is skipped (see
    /// [`paste_destinations`]): it receives nothing and stays open.
    ///
    /// Returns `None` when `source` is not a pane of `tab`, otherwise the life
    /// of `source` after the gate.
    fn send_paste_from(
        tab: &mut Tab,
        source: PaneId,
        payload: String,
        audience: &PasteAudience,
    ) -> Option<PaneLife> {
        let pane = tab.pane_tree.find_mut(source)?;
        if pane.gate_input() == PaneInputGate::CloseHeldPane {
            return Some(pane.life);
        }
        let life = pane.life;
        let destinations = paste_destinations(tab, source);
        Self::send_paste_to_panes(&destinations, payload, audience);
        Some(life)
    }

    /// Send `payload` to each of `panes`, every one wrapped for bracketed paste
    /// from its own snapshot.
    fn send_paste_to_panes(panes: &[&Pane], payload: String, audience: &PasteAudience) {
        let Some((last, rest)) = panes.split_last() else {
            return;
        };
        for pane in rest {
            Self::send_paste_to_pane(pane, payload.clone(), audience);
        }
        Self::send_paste_to_pane(last, payload, audience);
    }

    /// Wrap `payload` for bracketed paste (when `pane` has it enabled) and
    /// send it to `pane`'s PTY.
    fn send_paste_to_pane(pane: &Pane, payload: String, audience: &PasteAudience) {
        // A pane that was told of the paste instead (see `paste_events`) gets
        // no text and no bracketed-paste markers. That was decided when the
        // paste was planned and is not looked at again here: the program may
        // have changed its mode since, and a pane planned for text must still
        // get it.
        if !audience.takes_text(pane.id) {
            return;
        }
        let snap = pane.arc_swap.load();
        let wrapped = wrap_bracketed_paste(payload, &snap.bracketed_paste, snap.s8c1t);
        if let Err(e) = pane.input_tx.send(InputEvent::Key(wrapped)) {
            error!("Paste: failed to send paste to PTY: {e}");
        }
    }
}

/// Collapse or expand group `id`, logging a refusal (no such group, or no tab
/// left to show) without its payload.
fn toggle_group_collapsed(win: &mut PerWindowState, id: TabGroupId) {
    if let Err(e) = win.tabs.toggle_group_collapse(id) {
        debug!("tab bar: toggle_group_collapse failed: {e}");
    }
}

/// Rearrange the active tab's panes around its active pane, which keeps focus.
///
/// Does nothing while a pane is zoomed: the arrangement being changed is not on
/// screen. No size is sent from here. The frame that draws the new layout sends
/// each pane whose grid differs from the one it was last told.
fn rearrange_active_pane(
    win: &mut PerWindowState,
    rearrange: impl FnOnce(&mut PaneTree, PaneId) -> Result<MoveOutcome, PaneError>,
) {
    let tab = win.tabs.active_tab_mut();
    if tab.zoomed_pane.is_some() {
        trace!("Not moving a pane while one is zoomed");
        return;
    }
    match rearrange(&mut tab.pane_tree, tab.active_pane) {
        Ok(MoveOutcome::Moved) => {}
        Ok(outcome @ (MoveOutcome::AtEdge | MoveOutcome::OnlyPane)) => {
            trace!("Pane not moved: {outcome:?}");
        }
        Err(e) => error!("Cannot move pane: {e}"),
    }
}

/// The panes a paste headed for `source` is delivered to.
///
/// `source` comes first. When `tab` has broadcast input on, every other leaf
/// pane of that same tab whose child still runs follows, the same set that
/// receives typed keys; a held pane is skipped, and a pane of another tab is
/// never a destination. Empty when `source` is not a pane of `tab`.
pub(super) fn paste_destinations(tab: &Tab, source: PaneId) -> Vec<&Pane> {
    let Some(first) = tab.pane_tree.find(source) else {
        return Vec::new();
    };
    let mut destinations = vec![first];
    if tab.broadcast_input
        && let Ok(leaves) = tab.pane_tree.iter_panes()
    {
        destinations.extend(
            leaves
                .into_iter()
                .filter(|pane| pane.id != source && pane.life.takes_broadcast_input()),
        );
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
    use crate::gui::panes::PaneId;
    use crate::gui::tabs::{Tab, TabId};
    use crate::gui::test_support::tab_with_input_rx;
    use crossbeam_channel::Receiver;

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
        // A real split of tab 0: the zoomed, active pane is the new one, and
        // focusing the first pane must unzoom and hand focus over.
        let (mut tabs, id0, rx0, _id1, _rx1) = two_tabs_with_input_rx();
        let mut ids = crate::gui::panes::PaneIdGenerator::new(200);
        let mut split_rx = None;
        let other = tabs
            .active_tab_mut()
            .pane_tree
            .split(
                id0,
                crate::gui::panes::SplitDirection::Vertical,
                &mut ids,
                |id| {
                    let (pane, rx) = crate::gui::app_impl::window_bench::detached_pane(id);
                    split_rx = Some(rx);
                    pane
                },
            )
            .expect("the pane splits");
        let other_rx = split_rx.expect("the split built its pane");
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
        match other_rx.try_recv() {
            Ok(InputEvent::FocusChange(false)) => {}
            other => panic!("expected FocusChange(false), got {other:?}"),
        }
        assert!(other_rx.try_recv().is_err(), "exactly one focus event");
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
        use std::sync::Arc;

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

            f.gui
                .guarded_paste_text(&mut f.win, SAFE.to_owned(), PasteAudience::everyone());

            assert!(!f.win.consent.has_paste());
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

            f.gui
                .guarded_paste_text(&mut f.win, SAFE.to_owned(), PasteAudience::everyone());

            let [active, plain, raw, eight_bit] = f.tab_received();
            assert_eq!(active, vec![b"\x1b[200~ls\x1b[201~".to_vec()]);
            assert!(plain.is_empty() && raw.is_empty() && eight_bit.is_empty());
            assert_eq!(received(&f.other_tab.1), Vec::<Vec<u8>>::new());
        }

        /// Force the life state of tab 0's pane `pane_id`.
        fn set_life(f: &mut Fixture, pane_id: PaneId, life: crate::gui::panes::PaneLife) {
            if let Some(pane) = f.win.tabs.active_tab_mut().pane_tree.find_mut(pane_id) {
                pane.life = life;
            }
        }

        fn life_of(f: &Fixture, pane_id: PaneId) -> Option<crate::gui::panes::PaneLife> {
            f.win
                .tabs
                .active_tab()
                .pane_tree
                .find(pane_id)
                .map(|pane| pane.life)
        }

        #[test]
        fn a_paste_into_a_held_source_pane_sends_nothing_to_any_broadcast_pane() {
            use crate::gui::panes::PaneLife;
            let mut f = Fixture::new();
            f.set_broadcast(0);
            let source = f.active.0;
            set_life(&mut f, source, PaneLife::Held);

            FreminalGui::send_paste_to_active_pane(
                &mut f.win,
                SAFE.to_owned(),
                &PasteAudience::everyone(),
            );

            assert_eq!(f.tab_received(), nothing_received());
            assert_eq!(life_of(&f, source), Some(PaneLife::CloseRequested));
            assert_eq!(
                f.win.follow_up,
                crate::gui::follow_up_frame::FollowUpFrame::Needed,
                "the frame that closes the pane is requested"
            );
        }

        #[test]
        fn a_held_broadcast_destination_is_skipped_by_a_paste_into_another_pane() {
            use crate::gui::panes::PaneLife;
            let mut f = Fixture::new();
            f.set_broadcast(0);
            let held = f.plain.0;
            set_life(&mut f, held, PaneLife::Held);

            FreminalGui::send_paste_to_active_pane(
                &mut f.win,
                SAFE.to_owned(),
                &PasteAudience::everyone(),
            );

            let [active, _, raw, eight_bit] = ls_per_pane();
            assert_eq!(
                f.tab_received(),
                [active, Vec::new(), raw, eight_bit],
                "the running panes receive the paste, the held one nothing"
            );
            assert_eq!(
                life_of(&f, held),
                Some(PaneLife::Held),
                "the held destination is not asked to close"
            );
            assert_eq!(
                f.win.follow_up,
                crate::gui::follow_up_frame::FollowUpFrame::NotNeeded
            );
        }

        #[test]
        fn a_confirmed_paste_for_a_held_target_closes_it_and_sends_nothing() {
            use crate::gui::panes::PaneLife;
            let mut f = Fixture::new();
            let target = f.target_in_tab(0, f.raw.0);
            let held = f.raw.0;
            set_life(&mut f, held, PaneLife::Held);

            FreminalGui::send_paste_to_target(
                &mut f.win,
                target,
                SAFE.to_owned(),
                &PasteAudience::everyone(),
            );

            assert_eq!(f.tab_received(), nothing_received());
            assert_eq!(life_of(&f, held), Some(PaneLife::CloseRequested));
        }

        #[test]
        fn a_bypassed_paste_fans_out_without_the_guard() {
            let mut f = Fixture::new();
            f.set_broadcast(0);

            FreminalGui::send_paste_to_active_pane(
                &mut f.win,
                FLAGGED.to_owned(),
                &PasteAudience::everyone(),
            );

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
        fn a_flagged_paste_opens_one_prompt_and_sends_nothing_until_confirmed() {
            let mut f = Fixture::new();
            f.set_broadcast(0);

            f.gui
                .guarded_paste_text(&mut f.win, FLAGGED.to_owned(), PasteAudience::everyone());

            assert!(f.win.consent.has_paste());
            assert_eq!(f.tab_received(), nothing_received());

            // A second paste while the prompt is open is ignored, not queued.
            f.gui
                .guarded_paste_text(&mut f.win, SAFE.to_owned(), PasteAudience::everyone());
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

            FreminalGui::send_paste_to_target(
                &mut f.win,
                target,
                SAFE.to_owned(),
                &PasteAudience::everyone(),
            );

            assert_eq!(f.tab_received(), ls_per_pane());
            assert_eq!(received(&f.other_tab.1), Vec::<Vec<u8>>::new());
        }

        #[test]
        fn a_confirmed_paste_uses_the_broadcast_state_at_send_time() {
            let mut f = Fixture::new();
            let target = f.target_in_tab(0, f.raw.0);

            FreminalGui::send_paste_to_target(
                &mut f.win,
                target,
                SAFE.to_owned(),
                &PasteAudience::everyone(),
            );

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

            FreminalGui::send_paste_to_target(
                &mut f.win,
                target,
                SAFE.to_owned(),
                &PasteAudience::everyone(),
            );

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

            FreminalGui::send_paste_to_target(
                &mut f.win,
                target,
                SAFE.to_owned(),
                &PasteAudience::everyone(),
            );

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

        #[test]
        fn destinations_exclude_a_held_pane_and_keep_the_source_first() {
            use crate::gui::panes::PaneLife;
            let mut f = Fixture::new();
            f.set_broadcast(0);
            let held = f.plain.0;
            let closing = f.eight_bit.0;
            set_life(&mut f, held, PaneLife::Held);
            set_life(&mut f, closing, PaneLife::CloseRequested);
            let tab = f.win.tabs.active_tab();

            let ids: Vec<PaneId> = paste_destinations(tab, f.raw.0)
                .into_iter()
                .map(|pane| pane.id)
                .collect();

            assert_eq!(
                ids.first(),
                Some(&f.raw.0),
                "the source stays the first destination"
            );
            assert_eq!(
                ids.len(),
                2,
                "only the source and the other running pane remain"
            );
            assert!(ids.contains(&f.active.0));
            assert!(!ids.contains(&held));
            assert!(!ids.contains(&closing));
        }

        #[test]
        fn a_held_source_stays_its_own_destination_so_the_gate_can_close_it() {
            use crate::gui::panes::PaneLife;
            let mut f = Fixture::new();
            f.set_broadcast(0);
            let source = f.raw.0;
            set_life(&mut f, source, PaneLife::Held);
            let tab = f.win.tabs.active_tab();

            let ids: Vec<PaneId> = paste_destinations(tab, source)
                .into_iter()
                .map(|pane| pane.id)
                .collect();

            assert_eq!(ids.first(), Some(&source));
        }
    }
}

/// The follow-up frame each post-draw step owes. Every test drives the real
/// production method on a real window built by the shared fixture; the window
/// handle cannot be built outside an event loop, so the final conversion of
/// the request into a repaint (`flush_follow_up_frame`) is covered only by
/// its `take()` contract in `follow_up_frame`.
#[cfg(test)]
mod follow_up_tests {
    use std::sync::Arc;

    use freminal_common::config::{Config, FreminalToastRouting};
    use freminal_common::keybindings::KeyAction;
    use freminal_terminal_emulator::io::InputEvent;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::WindowId;

    use super::{PaneFocusOutcome, PaneLife, PendingClosePane, TabFontSync, focus_pane_in_tabs};
    use crate::gui::follow_up_frame::FollowUpFrame;
    use crate::gui::live_window::Live;
    use crate::gui::panes::{PaneId, PaneIdGenerator, SplitDirection};
    use crate::gui::renderer::PaneFrameDamage;
    use crate::gui::tabs::{Tab, TabManager};
    use crate::gui::test_support::{ShowHarness, gui_with_windows, pane_with_input_rx};
    use crate::gui::toast::{ToastChange, ToastKind, ToastPlacement};
    use crate::gui::view_state::PendingPaste;
    use crate::gui::window::PerWindowState;
    use crate::gui::{FreminalGui, TabBarAction};

    fn window_id() -> WindowId {
        WindowId::for_test(1)
    }

    /// An app with one window of `tabs` tabs, and that window taken out of the
    /// app's map the way `update()` holds it for the frame.
    fn app_with_window(tabs: u64) -> (FreminalGui, PerWindowState) {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[tabs]);
        let win = gui.windows.remove(&window_id()).expect("window 1 exists");
        (gui, win)
    }

    /// The follow-up state after `action`, leaving the window with none owed.
    fn follow_up_after(
        gui: &mut FreminalGui,
        win: &mut PerWindowState,
        action: KeyAction,
    ) -> FollowUpFrame {
        assert_eq!(
            win.follow_up,
            FollowUpFrame::NotNeeded,
            "setup: idle window"
        );
        gui.apply_deferred_action(action, win, window_id());
        win.follow_up.take()
    }

    #[test]
    fn zoom_keys_apply_the_zoom_and_request_the_frame_that_shows_it() {
        let (mut gui, mut win) = app_with_window(1);
        let base = gui.config.font.size;

        for (action, expected_size) in [
            (KeyAction::ZoomIn, base + 1.0),
            (KeyAction::ZoomOut, base),
            (KeyAction::ZoomIn, base + 1.0),
            (KeyAction::ZoomReset, base),
        ] {
            assert_eq!(
                follow_up_after(&mut gui, &mut win, action),
                FollowUpFrame::Needed,
                "{action:?} changes the font size after the panes were drawn"
            );
            let effective = win.tabs.active_tab().font_zoom.effective_size(base);
            assert_eq!(effective, expected_size, "{action:?}");
            // The widget already runs at the new size, so the next frame's
            // own zoom sync reports no change: the repaint of the rebuilt
            // content depends on this dispatch having invalidated it.
            assert!(
                !win.terminal_widget.apply_font_zoom(expected_size),
                "{action:?}: the widget is already at the new size"
            );
        }
    }

    #[test]
    fn syncing_an_unzoomed_window_keeps_the_base_size_and_settles() {
        let (gui, mut win) = app_with_window(1);
        let base = gui.config.font.size;

        let first = win.sync_tab_font(base, 1.0);
        assert!((first.effective_size - base).abs() < f32::EPSILON);

        let second = win.sync_tab_font(base, 1.0);
        assert_eq!(
            second,
            TabFontSync {
                effective_size: base,
                ppp_changed: false,
                size_changed: false,
            }
        );
    }

    #[test]
    fn a_zoom_set_on_the_active_tab_is_picked_up_by_the_next_sync() {
        let (gui, mut win) = app_with_window(1);
        let base = gui.config.font.size;
        win.sync_tab_font(base, 1.0);

        win.tabs.active_tab_mut().font_zoom.adjust(base, 2.0);

        let zoomed = win.sync_tab_font(base, 1.0);
        assert_eq!(
            zoomed,
            TabFontSync {
                effective_size: base + 2.0,
                ppp_changed: false,
                size_changed: true,
            }
        );
        let again = win.sync_tab_font(base, 1.0);
        assert!(!again.ppp_changed && !again.size_changed, "{again:?}");
    }

    #[test]
    fn a_new_display_scale_is_reported_without_a_size_change() {
        let (gui, mut win) = app_with_window(1);
        let base = gui.config.font.size;
        win.sync_tab_font(base, 1.0);

        let scaled = win.sync_tab_font(base, 2.0);
        assert_eq!(
            scaled,
            TabFontSync {
                effective_size: base,
                ppp_changed: true,
                size_changed: false,
            }
        );
        let again = win.sync_tab_font(base, 2.0);
        assert!(!again.ppp_changed && !again.size_changed, "{again:?}");
    }

    /// A window of two tabs, the first split in two, every pane showing text
    /// and already drawn. Returns it with each pane and its tab's index.
    fn window_with_every_pane_drawn() -> (Live, Vec<(usize, PaneId)>) {
        let mut live = Live::new(2);
        let beside = PaneIdGenerator::new(100).next_id();
        let (pane, _rx) = pane_with_input_rx(beside, TerminalSnapshot::empty());
        let tab = live.win.tabs.active_tab_mut();
        tab.pane_tree
            .split_with_id(tab.active_pane, SplitDirection::Horizontal, pane)
            .expect("the split succeeds");

        let panes: Vec<(usize, PaneId)> = live
            .win
            .tabs
            .iter()
            .enumerate()
            .flat_map(|(index, tab)| {
                tab.pane_tree
                    .iter_panes()
                    .expect("the tree has panes")
                    .into_iter()
                    .map(move |pane| (index, pane.id))
            })
            .collect();
        assert_eq!(panes.len(), 3, "setup: two panes and one in the other tab");

        let shown = Arc::new(ShowHarness::new().feed(b"hello"));
        for &(_, id) in &panes {
            live.pane_mut(id).arc_swap.store(Arc::clone(&shown));
        }
        (live, panes)
    }

    /// The damage each pane reports for the first frame its tab is drawn.
    fn damage_on_showing_each_tab(
        live: &mut Live,
        panes: &[(usize, PaneId)],
    ) -> Vec<PaneFrameDamage> {
        let mut damage = Vec::new();
        for tab in 0..2 {
            live.win.tabs.switch_to(tab).expect("the tab exists");
            live.frame(Vec::new());
            damage.extend(
                panes
                    .iter()
                    .filter(|&&(index, _)| index == tab)
                    .map(|&(_, id)| live.pane(id).render_cache.last_frame_cursor_damage.clone()),
            );
        }
        live.win.tabs.switch_to(0).expect("there is a first tab");
        damage
    }

    #[test]
    fn a_sync_that_changes_the_font_rebuilds_every_pane_of_every_tab() {
        let (mut live, panes) = window_with_every_pane_drawn();
        let base = live.gui.config.font.size;
        live.win.sync_tab_font(base, 1.0);
        damage_on_showing_each_tab(&mut live, &panes);
        damage_on_showing_each_tab(&mut live, &panes);

        live.win.sync_tab_font(base, 1.0);
        let unchanged = damage_on_showing_each_tab(&mut live, &panes);
        assert!(
            unchanged
                .iter()
                .all(|damage| *damage == PaneFrameDamage::Unchanged),
            "a sync that changed nothing redraws nothing: {unchanged:?}"
        );

        live.win.tabs.active_tab_mut().font_zoom.adjust(base, 2.0);
        assert!(live.win.sync_tab_font(base, 1.0).size_changed, "setup");
        let changed = damage_on_showing_each_tab(&mut live, &panes);
        // A cursor-only repaint is not enough: showing a tab can cause one
        // with the pane's text still cached.
        assert!(
            changed
                .iter()
                .all(|damage| matches!(damage, PaneFrameDamage::Full | PaneFrameDamage::Region(_))),
            "every pane is rebuilt at the new size: {changed:?}"
        );
    }

    #[test]
    fn deferred_actions_that_change_displayed_state_each_request_a_frame() {
        let (mut gui, mut win) = app_with_window(2);
        // `CloseTab` leaves one tab, and renaming needs the bar to be shown.
        gui.config.tabs.show_single_tab = true;

        for action in [
            KeyAction::OpenSettings,
            KeyAction::ForceClose,
            KeyAction::CloseTab,
            KeyAction::NextTab,
            KeyAction::PrevTab,
            KeyAction::SwitchToTab1,
            KeyAction::SwitchToTab2,
            KeyAction::MoveTabLeft,
            KeyAction::MoveTabRight,
            KeyAction::OpenSearch,
            KeyAction::ShowCommandHistory,
            KeyAction::SearchNext,
            KeyAction::SearchPrev,
            KeyAction::NewWindow,
            KeyAction::QuitAll,
            KeyAction::RenameTab,
            KeyAction::ClosePane,
            KeyAction::FocusPaneLeft,
            KeyAction::ResizePaneLeft,
            KeyAction::ResizePaneRight,
            KeyAction::ResizePaneUp,
            KeyAction::ResizePaneDown,
            KeyAction::ZoomPane,
            KeyAction::ToggleBroadcastInput,
            KeyAction::SelectAll,
            KeyAction::ToggleMenuBar,
        ] {
            assert_eq!(
                follow_up_after(&mut gui, &mut win, action),
                FollowUpFrame::Needed,
                "{action:?}"
            );
        }
    }

    #[test]
    fn bound_select_all_selects_the_active_pane_like_the_menu() {
        let (mut gui, mut win) = app_with_window(1);
        let has_selection = |win: &PerWindowState| {
            win.tabs.active_tab().active_pane().is_some_and(|pane| {
                let selection = &pane.view_state.selection;
                selection.anchor.is_some() && selection.end.is_some()
            })
        };
        assert!(!has_selection(&win), "setup: nothing selected");

        assert_eq!(
            follow_up_after(&mut gui, &mut win, KeyAction::SelectAll),
            FollowUpFrame::Needed
        );
        assert!(has_selection(&win), "the bound key selects everything");

        // The menu entry reaches the same helper and ends in the same state.
        if let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() {
            pane.view_state.selection.clear();
        }
        assert!(!has_selection(&win));
        let mut deferred = Vec::new();
        FreminalGui::dispatch_menu_action(&mut win, KeyAction::SelectAll, &mut deferred);
        assert!(has_selection(&win));
        assert!(deferred.is_empty(), "Select All is applied directly");
    }

    #[test]
    fn menu_reset_terminal_sends_the_same_event_to_the_active_pane_only() {
        // One window of two tabs, one pane each.
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[2]);
        let mut win = gui.windows.remove(&window_id()).expect("window 1 exists");
        let active_id = win
            .tabs
            .active_tab()
            .active_pane()
            .map(|pane| pane.id)
            .expect("the active tab has an active pane");
        let active_rx = panes[0]
            .iter()
            .find_map(|(id, rx)| (*id == active_id).then_some(rx))
            .expect("the active pane has a receiver");
        let other_rx = panes[0]
            .iter()
            .find_map(|(id, rx)| (*id != active_id).then_some(rx))
            .expect("the other pane has a receiver");

        let mut deferred = Vec::new();
        FreminalGui::dispatch_menu_action(&mut win, KeyAction::ResetTerminal, &mut deferred);

        let sent: Vec<InputEvent> = active_rx.try_iter().collect();
        assert!(
            matches!(sent.as_slice(), [InputEvent::ResetTerminal]),
            "the menu entry sends the reset event the bound key sends: {sent:?}"
        );
        assert!(
            other_rx.try_recv().is_err(),
            "a pane that is not active is not reset"
        );
        assert!(deferred.is_empty(), "the reset is applied directly");
    }

    /// A window whose only pane is held, with that pane's input receiver.
    fn app_with_held_pane() -> (
        FreminalGui,
        PerWindowState,
        PaneId,
        crossbeam_channel::Receiver<InputEvent>,
    ) {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let mut win = gui.windows.remove(&window_id()).expect("window 1 exists");
        let rx = panes[0][0].1.clone();
        let pane = win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("the active tab has an active pane");
        pane.life = PaneLife::Held;
        let id = pane.id;
        (gui, win, id, rx)
    }

    #[test]
    fn menu_reset_terminal_on_a_held_pane_sends_nothing_and_records_the_pane() {
        let (_gui, mut win, id, rx) = app_with_held_pane();

        let mut deferred = Vec::new();
        FreminalGui::dispatch_menu_action(&mut win, KeyAction::ResetTerminal, &mut deferred);

        assert!(
            rx.try_recv().is_err(),
            "the ended child is sent no reset request"
        );
        assert!(
            deferred.is_empty(),
            "nothing is deferred to a later frame step"
        );
        assert_eq!(win.refused_resets, vec![id], "the refusal names the pane");
    }

    #[test]
    fn a_refused_reset_raises_one_pane_centered_info_toast() {
        let (gui, mut win, id, rx) = app_with_held_pane();
        win.refused_resets.push(id);

        gui.raise_held_pane_reset_toasts(&mut win, window_id());
        assert_eq!(
            gui.toasts.borrow_mut().take_change(),
            ToastChange::Changed,
            "the windows are woken to show it"
        );
        assert_eq!(
            win.refused_resets,
            Vec::<PaneId>::new(),
            "the list is drained"
        );

        let stack = gui.toasts.borrow();
        assert_eq!(stack.len(), 1);
        assert_eq!(stack.last_kind(), Some(ToastKind::Info));
        assert_eq!(
            stack.last_text(),
            Some((
                "Program has exited",
                Some("Reset Terminal does nothing in a pane whose program has exited.")
            ))
        );
        assert_eq!(
            stack.last_placement(),
            Some(ToastPlacement::pane_centered_in_origin_window(
                window_id(),
                id
            )),
            "anchored to the held pane and drawn only in its window"
        );
        assert!(rx.try_recv().is_err(), "nothing reaches the ended child");
    }

    #[test]
    fn a_refused_reset_raises_no_toast_when_routing_is_disabled() {
        let mut config = Config::default();
        config.notifications.routing_held_pane_reset = FreminalToastRouting::Disabled;
        let (mut gui, _panes) = gui_with_windows(&config, &[1]);
        let mut win = gui.windows.remove(&window_id()).expect("window 1 exists");
        let pane = win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("the active tab has an active pane");
        pane.life = PaneLife::Held;
        let id = pane.id;
        win.refused_resets.push(id);

        gui.raise_held_pane_reset_toasts(&mut win, window_id());

        assert_eq!(gui.toasts.borrow().len(), 0);
        assert_eq!(
            win.follow_up.take(),
            FollowUpFrame::NotNeeded,
            "no toast appears, so no frame is owed"
        );
        assert_eq!(
            gui.toasts.borrow_mut().take_change(),
            ToastChange::Unchanged
        );
    }

    #[test]
    fn a_pane_about_to_close_gets_no_toast() {
        let (gui, mut win, id, _rx) = app_with_held_pane();
        win.tabs
            .iter_mut()
            .find_map(|tab| tab.pane_tree.find_mut(id))
            .expect("the held pane exists")
            .life = PaneLife::CloseRequested;
        win.refused_resets.push(id);

        gui.raise_held_pane_reset_toasts(&mut win, window_id());

        assert_eq!(gui.toasts.borrow().len(), 0);
        assert_eq!(win.follow_up.take(), FollowUpFrame::NotNeeded);
        assert_eq!(
            gui.toasts.borrow_mut().take_change(),
            ToastChange::Unchanged
        );
    }

    /// Two tabs, one pane each; the first tab's pane is held and active.
    /// Returns the held pane, the running pane and the running pane's receiver.
    fn two_tabs_first_held() -> (
        FreminalGui,
        PerWindowState,
        PaneId,
        PaneId,
        crossbeam_channel::Receiver<InputEvent>,
    ) {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[2]);
        let mut win = gui.windows.remove(&window_id()).expect("window 1 exists");
        let held = win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("the active tab has an active pane");
        held.life = PaneLife::Held;
        let held_id = held.id;
        let (running_id, running_rx) = panes[0]
            .iter()
            .find(|(id, _)| *id != held_id)
            .map(|(id, rx)| (*id, rx.clone()))
            .expect("the second tab's pane has a receiver");
        (gui, win, held_id, running_id, running_rx)
    }

    #[test]
    fn a_deferred_reset_sends_nothing_whichever_pane_is_active() {
        let (mut gui, mut win, held_id, _running_id, running_rx) = two_tabs_first_held();
        win.refused_resets.push(held_id);

        // The frame's deferred actions switch to the running pane's tab and
        // then see the reset the key bound.
        gui.apply_deferred_action(KeyAction::NextTab, &mut win, window_id());
        gui.apply_deferred_action(KeyAction::ResetTerminal, &mut win, window_id());
        assert!(
            running_rx.try_recv().is_err(),
            "the pane the user never targeted is not reset"
        );
        assert_eq!(
            gui.toasts.borrow().len(),
            0,
            "the deferred action toasts nothing"
        );

        // The refusal still names the held pane, not the active one.
        gui.raise_held_pane_reset_toasts(&mut win, window_id());
        let stack = gui.toasts.borrow();
        assert_eq!(stack.len(), 1);
        assert_eq!(
            stack.last_placement(),
            Some(ToastPlacement::pane_centered_in_origin_window(
                window_id(),
                held_id
            )),
            "the toast is anchored to the held pane"
        );
        assert!(running_rx.try_recv().is_err());
    }

    #[test]
    fn a_pane_closed_before_the_drain_gets_no_toast() {
        let (gui, mut win, held_id, _running_id, _rx) = two_tabs_first_held();
        win.refused_resets.push(held_id);
        win.tabs
            .close_active_tab()
            .expect("the held pane's tab is active and a second tab remains");
        assert!(
            win.tabs
                .iter()
                .all(|tab| tab.pane_tree.find(held_id).is_none()),
            "setup: the held pane is gone"
        );

        gui.raise_held_pane_reset_toasts(&mut win, window_id());

        assert_eq!(gui.toasts.borrow().len(), 0);
        assert_eq!(win.refused_resets, Vec::<PaneId>::new());
    }

    #[test]
    fn a_refusal_for_a_running_pane_gets_no_toast() {
        let (gui, mut win, _held_id, running_id, _rx) = two_tabs_first_held();
        win.refused_resets.push(running_id);

        gui.raise_held_pane_reset_toasts(&mut win, window_id());

        assert_eq!(gui.toasts.borrow().len(), 0);
    }

    #[test]
    fn repeated_refusals_for_one_pane_raise_one_toast() {
        let (gui, mut win, id, _rx) = app_with_held_pane();

        // The same frame: three key repeats.
        win.refused_resets.extend([id, id, id]);
        gui.raise_held_pane_reset_toasts(&mut win, window_id());
        assert_eq!(gui.toasts.borrow().len(), 1, "one toast for one frame");

        // The next frames, while the first toast is still showing.
        let mut started = gui.toasts.borrow().last_life_start();
        for _ in 0..2 {
            while Some(std::time::Instant::now()) <= started {}
            win.refused_resets.push(id);
            gui.raise_held_pane_reset_toasts(&mut win, window_id());
            let restarted = gui.toasts.borrow().last_life_start();
            assert!(restarted > started, "the toast stays up from now on");
            assert_eq!(
                win.follow_up.take(),
                FollowUpFrame::NotNeeded,
                "nothing looks different, so a held key costs no extra frame"
            );
            started = restarted;
        }
        assert_eq!(gui.toasts.borrow().len(), 1, "still the one toast");
    }

    #[test]
    fn refusals_for_two_panes_each_get_their_own_toast() {
        let (gui, mut win, held_id, running_id, _rx) = two_tabs_first_held();
        let second = win
            .tabs
            .iter_mut()
            .find_map(|tab| tab.pane_tree.find_mut(running_id))
            .expect("the second pane exists");
        second.life = PaneLife::Held;
        win.refused_resets.extend([held_id, running_id]);

        gui.raise_held_pane_reset_toasts(&mut win, window_id());

        assert_eq!(gui.toasts.borrow().len(), 2);
    }

    #[test]
    fn bound_toggle_menu_bar_flips_the_session_state_and_not_the_config() {
        use crate::gui::menu_bar_visibility::MenuBarVisibility;

        let (mut gui, mut win) = app_with_window(1);
        let configured = gui.config.ui.hide_menu_bar;
        let baseline = gui.applied_preview.clone();
        assert_eq!(gui.menu_bar_visibility(), MenuBarVisibility::Shown);

        assert_eq!(
            follow_up_after(&mut gui, &mut win, KeyAction::ToggleMenuBar),
            FollowUpFrame::Needed
        );
        assert_eq!(gui.menu_bar_visibility(), MenuBarVisibility::Hidden);
        assert_eq!(gui.config.ui.hide_menu_bar, configured, "never in config");
        assert_eq!(gui.applied_preview, baseline, "preview baseline untouched");

        follow_up_after(&mut gui, &mut win, KeyAction::ToggleMenuBar);
        assert_eq!(gui.menu_bar_visibility(), MenuBarVisibility::Shown);
        assert_eq!(gui.config.ui.hide_menu_bar, configured);
    }

    #[test]
    fn deferred_actions_the_input_layer_already_handled_request_nothing() {
        let (mut gui, mut win) = app_with_window(1);

        for action in [
            KeyAction::ClearScrollback,
            KeyAction::ResetTerminal,
            KeyAction::FoldPreviousCommand,
            KeyAction::FoldAll,
            KeyAction::UnfoldAll,
            KeyAction::CopyLastCommandOutput,
            KeyAction::CopyCommandOutputAtCursor,
            // A copy with no selection and a scroll with nothing to scroll
            // are returned to the deferred queue by the input layer; they
            // change nothing and must not cost a frame.
            KeyAction::Copy,
            KeyAction::ScrollPageUp,
            KeyAction::ScrollPageDown,
            KeyAction::ScrollToTop,
            KeyAction::ScrollToBottom,
            KeyAction::ScrollLineUp,
            KeyAction::ScrollLineDown,
        ] {
            assert_eq!(
                follow_up_after(&mut gui, &mut win, action),
                FollowUpFrame::NotNeeded,
                "{action:?}"
            );
        }
    }

    #[test]
    fn entering_hints_mode_opens_it_on_the_focused_pane_and_requests_a_frame() {
        let (mut gui, mut win) = app_with_window(1);

        assert_eq!(
            follow_up_after(&mut gui, &mut win, KeyAction::EnterHintsMode),
            FollowUpFrame::Needed
        );
        let pane = win.tabs.active_tab().active_pane().expect("an active pane");
        assert!(pane.view_state.hints.is_open());
    }

    #[test]
    fn toggling_ligatures_requests_a_frame_only_with_a_pane_to_toggle() {
        let (mut gui, mut win) = app_with_window(1);
        assert_eq!(
            follow_up_after(&mut gui, &mut win, KeyAction::ToggleLigatures),
            FollowUpFrame::Needed
        );

        win.tabs.active_tab_mut().active_pane =
            crate::gui::panes::PaneIdGenerator::new(100).next_id();
        assert_eq!(
            follow_up_after(&mut gui, &mut win, KeyAction::ToggleLigatures),
            FollowUpFrame::NotNeeded
        );
    }

    #[test]
    fn load_layout_opens_the_picker_in_the_dispatching_window_and_requests_a_frame() {
        let (mut gui, mut win) = app_with_window(1);
        assert!(!win.layout_picker.is_open());

        assert_eq!(
            follow_up_after(&mut gui, &mut win, KeyAction::LoadLayout),
            FollowUpFrame::Needed
        );
        assert!(win.layout_picker.is_open());

        // Dispatching again while open keeps it open.
        gui.apply_deferred_action(KeyAction::LoadLayout, &mut win, window_id());
        assert!(win.layout_picker.is_open());
    }

    #[test]
    fn new_tab_with_preset_opens_the_list_in_the_dispatching_window_and_requests_a_frame() {
        let (mut gui, mut win) = app_with_window(1);
        assert!(!win.preset_picker.is_open());

        assert_eq!(
            follow_up_after(&mut gui, &mut win, KeyAction::NewTabWithPreset),
            FollowUpFrame::Needed
        );

        assert!(win.preset_picker.is_open());
        assert!(!win.layout_picker.is_open());
        assert_eq!(win.tabs.tab_count(), 1, "nothing is opened yet");
    }

    #[test]
    fn a_new_window_owes_no_frame() {
        let (_gui, win) = app_with_window(1);
        assert_eq!(win.follow_up, FollowUpFrame::NotNeeded);
    }

    #[test]
    fn every_tab_bar_action_requests_a_frame_and_none_does_not() {
        let (gui, mut win) = app_with_window(2);

        gui.dispatch_tab_bar_action(TabBarAction::None, &mut win);
        assert_eq!(
            win.follow_up,
            FollowUpFrame::NotNeeded,
            "an idle tab bar costs no frame"
        );

        let actions: [(&str, TabBarAction); 8] = [
            ("SwitchTo", TabBarAction::SwitchTo(1)),
            ("NextTab", TabBarAction::NextTab),
            ("PrevTab", TabBarAction::PrevTab),
            ("BeginRename", TabBarAction::BeginRename(0)),
            (
                "CommitRename",
                TabBarAction::CommitRename(0, "renamed".to_owned()),
            ),
            ("CancelRename", TabBarAction::CancelRename),
            ("ClearCustomName", TabBarAction::ClearCustomName(0)),
            ("Reorder", TabBarAction::Reorder { from: 0, to: 1 }),
        ];
        for (name, action) in actions {
            gui.dispatch_tab_bar_action(action, &mut win);
            assert_eq!(win.follow_up.take(), FollowUpFrame::Needed, "{name}");
        }
    }

    // ── Tab groups ─────────

    use crate::gui::close_guard::CloseScope;
    use crate::gui::consent::{ClosePrompt, ConsentOutcome, ConsentRequest};
    use crate::gui::tab_groups::TabGroupId;
    use crate::gui::tabs::TabId;
    use freminal_common::tab_group::TabGroupColor;

    /// Put the tabs at `indices` (contiguous, in order) in one new group.
    fn group_of(win: &mut PerWindowState, indices: &[usize]) -> TabGroupId {
        let (first, rest) = indices.split_first().expect("at least one tab");
        let id = win.tabs.create_group_from_tab(*first).expect("tab exists");
        for index in rest {
            win.tabs.add_tab_to_group(*index, id).expect("tab exists");
        }
        id
    }

    /// The group of every tab, as raw group ids, in tab order.
    fn memberships(win: &PerWindowState) -> Vec<Option<u64>> {
        win.tabs
            .iter()
            .map(|t| t.group().map(TabGroupId::raw))
            .collect()
    }

    fn tab_ids(win: &PerWindowState) -> Vec<u64> {
        win.tabs.iter().map(|t| t.id.raw()).collect()
    }

    #[test]
    fn add_to_new_group_groups_the_tab() {
        let (gui, mut win) = app_with_window(3);

        gui.dispatch_tab_bar_action(TabBarAction::AddToNewGroup(1), &mut win);

        assert_eq!(memberships(&win), vec![None, Some(0), None]);
        assert_eq!(win.follow_up.take(), FollowUpFrame::Needed);
    }

    #[test]
    fn bound_add_tab_to_new_group_groups_the_active_tab_and_opens_the_editor() {
        let (mut gui, mut win) = app_with_window(3);
        win.tabs.switch_to(1).expect("tab exists");
        assert!(win.group_editor.is_none(), "setup: no editor open");

        assert_eq!(
            follow_up_after(&mut gui, &mut win, KeyAction::AddTabToNewGroup),
            FollowUpFrame::Needed
        );

        assert_eq!(memberships(&win), vec![None, Some(0), None]);
        assert!(win.group_editor.is_some(), "the editor opens to name it");
    }

    #[test]
    fn bound_remove_tab_from_group_ungroups_only_a_grouped_active_tab() {
        let (mut gui, mut win) = app_with_window(3);
        group_of(&mut win, &[0, 1]);
        win.tabs.switch_to(0).expect("tab exists");

        // The active tab (0) is grouped: it leaves.
        assert_eq!(
            follow_up_after(&mut gui, &mut win, KeyAction::RemoveTabFromGroup),
            FollowUpFrame::Needed
        );
        assert_eq!(memberships(&win), vec![None, Some(0), None]);

        // Now ungrouped: nothing changes and no frame is owed.
        let before = memberships(&win);
        assert_eq!(
            follow_up_after(&mut gui, &mut win, KeyAction::RemoveTabFromGroup),
            FollowUpFrame::NotNeeded
        );
        assert_eq!(memberships(&win), before);
    }

    #[test]
    fn bound_toggle_tab_group_collapsed_collapses_moves_out_and_expands() {
        use freminal_common::tab_group::GroupCollapse;

        let (mut gui, mut win) = app_with_window(4);
        let id = group_of(&mut win, &[1, 2]);
        win.tabs.switch_to(1).expect("tab exists");

        assert_eq!(
            follow_up_after(&mut gui, &mut win, KeyAction::ToggleTabGroupCollapsed),
            FollowUpFrame::Needed
        );
        assert_eq!(
            win.tabs.group(id).map(|g| g.collapse),
            Some(GroupCollapse::Collapsed)
        );
        assert_eq!(win.tabs.active_index(), 3, "the active tab moved out");

        // The active tab is no longer in the group, so the key does nothing.
        assert_eq!(
            follow_up_after(&mut gui, &mut win, KeyAction::ToggleTabGroupCollapsed),
            FollowUpFrame::NotNeeded
        );
        assert_eq!(
            win.tabs.group(id).map(|g| g.collapse),
            Some(GroupCollapse::Collapsed)
        );

        // Expanded again and the active tab back inside, the key collapses
        // once more.
        win.tabs.toggle_group_collapse(id).expect("expand");
        assert_eq!(
            win.tabs.group(id).map(|g| g.collapse),
            Some(GroupCollapse::Expanded)
        );
        win.tabs.switch_to(1).expect("tab exists");
        gui.apply_deferred_action(KeyAction::ToggleTabGroupCollapsed, &mut win, window_id());
        assert_eq!(
            win.tabs.group(id).map(|g| g.collapse),
            Some(GroupCollapse::Collapsed)
        );
    }

    #[test]
    fn bound_toggle_tab_group_collapsed_on_an_ungrouped_tab_does_nothing() {
        let (mut gui, mut win) = app_with_window(3);
        let before = (tab_ids(&win), memberships(&win), win.tabs.groups().to_vec());

        assert_eq!(
            follow_up_after(&mut gui, &mut win, KeyAction::ToggleTabGroupCollapsed),
            FollowUpFrame::NotNeeded
        );
        assert_eq!(
            (tab_ids(&win), memberships(&win), win.tabs.groups().to_vec()),
            before
        );
    }

    #[test]
    fn add_to_group_moves_the_tab_to_the_end_of_the_group() {
        let (gui, mut win) = app_with_window(3);
        let id = group_of(&mut win, &[1]);

        gui.dispatch_tab_bar_action(TabBarAction::AddToGroup(0, id), &mut win);

        assert_eq!(tab_ids(&win), vec![1, 0, 2]);
        assert_eq!(memberships(&win), vec![Some(0), Some(0), None]);
    }

    #[test]
    fn remove_from_group_ungroups_the_tab() {
        let (gui, mut win) = app_with_window(3);
        group_of(&mut win, &[0, 1]);

        gui.dispatch_tab_bar_action(TabBarAction::RemoveFromGroup(1), &mut win);

        assert_eq!(memberships(&win), vec![Some(0), None, None]);
    }

    #[test]
    fn rename_group_trims_and_a_blank_name_clears_it() {
        let (gui, mut win) = app_with_window(2);
        let id = group_of(&mut win, &[0]);
        let name = |win: &PerWindowState| win.tabs.group(id).and_then(|g| g.name.clone());

        gui.dispatch_tab_bar_action(
            TabBarAction::RenameGroup(id, "  Work ".to_owned()),
            &mut win,
        );
        assert_eq!(name(&win).as_deref(), Some("Work"));

        gui.dispatch_tab_bar_action(TabBarAction::RenameGroup(id, " \t ".to_owned()), &mut win);
        assert_eq!(name(&win), None, "whitespace clears the name");
    }

    #[test]
    fn set_group_color_recolours_the_group() {
        let (gui, mut win) = app_with_window(2);
        let id = group_of(&mut win, &[0]);
        let current = win.tabs.group(id).expect("group").color;
        let other = TabGroupColor::ALL
            .into_iter()
            .find(|c| *c != current)
            .expect("more than one colour");

        gui.dispatch_tab_bar_action(TabBarAction::SetGroupColor(id, other), &mut win);

        assert_eq!(win.tabs.group(id).map(|g| g.color), Some(other));
    }

    #[test]
    fn ungroup_dissolves_the_group_and_keeps_its_tabs() {
        let (gui, mut win) = app_with_window(3);
        let id = group_of(&mut win, &[0, 1]);

        gui.dispatch_tab_bar_action(TabBarAction::Ungroup(id), &mut win);

        assert!(win.tabs.group(id).is_none());
        assert_eq!(tab_ids(&win), vec![0, 1, 2]);
        assert_eq!(memberships(&win), vec![None, None, None]);
    }

    #[test]
    fn a_group_action_the_model_refuses_changes_nothing() {
        let (gui, mut win) = app_with_window(3);
        let id = group_of(&mut win, &[1]);
        let gone = TabGroupId::from_raw(99);
        assert!(win.tabs.group(gone).is_none(), "setup: no such group");
        let before = (tab_ids(&win), memberships(&win), win.tabs.groups().to_vec());

        for action in [
            TabBarAction::AddToNewGroup(9),
            TabBarAction::AddToGroup(9, id),
            TabBarAction::AddToGroup(0, gone),
            TabBarAction::RemoveFromGroup(9),
            TabBarAction::RenameGroup(gone, "x".to_owned()),
            TabBarAction::SetGroupColor(gone, TabGroupColor::ALL[0]),
            TabBarAction::Ungroup(gone),
            TabBarAction::CloseGroup(gone),
        ] {
            gui.dispatch_tab_bar_action(action, &mut win);
        }

        assert_eq!(
            (tab_ids(&win), memberships(&win), win.tabs.groups().to_vec()),
            before
        );
    }

    #[test]
    fn moving_the_active_tab_between_groups_does_not_settle_a_switch() {
        use crate::gui::program_status_badge::ProgramStatusBadge::Error;

        let (gui, mut win) = app_with_window(3);
        group_of(&mut win, &[2]);
        let id = win.tabs.groups()[0].id;
        win.tabs.switch_to(0).expect("tab exists");
        report_error_on_every_tab(&win.tabs);
        ring_every_tabs_bell(&mut win.tabs);

        gui.dispatch_tab_bar_action(TabBarAction::AddToGroup(0, id), &mut win);

        assert_eq!(win.tabs.active_tab().id, TabId::first(), "same tab in view");
        assert_eq!(win.tabs.active_index(), 2, "at a different index");
        assert_eq!(
            badges_of_tabs(&mut win.tabs),
            vec![Some(Error); 3],
            "a move acknowledges nothing"
        );
        assert!(
            bell_on_in_tab(&win.tabs, 2),
            "and does not clear the bell of the tab in view"
        );
    }

    /// Make the pane of the tab at `index` run a command.
    fn run_command_in_tab(win: &PerWindowState, index: usize) {
        use freminal_common::buffer_states::command_block::CommandBlock;
        use freminal_common::buffer_states::ftcs::MarkerKey;
        use freminal_common::buffer_states::row_number::RowNumber;

        let pane = win
            .tabs
            .iter()
            .nth(index)
            .and_then(Tab::active_pane)
            .expect("tab has a pane");
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f"));
        block.output_start_row = Some(RowNumber::new(1));
        let mut snapshot = (**pane.arc_swap.load()).clone();
        snapshot.command_blocks = vec![block].into();
        pane.arc_swap.store(std::sync::Arc::new(snapshot));
    }

    /// The close prompt the window shows, taking it off the queue.
    fn shown_close(win: &mut PerWindowState) -> Option<ClosePrompt> {
        crate::gui::consent::headless_frame(
            &mut win.consent,
            &egui::Context::default(),
            Vec::new(),
        );
        match win.consent.take_shown_close()? {
            ConsentRequest::Close(prompt) => Some(prompt),
            ConsentRequest::Broadcast(_)
            | ConsentRequest::Paste(_)
            | ConsentRequest::Protocol(_) => None,
        }
    }

    /// Answer a close prompt with `outcome` inside one headless frame.
    fn answer_close(gui: &mut FreminalGui, win: &mut PerWindowState, outcome: &ConsentOutcome) {
        let ctx = egui::Context::default();
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            gui.apply_consent_outcome(outcome, win, ui, window_id());
        });
        full_output.textures_delta.clear();
    }

    /// A window of four tabs whose tabs 1 and 2 form a group, tab 0 in view.
    fn window_with_group_in_the_middle() -> (FreminalGui, PerWindowState, TabGroupId) {
        let (gui, mut win) = app_with_window(4);
        let id = group_of(&mut win, &[1, 2]);
        win.tabs.switch_to(0).expect("tab exists");
        (gui, win, id)
    }

    #[test]
    fn close_group_without_running_commands_closes_exactly_its_tabs() {
        let (gui, mut win, id) = window_with_group_in_the_middle();

        gui.dispatch_tab_bar_action(TabBarAction::CloseGroup(id), &mut win);

        assert_eq!(tab_ids(&win), vec![0, 3]);
        assert_eq!(win.tabs.groups(), []);
        assert!(shown_close(&mut win).is_none(), "no prompt");
    }

    #[test]
    fn close_group_with_the_active_tab_in_it_leaves_a_tab_in_view() {
        let (gui, mut win, id) = window_with_group_in_the_middle();
        win.tabs.switch_to(2).expect("tab exists");

        gui.dispatch_tab_bar_action(TabBarAction::CloseGroup(id), &mut win);

        assert_eq!(tab_ids(&win), vec![0, 3]);
        assert_eq!(win.tabs.active_tab().id, TabId::offset(3));
    }

    #[test]
    fn close_group_with_running_commands_asks_once_for_every_tab() {
        let (mut gui, mut win, id) = window_with_group_in_the_middle();
        run_command_in_tab(&win, 1);
        run_command_in_tab(&win, 2);

        gui.dispatch_tab_bar_action(TabBarAction::CloseGroup(id), &mut win);

        assert_eq!(win.tabs.tab_count(), 4, "nothing closes before the answer");
        let prompt = shown_close(&mut win).expect("one prompt");
        assert_eq!(
            prompt.scope,
            CloseScope::Group {
                id,
                tabs: vec![TabId::offset(1), TabId::offset(2)]
            }
        );
        let tabs: Vec<_> = prompt.running.iter().map(|r| r.tab_id).collect();
        assert_eq!(tabs, vec![TabId::offset(1), TabId::offset(2)]);
        assert!(shown_close(&mut win).is_none(), "and only one");

        answer_close(
            &mut gui,
            &mut win,
            &ConsentOutcome::Confirmed(ConsentRequest::Close(prompt)),
        );
        assert_eq!(tab_ids(&win), vec![0, 3]);
    }

    #[test]
    fn a_cancelled_close_group_closes_nothing() {
        let (mut gui, mut win, id) = window_with_group_in_the_middle();
        run_command_in_tab(&win, 1);
        gui.dispatch_tab_bar_action(TabBarAction::CloseGroup(id), &mut win);
        let prompt = shown_close(&mut win).expect("a prompt");

        answer_close(
            &mut gui,
            &mut win,
            &ConsentOutcome::Cancelled(ConsentRequest::Close(prompt)),
        );

        assert_eq!(tab_ids(&win), vec![0, 1, 2, 3]);
    }

    #[test]
    fn close_group_does_nothing_when_the_group_holds_every_tab() {
        let (gui, mut win) = app_with_window(2);
        let id = group_of(&mut win, &[0, 1]);
        run_command_in_tab(&win, 0);

        gui.dispatch_tab_bar_action(TabBarAction::CloseGroup(id), &mut win);

        assert_eq!(tab_ids(&win), vec![0, 1]);
        assert!(shown_close(&mut win).is_none(), "no prompt either");

        win.close_group(id);
        assert_eq!(tab_ids(&win), vec![0, 1], "nor does a confirmed close");
    }

    /// Open the prompt of Close Group for the middle group of
    /// [`window_with_group_in_the_middle`] (tabs 1 and 2, with a command
    /// running in tab 1).
    fn prompted_close_group() -> (FreminalGui, PerWindowState, TabGroupId, ClosePrompt) {
        let (gui, mut win, id) = window_with_group_in_the_middle();
        run_command_in_tab(&win, 1);
        gui.dispatch_tab_bar_action(TabBarAction::CloseGroup(id), &mut win);
        let prompt = shown_close(&mut win).expect("a prompt");
        (gui, win, id, prompt)
    }

    fn confirm_close(gui: &mut FreminalGui, win: &mut PerWindowState, prompt: ClosePrompt) {
        answer_close(
            gui,
            win,
            &ConsentOutcome::Confirmed(ConsentRequest::Close(prompt)),
        );
    }

    #[test]
    fn a_tab_that_joined_the_group_while_the_prompt_was_open_is_not_closed() {
        let (mut gui, mut win, id, prompt) = prompted_close_group();
        win.tabs.add_tab_to_group(3, id).expect("tab 3 exists");
        assert_eq!(memberships(&win), [None, Some(0), Some(0), Some(0)]);

        confirm_close(&mut gui, &mut win, prompt);

        assert_eq!(tab_ids(&win), vec![0, 3], "only the tabs the prompt named");
    }

    #[test]
    fn a_tab_that_left_the_group_while_the_prompt_was_open_is_still_closed() {
        let (mut gui, mut win, _id, prompt) = prompted_close_group();
        win.tabs.remove_tab_from_group(2).expect("tab 2 exists");

        confirm_close(&mut gui, &mut win, prompt);

        assert_eq!(tab_ids(&win), vec![0, 3], "it was covered by the prompt");
    }

    #[test]
    fn a_confirmed_close_group_for_a_vanished_group_closes_the_tabs_it_named() {
        let (mut gui, mut win, id, prompt) = prompted_close_group();
        gui.dispatch_tab_bar_action(TabBarAction::Ungroup(id), &mut win);

        confirm_close(&mut gui, &mut win, prompt);

        assert_eq!(tab_ids(&win), vec![0, 3]);
    }

    #[test]
    fn a_confirmed_close_never_closes_every_tab_of_the_window() {
        let (mut gui, mut win, id, prompt) = prompted_close_group();
        // The other tabs closed meanwhile, so the named tabs are all there is.
        win.close_tab(3);
        win.close_tab(0);
        assert_eq!(tab_ids(&win), vec![1, 2]);

        confirm_close(&mut gui, &mut win, prompt);

        assert_eq!(
            tab_ids(&win),
            vec![1, 2],
            "{id:?}: the window is not closed"
        );
    }

    // ── A close prompt acts on what it named ─────────

    /// Make `pane` run a command.
    fn run_command_in_pane(win: &PerWindowState, pane: PaneId) {
        use freminal_common::buffer_states::command_block::CommandBlock;
        use freminal_common::buffer_states::ftcs::MarkerKey;
        use freminal_common::buffer_states::row_number::RowNumber;

        let pane = win
            .tabs
            .iter()
            .find_map(|tab| tab.pane_tree.find(pane))
            .expect("the pane exists");
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f"));
        block.output_start_row = Some(RowNumber::new(1));
        let mut snapshot = (**pane.arc_swap.load()).clone();
        snapshot.command_blocks = vec![block].into();
        pane.arc_swap.store(std::sync::Arc::new(snapshot));
    }

    /// End `pane`'s program the way the PTY thread reports it, then run the
    /// per-frame death poll that removes it.
    pub(super) fn exit_program(win: &mut PerWindowState, pane: PaneId) {
        use crate::gui::frame_drain::{DeadPaneOutcome, process_dead_panes};
        use crate::gui::pane_exit::{ChildInput, PaneDeath};

        let (dead_tx, dead_rx) = crossbeam_channel::bounded(1);
        dead_tx
            .send(PaneDeath::Closed(ChildInput::Never))
            .expect("the channel is open");
        win.tabs
            .iter_mut()
            .find_map(|tab| tab.pane_tree.find_mut(pane))
            .expect("the pane exists")
            .pty_dead_rx = dead_rx;
        let outcome = process_dead_panes(
            win,
            &mut crate::gui::restored_session::RestoredSession::new(),
        );
        assert_eq!(outcome, DeadPaneOutcome::Continue);
    }

    /// The panes of every tab, in tab order.
    fn panes_by_tab(win: &PerWindowState) -> Vec<Vec<PaneId>> {
        win.tabs
            .iter()
            .map(|tab| {
                tab.pane_tree
                    .iter_panes()
                    .expect("a tree")
                    .iter()
                    .map(|pane| pane.id)
                    .collect()
            })
            .collect()
    }

    /// The active pane of the tab at `index`.
    fn pane_of_tab(win: &PerWindowState, index: usize) -> PaneId {
        win.tabs.iter().nth(index).expect("tab exists").active_pane
    }

    /// Run the guarded close of the focused pane in a headless frame.
    fn guarded_close_focused(gui: &FreminalGui, win: &mut PerWindowState) {
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            gui.guarded_close_pane(ui, win);
        })
        .drop_without_applying_deltas();
    }

    /// Three tabs, the last split in three with its second pane focused and
    /// running a command, and the pane prompt open for it. Returns the panes
    /// of the split tab.
    fn prompted_pane_close() -> (FreminalGui, PerWindowState, [PaneId; 3], ClosePrompt) {
        use crate::gui::panes::SplitDirection;

        let (gui, mut win) = app_with_window(3);
        win.tabs.switch_to(2).expect("tab exists");
        let first = win.tabs.active_tab().active_pane;
        let mut ids = PaneIdGenerator::new(500);
        let mut split = |win: &mut PerWindowState, at| {
            win.tabs
                .active_tab_mut()
                .pane_tree
                .split(at, SplitDirection::Vertical, &mut ids, |id| {
                    crate::gui::app_impl::window_bench::detached_pane(id).0
                })
                .expect("the pane splits")
        };
        let named = split(&mut win, first);
        let last = split(&mut win, named);
        win.tabs.active_tab_mut().active_pane = named;
        run_command_in_pane(&win, named);
        guarded_close_focused(&gui, &mut win);
        let prompt = shown_close(&mut win).expect("a prompt");
        (gui, win, [first, named, last], prompt)
    }

    /// Tabs 0, 1 and 2, with the prompt open for closing tab 1.
    fn prompted_tab_close() -> (FreminalGui, PerWindowState, ClosePrompt) {
        let (gui, mut win) = app_with_window(3);
        win.tabs.switch_to(0).expect("tab exists");
        run_command_in_tab(&win, 1);
        gui.dispatch_tab_bar_action(TabBarAction::Close(1), &mut win);
        let prompt = shown_close(&mut win).expect("a prompt");
        (gui, win, prompt)
    }

    #[test]
    fn a_confirmed_tab_close_closes_the_named_tab_after_an_earlier_tab_exits() {
        let (mut gui, mut win, prompt) = prompted_tab_close();
        let first = pane_of_tab(&win, 0);
        exit_program(&mut win, first);
        assert_eq!(tab_ids(&win), vec![1, 2], "setup");

        confirm_close(&mut gui, &mut win, prompt);

        assert_eq!(tab_ids(&win), vec![2]);
    }

    #[test]
    fn a_confirmed_tab_close_does_nothing_when_the_named_tab_is_gone() {
        let (mut gui, mut win, prompt) = prompted_tab_close();
        let named = pane_of_tab(&win, 1);
        exit_program(&mut win, named);
        assert_eq!(tab_ids(&win), vec![0, 2], "setup");

        confirm_close(&mut gui, &mut win, prompt);

        assert_eq!(tab_ids(&win), vec![0, 2]);
    }

    #[test]
    fn a_confirmed_tab_close_closes_the_named_tab_when_another_is_active() {
        let (mut gui, mut win, prompt) = prompted_tab_close();
        win.tabs.switch_to(2).expect("tab exists");

        confirm_close(&mut gui, &mut win, prompt);

        assert_eq!(tab_ids(&win), vec![0, 2]);
        assert_eq!(win.tabs.active_tab().id, TabId::offset(2));
    }

    #[test]
    fn a_confirmed_pane_close_closes_the_named_pane_and_leaves_the_others() {
        let (mut gui, mut win, [first, _named, last], prompt) = prompted_pane_close();

        confirm_close(&mut gui, &mut win, prompt);

        assert_eq!(panes_by_tab(&win)[2], vec![first, last]);
        assert_eq!(win.tabs.active_tab().active_pane, first);
    }

    #[test]
    fn a_confirmed_pane_close_does_nothing_when_the_named_pane_has_exited() {
        let (mut gui, mut win, [first, named, last], prompt) = prompted_pane_close();
        exit_program(&mut win, named);
        assert_eq!(panes_by_tab(&win)[2], vec![first, last], "setup");
        let before = panes_by_tab(&win);

        confirm_close(&mut gui, &mut win, prompt);

        assert_eq!(panes_by_tab(&win), before);
    }

    #[test]
    fn a_confirmed_pane_close_closes_the_named_pane_after_focus_moved() {
        let (mut gui, mut win, [first, _named, last], prompt) = prompted_pane_close();
        win.focus_pane_in_active_tab(last);
        win.tabs.active_tab_mut().zoomed_pane = Some(last);

        confirm_close(&mut gui, &mut win, prompt);

        assert_eq!(panes_by_tab(&win)[2], vec![first, last]);
        let tab = win.tabs.active_tab();
        assert_eq!(tab.active_pane, last, "focus stays on the pane in use");
        assert_eq!(tab.zoomed_pane, Some(last), "and so does its zoom");
    }

    #[test]
    fn a_confirmed_pane_close_closes_the_named_pane_when_another_tab_is_active() {
        let (mut gui, mut win, [first, _named, last], prompt) = prompted_pane_close();
        win.tabs.switch_to(0).expect("tab exists");
        let others = panes_by_tab(&win)[..2].to_vec();

        confirm_close(&mut gui, &mut win, prompt);

        assert_eq!(panes_by_tab(&win)[..2], others);
        assert_eq!(panes_by_tab(&win)[2], vec![first, last]);
        assert_eq!(win.tabs.active_index(), 0, "the view does not move");
        let split_tab = win.tabs.iter().nth(2).expect("the split tab");
        assert_eq!(
            split_tab.active_pane, first,
            "its focus moves to a survivor"
        );
    }

    #[test]
    fn a_confirmed_pane_close_of_a_background_tabs_last_pane_closes_that_tab() {
        let (mut gui, mut win) = app_with_window(3);
        win.tabs.switch_to(1).expect("tab exists");
        run_command_in_tab(&win, 1);
        guarded_close_focused(&gui, &mut win);
        let prompt = shown_close(&mut win).expect("a prompt");
        win.tabs.switch_to(2).expect("tab exists");

        confirm_close(&mut gui, &mut win, prompt);

        assert_eq!(tab_ids(&win), vec![0, 2]);
        assert_eq!(win.tabs.active_tab().id, TabId::offset(2));
    }

    // ── Program-status acknowledgement ─────────

    /// Give every tab's active pane an unacknowledged `error` record.
    fn report_error_on_every_tab(tabs: &TabManager) {
        use crate::gui::test_support::{publish_program_status, status_entry};
        use freminal_common::buffer_states::program_status::ReportedState;

        for tab in tabs {
            let pane = tab.active_pane().expect("every tab has an active pane");
            publish_program_status(pane, vec![status_entry(ReportedState::Error, 4)]);
        }
    }

    /// The badge each tab's bar shows, in tab order, as a frame that loads the
    /// records first and then draws the bar would show it.
    fn badges_of_tabs(
        tabs: &mut TabManager,
    ) -> Vec<Option<crate::gui::program_status_badge::ProgramStatusBadge>> {
        let look = crate::gui::program_status_watch::refresh_program_status(tabs);
        tabs.iter()
            .map(|tab| crate::gui::chrome_damage::TabBarSample::program_status_of(tab, &look))
            .collect()
    }

    #[test]
    fn a_new_tab_placed_at_the_previous_active_index_is_an_arrival() {
        use crate::gui::program_status_badge::ProgramStatusBadge::Error;
        use crate::gui::test_support::{publish_program_status, status_entry};
        use freminal_common::buffer_states::program_status::ReportedState;

        // Tab 0 is the group; tab 1, just after it, is active. A tab added at
        // the end of the group takes index 1 and the old tab moves to 2.
        let (_gui, mut win) = app_with_window(3);
        let id = group_of(&mut win, &[0]);
        win.tabs.switch_to(1).expect("tab exists");
        report_error_on_every_tab(&win.tabs);
        let added = crate::gui::tab_groups::test_support::dummy_tab(9);
        publish_program_status(
            added.active_pane().expect("a pane"),
            vec![status_entry(ReportedState::Error, 4)],
        );

        win.settling_active_tab_change("NewTabInGroup", |win| {
            win.tabs
                .add_tab_to_group_end(added, id)
                .expect("the group exists");
        });

        assert_eq!(
            win.tabs.active_index(),
            1,
            "the new tab is at the old index"
        );
        assert_eq!(
            badges_of_tabs(&mut win.tabs),
            vec![Some(Error), None, Some(Error), Some(Error)],
            "the tab arrived at is acknowledged, not just its bell cleared"
        );
    }

    #[test]
    fn every_way_of_switching_tabs_acknowledges_the_tab_switched_to() {
        use crate::gui::program_status_badge::ProgramStatusBadge::Error;

        type Switch = fn(&mut FreminalGui, &mut PerWindowState);
        // (site, tab active before, tab active after, how it is switched).
        let cases: [(&str, usize, usize, Switch); 6] = [
            ("switch_to_tab_n", 1, 2, |_, win| win.switch_to_tab_n(2)),
            ("TabBarAction::SwitchTo", 1, 2, |gui, win| {
                gui.dispatch_tab_bar_action(TabBarAction::SwitchTo(2), win);
            }),
            ("SwitchToTab1", 1, 0, |gui, win| {
                gui.apply_deferred_action(KeyAction::SwitchToTab1, win, window_id());
            }),
            ("NextTab", 1, 2, |gui, win| {
                gui.apply_deferred_action(KeyAction::NextTab, win, window_id());
            }),
            ("PrevTab", 1, 0, |gui, win| {
                gui.apply_deferred_action(KeyAction::PrevTab, win, window_id());
            }),
            ("closing the active tab", 1, 1, |_, win| win.close_tab(1)),
        ];
        for (site, before, after, switch) in cases {
            let (mut gui, mut win) = app_with_window(3);
            win.tabs.switch_to(before).expect("tab exists");
            report_error_on_every_tab(&win.tabs);
            assert_eq!(
                badges_of_tabs(&mut win.tabs),
                vec![Some(Error); 3],
                "{site}: setup, the active tab shows its error too"
            );

            switch(&mut gui, &mut win);

            assert_eq!(win.tabs.active_index(), after, "{site}: the tab shown");
            let badges = badges_of_tabs(&mut win.tabs);
            for (index, badge) in badges.iter().enumerate() {
                if index == after {
                    assert_eq!(*badge, None, "{site}: the tab switched to is acknowledged");
                } else {
                    assert_eq!(*badge, Some(Error), "{site}: tab {index} is not");
                }
            }
        }
    }

    /// Ring the bell of every tab's active pane.
    fn ring_every_tabs_bell(tabs: &mut TabManager) {
        for tab in tabs.iter_mut() {
            tab.active_pane_mut()
                .expect("every tab has an active pane")
                .bell_active = true;
        }
    }

    /// Whether the active pane of the tab at `index` still has its bell on.
    fn bell_on_in_tab(tabs: &TabManager, index: usize) -> bool {
        tabs.iter()
            .nth(index)
            .and_then(Tab::active_pane)
            .is_some_and(|pane| pane.bell_active)
    }

    #[test]
    fn a_switch_that_stays_on_the_active_tab_keeps_its_badge_and_clears_its_bell() {
        use crate::gui::program_status_badge::ProgramStatusBadge::Error;

        type Switch = fn(&mut FreminalGui, &mut PerWindowState);
        // (site, tabs in the window, how it is switched). The tab active
        // before is the tab active after, in every case.
        let cases: [(&str, u64, Switch); 6] = [
            ("SwitchToTab1 on tab 1", 3, |gui, win| {
                gui.apply_deferred_action(KeyAction::SwitchToTab1, win, window_id());
            }),
            ("switch_to_tab_n on tab 1", 3, |_, win| {
                win.switch_to_tab_n(0);
            }),
            ("TabBarAction::SwitchTo of the active tab", 3, |gui, win| {
                gui.dispatch_tab_bar_action(TabBarAction::SwitchTo(0), win);
            }),
            ("NextTab in a window of one", 1, |gui, win| {
                gui.apply_deferred_action(KeyAction::NextTab, win, window_id());
            }),
            ("PrevTab in a window of one", 1, |gui, win| {
                gui.apply_deferred_action(KeyAction::PrevTab, win, window_id());
            }),
            ("SwitchToTab1 in a window of one", 1, |gui, win| {
                gui.apply_deferred_action(KeyAction::SwitchToTab1, win, window_id());
            }),
        ];
        for (site, tab_count, switch) in cases {
            let (mut gui, mut win) = app_with_window(tab_count);
            win.tabs.switch_to(0).expect("tab 0 exists");
            report_error_on_every_tab(&win.tabs);
            ring_every_tabs_bell(&mut win.tabs);

            switch(&mut gui, &mut win);

            assert_eq!(win.tabs.active_index(), 0, "{site}: no tab change");
            let badges = badges_of_tabs(&mut win.tabs);
            assert_eq!(
                badges,
                vec![Some(Error); usize::try_from(tab_count).expect("small")],
                "{site}: nothing is acknowledged without an arrival"
            );
            assert!(
                !bell_on_in_tab(&win.tabs, 0),
                "{site}: the active tab's bell clears as it always has"
            );
            for index in 1..badges.len() {
                assert!(bell_on_in_tab(&win.tabs, index), "{site}: tab {index}");
            }
        }
    }

    #[test]
    fn a_real_switch_still_acknowledges_and_clears_the_bell() {
        use crate::gui::program_status_badge::ProgramStatusBadge::Error;

        let (mut gui, mut win) = app_with_window(2);
        win.tabs.switch_to(0).expect("tab 0 exists");
        report_error_on_every_tab(&win.tabs);
        ring_every_tabs_bell(&mut win.tabs);

        gui.apply_deferred_action(KeyAction::SwitchToTab2, &mut win, window_id());

        assert_eq!(win.tabs.active_index(), 1);
        assert_eq!(badges_of_tabs(&mut win.tabs), vec![Some(Error), None]);
        assert!(!bell_on_in_tab(&win.tabs, 1));
        assert!(bell_on_in_tab(&win.tabs, 0));
    }

    #[test]
    fn focusing_a_pane_in_another_tab_acknowledges_only_that_pane() {
        use crate::gui::program_status_badge::ProgramStatusBadge::Error;

        let (_gui, mut win) = app_with_window(2);
        win.tabs.switch_to(0).expect("tab 0 exists");
        report_error_on_every_tab(&win.tabs);
        let second = win
            .tabs
            .iter()
            .nth(1)
            .and_then(Tab::active_pane)
            .map(|pane| pane.id)
            .expect("tab 1 has an active pane");

        assert_eq!(
            focus_pane_in_tabs(&mut win.tabs, second),
            PaneFocusOutcome::Focused
        );

        assert_eq!(badges_of_tabs(&mut win.tabs), vec![Some(Error), None]);
    }

    /// Split the active tab's pane and give both panes an unacknowledged
    /// `error`. Returns `(first, second)`, the first still being active.
    fn split_active_tab_with_errors(win: &mut PerWindowState) -> (PaneId, PaneId) {
        use crate::gui::panes::SplitDirection;
        use crate::gui::test_support::{publish_program_status, status_entry};
        use freminal_common::buffer_states::program_status::ReportedState;

        let first = win.tabs.active_tab().active_pane;
        let mut ids = PaneIdGenerator::new(500);
        let second = win
            .tabs
            .active_tab_mut()
            .pane_tree
            .split(first, SplitDirection::Vertical, &mut ids, |id| {
                crate::gui::app_impl::window_bench::detached_pane(id).0
            })
            .expect("the pane splits");
        for id in [first, second] {
            let pane = win
                .tabs
                .active_tab()
                .pane_tree
                .find(id)
                .expect("the pane is in the tree");
            publish_program_status(pane, vec![status_entry(ReportedState::Error, 4)]);
        }
        (first, second)
    }

    /// Whether `pane` in `tab` still has an unacknowledged `error` showing.
    fn pane_shows_error(tab: &Tab, pane: PaneId) -> bool {
        let pane = tab.pane_tree.find(pane).expect("the pane is in the tree");
        crate::gui::program_status_badge::shown_badge(
            &pane.arc_swap.load().program_status,
            pane.view_state.program_status_ack,
        )
        .is_some()
    }

    #[test]
    fn focusing_another_pane_of_the_visible_tab_acknowledges_that_pane() {
        let (_gui, mut win) = app_with_window(1);
        let (first, second) = split_active_tab_with_errors(&mut win);

        // Directional focus and focus by click both end here.
        win.focus_pane_in_active_tab(second);

        let tab = win.tabs.active_tab();
        assert!(!pane_shows_error(tab, second), "the focused pane is seen");
        assert!(pane_shows_error(tab, first), "the pane left is not");
    }

    #[test]
    fn focus_pane_in_tabs_within_the_active_tab_acknowledges_but_keeps_the_bell() {
        let (_gui, mut win) = app_with_window(1);
        let (first, second) = split_active_tab_with_errors(&mut win);
        if let Some(pane) = win.tabs.active_tab_mut().pane_tree.find_mut(second) {
            pane.bell_active = true;
        }

        assert_eq!(
            focus_pane_in_tabs(&mut win.tabs, second),
            PaneFocusOutcome::Focused
        );

        let tab = win.tabs.active_tab();
        assert!(!pane_shows_error(tab, second));
        assert!(pane_shows_error(tab, first));
        assert!(
            tab.pane_tree
                .find(second)
                .is_some_and(|pane| pane.bell_active),
            "no tab switch, so the bell rule is unchanged"
        );
    }

    #[test]
    fn closing_the_focused_pane_acknowledges_the_pane_left_in_view() {
        let (_gui, mut win) = app_with_window(1);
        let (first, second) = split_active_tab_with_errors(&mut win);
        win.tabs.active_tab_mut().active_pane = second;

        let ctx = egui::Context::default();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            FreminalGui::close_pane(ui, &mut win, second);
        });
        output.drop_without_applying_deltas();

        let tab = win.tabs.active_tab();
        assert_eq!(tab.active_pane, first);
        assert!(!pane_shows_error(tab, first));
    }

    #[test]
    fn a_dying_active_pane_acknowledges_the_survivor_only_in_the_visible_tab() {
        use crate::gui::frame_drain::{DeadPaneOutcome, process_dead_panes};

        for visible in [true, false] {
            let (_gui, mut win) = app_with_window(2);
            // Tab 1 holds the split and the dying pane; tab 0 is the other.
            win.tabs.switch_to(1).expect("tab 1 exists");
            let (first, second) = split_active_tab_with_errors(&mut win);
            win.tabs.active_tab_mut().active_pane = second;
            if let Some(pane) = win.tabs.active_tab_mut().pane_tree.find_mut(second) {
                pane.life = crate::gui::panes::PaneLife::CloseRequested;
            }
            if !visible {
                win.tabs.switch_to(0).expect("tab 0 exists");
            }

            let outcome = process_dead_panes(
                &mut win,
                &mut crate::gui::restored_session::RestoredSession::new(),
            );

            assert_eq!(outcome, DeadPaneOutcome::Continue, "visible {visible}");
            let tab = win
                .tabs
                .iter()
                .nth(1)
                .expect("the split tab is still there");
            assert_eq!(tab.active_pane, first, "visible {visible}");
            assert_eq!(
                pane_shows_error(tab, first),
                !visible,
                "the survivor is acknowledged only when its tab is in view"
            );
        }
    }

    /// Three tabs (A, B, C) with their panes' input receivers, the window taken
    /// out of the app's map as `update()` holds it.
    fn three_tabs_with_receivers() -> (
        FreminalGui,
        PerWindowState,
        Vec<crossbeam_channel::Receiver<InputEvent>>,
    ) {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[3]);
        let win = gui.windows.remove(&window_id()).expect("window 1 exists");
        let receivers = panes
            .into_iter()
            .flatten()
            .map(|(_, receiver)| receiver)
            .collect();
        (gui, win, receivers)
    }

    /// Mark the active pane of tab `index` as dead, so the next sweep closes it.
    fn kill_tab_pane(win: &mut PerWindowState, index: usize) {
        let pane = win
            .tabs
            .iter_mut()
            .nth(index)
            .and_then(Tab::active_pane_mut)
            .expect("the tab has an active pane");
        pane.life = crate::gui::panes::PaneLife::CloseRequested;
    }

    fn focus_gained(receiver: &crossbeam_channel::Receiver<InputEvent>) -> bool {
        receiver
            .try_iter()
            .any(|event| matches!(event, InputEvent::FocusChange(true)))
    }

    #[test]
    fn a_background_tab_dying_does_not_acknowledge_the_tab_behind_it() {
        use crate::gui::frame_drain::{DeadPaneOutcome, process_dead_panes};
        use crate::gui::program_status_badge::ProgramStatusBadge::Error;

        let (_gui, mut win, receivers) = three_tabs_with_receivers();
        // A (tab 0) is visible; B (tab 1) dies; C (tab 2) holds an unseen
        // error and a bell.
        win.tabs.switch_to(0).expect("tab 0 exists");
        let visible = win.tabs.active_tab().id;
        report_error_on_every_tab(&win.tabs);
        if let Some(pane) = win.tabs.iter_mut().nth(2).and_then(Tab::active_pane_mut) {
            pane.bell_active = true;
        }
        win.tabs
            .iter_mut()
            .next()
            .and_then(Tab::active_pane_mut)
            .expect("tab 0 has an active pane")
            .mark_seen();
        kill_tab_pane(&mut win, 1);
        for receiver in &receivers {
            receiver.try_iter().for_each(drop);
        }

        let outcome = process_dead_panes(
            &mut win,
            &mut crate::gui::restored_session::RestoredSession::new(),
        );

        assert_eq!(outcome, DeadPaneOutcome::Continue);
        assert_eq!(win.tabs.tab_count(), 2, "the dead tab is gone");
        assert_eq!(win.tabs.active_tab().id, visible, "A is still in view");
        assert_eq!(badges_of_tabs(&mut win.tabs), vec![None, Some(Error)]);
        let third = win
            .tabs
            .iter()
            .nth(1)
            .and_then(Tab::active_pane)
            .expect("C has an active pane");
        assert!(third.bell_active, "C's bell is not cleared");
        assert!(
            !focus_gained(&receivers[2]),
            "C's pane never became visible, so it is not told it is focused"
        );
    }

    #[test]
    fn the_visible_tab_dying_acknowledges_and_focuses_the_tab_that_replaces_it() {
        use crate::gui::frame_drain::{DeadPaneOutcome, process_dead_panes};
        use crate::gui::program_status_badge::ProgramStatusBadge::Error;

        let (_gui, mut win, receivers) = three_tabs_with_receivers();
        win.tabs.switch_to(0).expect("tab 0 exists");
        report_error_on_every_tab(&win.tabs);
        for index in [1, 2] {
            if let Some(pane) = win
                .tabs
                .iter_mut()
                .nth(index)
                .and_then(Tab::active_pane_mut)
            {
                pane.bell_active = true;
            }
        }
        let successor = win.tabs.iter().nth(1).map(|tab| tab.id);
        kill_tab_pane(&mut win, 0);
        for receiver in &receivers {
            receiver.try_iter().for_each(drop);
        }

        let outcome = process_dead_panes(
            &mut win,
            &mut crate::gui::restored_session::RestoredSession::new(),
        );

        assert_eq!(outcome, DeadPaneOutcome::Continue);
        assert_eq!(win.tabs.tab_count(), 2);
        assert_eq!(win.tabs.active_index(), 0);
        assert_eq!(Some(win.tabs.active_tab().id), successor, "B is revealed");
        let shown = win
            .tabs
            .active_tab()
            .active_pane()
            .expect("the revealed tab has an active pane");
        assert!(!shown.bell_active, "the revealed pane's bell is cleared");
        assert_eq!(
            badges_of_tabs(&mut win.tabs),
            vec![None, Some(Error)],
            "the revealed tab is acknowledged, the other is not"
        );
        assert!(focus_gained(&receivers[1]), "the revealed pane is focused");
        assert!(!focus_gained(&receivers[2]), "the other tab is not");
    }

    #[test]
    fn a_report_after_the_switch_shows_again() {
        use crate::gui::test_support::{publish_program_status, status_entry};
        use freminal_common::buffer_states::program_status::ReportedState;

        let (mut gui, mut win) = app_with_window(2);
        win.tabs.switch_to(0).expect("tab 0 exists");
        report_error_on_every_tab(&win.tabs);
        gui.apply_deferred_action(KeyAction::NextTab, &mut win, window_id());
        assert_eq!(win.tabs.active_index(), 1);
        assert_eq!(badges_of_tabs(&mut win.tabs)[1], None);

        // The program reports an error again: a later `updated`.
        let pane = win
            .tabs
            .active_tab()
            .active_pane()
            .expect("the active tab has an active pane");
        publish_program_status(pane, vec![status_entry(ReportedState::Error, 5)]);

        assert!(badges_of_tabs(&mut win.tabs)[1].is_some());
    }

    /// Queue a paste of `text` (guarded) on the active pane of `win`.
    fn queue_on_active_pane(win: &mut PerWindowState, text: &str) {
        if let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() {
            pane.view_state.pending_pastes.push(PendingPaste {
                text: text.to_owned(),
                guard_mode: crate::gui::view_state::PasteGuardMode::Enforced,
                origin: crate::gui::view_state::PasteOrigin::Requested,
                audience: crate::gui::view_state::PasteAudience::everyone(),
            });
        }
    }

    fn queued_on_active_pane(win: &mut PerWindowState) -> usize {
        win.tabs
            .active_tab_mut()
            .active_pane_mut()
            .map_or(0, |pane| pane.view_state.pending_pastes.len())
    }

    /// Open the paste prompt on `win` for the active pane.
    fn open_paste_prompt(gui: &FreminalGui, win: &mut PerWindowState) {
        let analysis = gui.paste_guard.analyze("a\nb", &gui.config.paste_guard);
        let tab = win.tabs.active_tab();
        let target = crate::gui::paste_guard::PasteTarget {
            tab_id: tab.id,
            pane_id: tab.active_pane,
        };
        win.consent
            .open_paste(crate::gui::consent::PastePrompt::new(
                "a\nb".to_owned(),
                analysis,
                target,
            ));
    }

    #[test]
    fn a_pending_paste_is_taken_with_a_frame_and_an_empty_queue_requests_none() {
        let (_gui, mut win) = app_with_window(1);

        assert!(win.take_pending_paste().is_none());
        assert_eq!(win.follow_up, FollowUpFrame::NotNeeded);

        queue_on_active_pane(&mut win, "ls");
        let taken = win.take_pending_paste();

        assert_eq!(taken.map(|paste| paste.text), Some("ls".to_owned()));
        assert_eq!(win.follow_up, FollowUpFrame::Needed);
        assert!(win.take_pending_paste().is_none(), "taken exactly once");
    }

    #[test]
    fn queued_pastes_are_taken_oldest_first() {
        let (_gui, mut win) = app_with_window(1);
        for body in ["one", "two", "three"] {
            queue_on_active_pane(&mut win, body);
        }

        let mut taken = Vec::new();
        while let Some(paste) = win.take_pending_paste() {
            taken.push(paste.text);
        }

        assert_eq!(taken, ["one", "two", "three"]);
    }

    #[test]
    fn nothing_is_taken_while_the_paste_prompt_is_open_and_the_queue_is_kept() {
        let (gui, mut win) = app_with_window(1);
        queue_on_active_pane(&mut win, "waits");
        queue_on_active_pane(&mut win, "also waits");
        open_paste_prompt(&gui, &mut win);

        assert!(win.take_pending_paste().is_none());
        assert_eq!(queued_on_active_pane(&mut win), 2, "none was dropped");
        assert_eq!(
            win.follow_up,
            FollowUpFrame::NotNeeded,
            "an open prompt must not turn into a repaint every frame"
        );
    }

    #[test]
    fn a_broadcast_or_close_prompt_does_not_hold_back_queued_pastes() {
        let (_gui, mut win) = app_with_window(1);
        win.consent
            .open_broadcast(crate::gui::consent::BroadcastPrompt {
                tab_id: win.tabs.active_tab().id,
                pane_count: 1,
            });
        win.consent.open_close(crate::gui::consent::ClosePrompt {
            scope: crate::gui::close_guard::CloseScope::Window,
            running: Vec::new(),
        });
        queue_on_active_pane(&mut win, "goes through");

        assert_eq!(
            win.take_pending_paste().map(|paste| paste.text),
            Some("goes through".to_owned())
        );
    }

    #[test]
    fn a_paste_prompt_behind_other_prompts_still_holds_back_queued_pastes() {
        let (gui, mut win) = app_with_window(1);
        win.consent
            .open_broadcast(crate::gui::consent::BroadcastPrompt {
                tab_id: win.tabs.active_tab().id,
                pane_count: 1,
            });
        open_paste_prompt(&gui, &mut win);
        queue_on_active_pane(&mut win, "waits");

        assert!(win.take_pending_paste().is_none());
        assert_eq!(queued_on_active_pane(&mut win), 1);
    }

    #[test]
    fn the_queue_is_drained_again_once_the_paste_prompt_is_resolved() {
        let (gui, mut win) = app_with_window(1);
        queue_on_active_pane(&mut win, "first after");
        queue_on_active_pane(&mut win, "second after");
        open_paste_prompt(&gui, &mut win);
        assert!(win.take_pending_paste().is_none());

        // The user cancels the prompt with Escape in a real frame.
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: Some(egui::Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let ctx = egui::Context::default();
        crate::gui::consent::headless_frame(&mut win.consent, &ctx, Vec::new());
        crate::gui::consent::headless_frame(&mut win.consent, &ctx, vec![escape]);
        assert!(!win.consent.has_paste());

        assert_eq!(
            win.take_pending_paste().map(|paste| paste.text),
            Some("first after".to_owned())
        );
        assert_eq!(win.follow_up, FollowUpFrame::Needed);
        assert_eq!(queued_on_active_pane(&mut win), 1);
    }

    #[test]
    fn a_pane_that_is_not_active_keeps_its_queued_pastes() {
        let (_gui, mut win) = app_with_window(2);
        win.tabs.switch_to(0).expect("tab 0 exists");
        queue_on_active_pane(&mut win, "for tab zero");

        // The user moves to the other tab: the paste is not theirs to take
        // there, and it is not dropped either.
        win.tabs.switch_to(1).expect("tab 1 exists");
        assert!(win.take_pending_paste().is_none());
        assert_eq!(win.follow_up, FollowUpFrame::NotNeeded);

        win.tabs.switch_to(0).expect("tab 0 exists");
        assert_eq!(
            win.take_pending_paste().map(|paste| paste.text),
            Some("for tab zero".to_owned()),
            "back on the pane, its paste is still queued"
        );
    }

    #[test]
    fn a_pending_close_pane_is_taken_with_a_frame_and_none_requests_none() {
        let (_gui, mut win) = app_with_window(1);

        assert_eq!(win.take_pending_close_pane(), PendingClosePane::NotPending);
        assert_eq!(win.follow_up, FollowUpFrame::NotNeeded);

        win.pending_close_pane = true;
        assert_eq!(win.take_pending_close_pane(), PendingClosePane::Pending);
        assert_eq!(win.follow_up, FollowUpFrame::Needed);
        assert_eq!(
            win.take_pending_close_pane(),
            PendingClosePane::NotPending,
            "taken exactly once"
        );
    }

    #[test]
    fn a_pending_focus_direction_is_taken_with_a_frame_and_none_requests_none() {
        let (_gui, mut win) = app_with_window(1);

        assert!(win.take_pending_focus_direction().is_none());
        assert_eq!(win.follow_up, FollowUpFrame::NotNeeded);

        win.pending_focus_direction = Some(KeyAction::FocusPaneRight);
        assert_eq!(
            win.take_pending_focus_direction(),
            Some(KeyAction::FocusPaneRight)
        );
        assert_eq!(win.follow_up, FollowUpFrame::Needed);
        assert!(win.take_pending_focus_direction().is_none());
    }

    #[test]
    fn switching_the_active_pane_requests_a_frame_and_the_same_pane_does_not() {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let mut win = gui.windows.remove(&window_id()).expect("window 1 exists");
        let (current, rx) = &panes[0][0];

        win.focus_pane_in_active_tab(*current);
        assert_eq!(
            win.follow_up,
            FollowUpFrame::NotNeeded,
            "the pane is already active"
        );
        assert!(rx.try_recv().is_err(), "no focus event for no change");

        // Focus a real second pane: the pane that loses focus is told, and
        // the one that gains it too.
        let mut ids = PaneIdGenerator::new(300);
        let mut split_rx = None;
        let other = win
            .tabs
            .active_tab_mut()
            .pane_tree
            .split(
                *current,
                crate::gui::panes::SplitDirection::Vertical,
                &mut ids,
                |id| {
                    let (pane, rx) = crate::gui::app_impl::window_bench::detached_pane(id);
                    split_rx = Some(rx);
                    pane
                },
            )
            .expect("the pane splits");
        let other_rx = split_rx.expect("the split built its pane");
        win.focus_pane_in_active_tab(other);

        assert_eq!(win.follow_up, FollowUpFrame::Needed);
        assert_eq!(win.tabs.active_tab().active_pane, other);
        match rx.try_recv() {
            Ok(InputEvent::FocusChange(false)) => {}
            other => panic!("expected FocusChange(false), got {other:?}"),
        }
        match other_rx.try_recv() {
            Ok(InputEvent::FocusChange(true)) => {}
            other => panic!("expected FocusChange(true), got {other:?}"),
        }
    }
}

/// Select All settles a selection at once, so it is offered to the PRIMARY
/// selection when that is enabled and supported, from both entries (the menu
/// and the key binding).
#[cfg(test)]
mod select_all_primary_tests {
    use freminal_common::config::Config;
    use freminal_common::keybindings::KeyAction;
    use freminal_terminal_emulator::{io::InputEvent, snapshot::TerminalSnapshot};
    use freminal_windowing::WindowId;

    use crate::gui::FreminalGui;
    use crate::gui::terminal::primary_selection::PrimarySupport;
    use crate::gui::test_support::gui_with_windows;
    use crate::gui::window::PerWindowState;

    /// A window whose one pane shows a 80x24 screen, with the receiver of the
    /// pane's input channel. PRIMARY support is whatever `support` says.
    fn window(
        config: &Config,
        support: PrimarySupport,
    ) -> (PerWindowState, crossbeam_channel::Receiver<InputEvent>) {
        let (_, win, input_rx) = gui_and_window(config, support);
        (win, input_rx)
    }

    /// [`window`], with the app that owns the rest of the window's state, for
    /// tests that dispatch an action through it.
    fn gui_and_window(
        config: &Config,
        support: PrimarySupport,
    ) -> (
        FreminalGui,
        PerWindowState,
        crossbeam_channel::Receiver<InputEvent>,
    ) {
        let (mut gui, mut panes) = gui_with_windows(config, &[1]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        let (_, input_rx) = panes.remove(0).remove(0);
        let mut snap = TerminalSnapshot::empty();
        snap.term_width = 80;
        snap.term_height = 24;
        snap.height = 24;
        snap.total_rows = 24;
        win.tabs
            .active_tab()
            .active_pane()
            .expect("active pane")
            .arc_swap
            .store(std::sync::Arc::new(snap));
        win.terminal_widget.set_primary_support(support);
        (gui, win, input_rx)
    }

    fn extractions(rx: &crossbeam_channel::Receiver<InputEvent>) -> usize {
        rx.try_iter()
            .filter(|e| matches!(e, InputEvent::ExtractSelection { .. }))
            .count()
    }

    fn primary_copy_in_flight(win: &PerWindowState) -> bool {
        win.tabs
            .active_tab()
            .active_pane()
            .is_some_and(|pane| pane.view_state.copy_request.is_in_flight())
    }

    #[test]
    fn the_binding_sends_one_extraction_for_the_whole_window() {
        let (mut gui, mut win, rx) = gui_and_window(&Config::default(), PrimarySupport::Available);

        // The binding's action reaches the window through the deferred-action
        // pipeline, as it does when a bound key is pressed.
        gui.apply_deferred_action(KeyAction::SelectAll, &mut win, WindowId::for_test(1));

        assert_eq!(extractions(&rx), 1);
        assert!(primary_copy_in_flight(&win));
    }

    #[test]
    fn the_menu_entry_sends_one_extraction_for_the_whole_window() {
        let (mut win, rx) = window(&Config::default(), PrimarySupport::Available);
        let mut deferred = Vec::new();

        FreminalGui::dispatch_menu_action(&mut win, KeyAction::SelectAll, &mut deferred);

        assert_eq!(extractions(&rx), 1);
        assert!(primary_copy_in_flight(&win));
        assert!(deferred.is_empty(), "Select All is applied directly");
    }

    #[test]
    fn select_all_sends_nothing_while_primary_is_unavailable() {
        let (mut win, rx) = window(&Config::default(), PrimarySupport::Unavailable);

        win.select_all_in_active_pane();

        assert_eq!(extractions(&rx), 0);
        assert!(!primary_copy_in_flight(&win));
        assert!(
            win.tabs
                .active_tab()
                .active_pane()
                .is_some_and(|pane| pane.view_state.selection.has_selection()),
            "the selection itself is still made"
        );
    }

    #[test]
    fn select_all_sends_nothing_with_the_config_off() {
        let mut config = Config::default();
        config.selection.primary_on_select = false;
        let (mut win, rx) = window(&config, PrimarySupport::Available);

        win.select_all_in_active_pane();

        assert_eq!(extractions(&rx), 0);
        assert!(!primary_copy_in_flight(&win));
    }
}

/// Select All is made against the newest snapshot, so the row numbers it
/// stores must already be that snapshot's: the view follows the snapshot's
/// reflows before it selects, not after, or the next frame's follow translates
/// the fresh selection a second time.
#[cfg(test)]
mod select_all_reflow_tests {
    use std::sync::Arc;

    use freminal_common::config::Config;
    use freminal_terminal_emulator::interface::TerminalEmulator;
    use freminal_windowing::WindowId;

    use crate::gui::panes::reflow_anchors::follow_reflow;
    use crate::gui::test_support::gui_with_windows;
    use crate::gui::view_state::SelectionState;

    #[test]
    fn select_all_follows_a_reflow_the_view_has_not_applied_before_selecting() {
        let (mut gui, mut panes) = gui_with_windows(&Config::default(), &[1]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        let (_, _input_rx) = panes.remove(0).remove(0);

        // 100 lines that wrap differently at 20 columns than at 40, so a
        // narrowing reflow renumbers every row of the retained text.
        let (mut emu, _pty_rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(40, 10, 8, 16);
        for n in 0..100 {
            emu.handle_incoming_data(
                format!("L{n:03}abcdefghijklmnopqrstuvwxyz012345\r\n").as_bytes(),
            );
        }
        let before = emu.build_snapshot();
        emu.handle_resize_event(20, 10, 8, 16);
        let after = emu.build_snapshot();
        assert_ne!(
            before.reflow_latest, after.reflow_latest,
            "fixture: the resize reflowed"
        );

        // The view has followed everything up to `before`, and the pane now
        // publishes `after`, whose reflow it has not followed yet.
        let pane = win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("active pane");
        pane.view_state.applied_reflow = before.reflow_latest;
        pane.arc_swap.store(Arc::new(after.clone()));

        win.select_all_in_active_pane();

        // The next frame follows the same snapshot. Nothing was reflowed
        // since Select All, so the selection must not move.
        let pane = win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("active pane");
        follow_reflow(&mut pane.view_state, &after, &pane.input_tx);

        let mut expected = SelectionState::default();
        expected.select_all(&after);
        assert_eq!(
            (
                pane.view_state.selection.anchor,
                pane.view_state.selection.end
            ),
            (expected.anchor, expected.end),
            "the selection still covers the snapshot's visible window"
        );
    }
}

/// The Edit menu's Copy registers its copy with the selection as it was when
/// the request was sent, however long the pane then goes undrawn.
#[cfg(test)]
mod menu_copy_tests {
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_common::config::Config;
    use freminal_common::keybindings::KeyAction;
    use freminal_terminal_emulator::io::InputEvent;
    use freminal_windowing::WindowId;

    use crate::gui::FreminalGui;
    use crate::gui::panes::copy_request::{
        CopyDestination, CopyPoll, PaneCopyOutcome, poll_all_panes,
    };
    use crate::gui::test_support::gui_with_windows;
    use crate::gui::view_state::{LogicalCell, SelectionState};
    use crate::gui::window::PerWindowState;

    fn selection(anchor_row: u64, end_row: u64) -> SelectionState {
        SelectionState {
            anchor: Some(LogicalCell {
                col: 0,
                row: RowNumber::new(anchor_row),
            }),
            end: Some(LogicalCell {
                col: 4,
                row: RowNumber::new(end_row),
            }),
            ..SelectionState::default()
        }
    }

    #[test]
    fn menu_copy_compares_against_the_selection_at_send_time() {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        let (pane_id, input_rx) = &panes[0][0];
        let (reply_tx, reply_rx) = crossbeam_channel::unbounded::<String>();
        {
            let pane = win
                .tabs
                .active_tab_mut()
                .active_pane_mut()
                .expect("active pane");
            pane.clipboard_rx = reply_rx;
            pane.view_state.selection = selection(1, 2);
        }

        let mut deferred = Vec::new();
        FreminalGui::dispatch_menu_action(&mut win, KeyAction::Copy, &mut deferred);

        assert!(deferred.is_empty(), "Copy is applied directly");
        assert!(
            matches!(input_rx.try_recv(), Ok(InputEvent::ExtractSelection { .. })),
            "the request is sent"
        );
        // The copy is in flight from the moment of the send, with no frame
        // having drawn the pane in between.
        let pane = win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("active pane");
        assert!(pane.view_state.copy_request.is_in_flight());

        // The user selects something else before the pane is next drawn,
        // and the reply then arrives.
        pane.view_state.selection = selection(7, 9);
        reply_tx.send("copied text".to_owned()).unwrap();

        let generation = win
            .tabs
            .active_tab()
            .active_pane()
            .expect("active pane")
            .view_state
            .copy_request
            .in_flight_generation(CopyDestination::Clipboard)
            .expect("the copy is in flight");

        let outcomes = poll_all_panes(&mut win.tabs, std::time::Instant::now());

        assert_eq!(
            outcomes,
            vec![PaneCopyOutcome {
                pane_id: *pane_id,
                poll: CopyPoll::Copied(CopyDestination::Clipboard, "copied text".to_owned()),
                generation,
            }]
        );
        let pane = win.tabs.active_tab().active_pane().expect("active pane");
        assert_eq!(
            pane.view_state.selection.anchor.map(|cell| cell.row),
            Some(RowNumber::new(7)),
            "the newer selection survives the copy of the older one"
        );
    }

    #[test]
    fn menu_copy_clears_the_selection_it_copied() {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        let (_pane_id, _input_rx) = &panes[0][0];
        let (reply_tx, reply_rx) = crossbeam_channel::unbounded::<String>();
        {
            let pane = win
                .tabs
                .active_tab_mut()
                .active_pane_mut()
                .expect("active pane");
            pane.clipboard_rx = reply_rx;
            pane.view_state.selection = selection(1, 2);
        }

        FreminalGui::dispatch_menu_action(&mut win, KeyAction::Copy, &mut Vec::new());
        reply_tx.send("copied text".to_owned()).unwrap();
        poll_all_panes(&mut win.tabs, std::time::Instant::now());

        let pane = win.tabs.active_tab().active_pane().expect("active pane");
        assert!(!pane.view_state.selection.has_selection());
    }

    #[test]
    fn menu_copy_tags_the_request_with_the_panes_applied_reflow() {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        let (_pane_id, input_rx) = &panes[0][0];
        // The pane has applied one reflow; its snapshot is still at zero.
        let applied = freminal_terminal_emulator::ReflowGeneration::ZERO.next();
        {
            let pane = win
                .tabs
                .active_tab_mut()
                .active_pane_mut()
                .expect("active pane");
            pane.view_state.selection = selection(1, 2);
            pane.view_state.applied_reflow = applied;
        }

        FreminalGui::dispatch_menu_action(&mut win, KeyAction::Copy, &mut Vec::new());

        assert!(
            matches!(
                input_rx.try_recv(),
                Ok(InputEvent::ExtractSelection { reflow, .. }) if reflow == applied
            ),
            "the request carries the generation the selection is numbered in"
        );
    }

    /// The window's only pane, with its life state forced to `life`.
    fn set_active_pane_life(win: &mut PerWindowState, life: crate::gui::panes::PaneLife) {
        win.tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("active pane")
            .life = life;
    }

    #[test]
    fn paste_to_a_running_pane_is_sent() {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        let (_pane_id, input_rx) = &panes[0][0];

        FreminalGui::send_paste_to_active_pane(
            &mut win,
            "ls".to_owned(),
            &crate::gui::view_state::PasteAudience::everyone(),
        );

        assert!(matches!(
            input_rx.try_recv(),
            Ok(InputEvent::Key(bytes)) if bytes == b"ls"
        ));
        assert_eq!(
            win.follow_up,
            crate::gui::follow_up_frame::FollowUpFrame::NotNeeded,
            "a delivered paste owes no extra frame"
        );
    }

    #[test]
    fn paste_to_a_held_pane_closes_it_and_sends_nothing() {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        let (_pane_id, input_rx) = &panes[0][0];
        set_active_pane_life(&mut win, crate::gui::panes::PaneLife::Held);

        FreminalGui::send_paste_to_active_pane(
            &mut win,
            "ls".to_owned(),
            &crate::gui::view_state::PasteAudience::everyone(),
        );

        assert!(input_rx.try_recv().is_err(), "nothing reaches the PTY");
        let pane = win.tabs.active_tab().active_pane().expect("active pane");
        assert_eq!(pane.life, crate::gui::panes::PaneLife::CloseRequested);
        assert_eq!(
            win.follow_up,
            crate::gui::follow_up_frame::FollowUpFrame::Needed,
            "the frame that closes the pane is requested"
        );
    }

    #[test]
    fn a_bound_action_still_dispatches_on_a_held_pane() {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        let (_pane_id, input_rx) = &panes[0][0];
        set_active_pane_life(&mut win, crate::gui::panes::PaneLife::Held);
        win.tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("active pane")
            .view_state
            .selection = selection(1, 2);

        FreminalGui::dispatch_menu_action(&mut win, KeyAction::Copy, &mut Vec::new());

        let events: Vec<InputEvent> = input_rx.try_iter().collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, InputEvent::ExtractSelection { .. })),
            "copy still asks the PTY thread for the selection: {events:?}"
        );
        let pane = win.tabs.active_tab().active_pane().expect("active pane");
        assert_eq!(
            pane.life,
            crate::gui::panes::PaneLife::Held,
            "a bound action does not close the pane"
        );
    }
}

#[cfg(test)]
mod save_layout_tests {
    use freminal_common::config::Config;
    use freminal_common::keybindings::KeyAction;
    use freminal_windowing::WindowId;

    use crate::gui::follow_up_frame::FollowUpFrame;
    use crate::gui::test_support::{gui_with_layout_library, gui_with_windows};

    #[test]
    fn the_save_layout_action_asks_for_a_name_and_writes_nothing() {
        let (mut gui, _, dir) = gui_with_layout_library(&Config::default(), &[1]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");

        gui.apply_deferred_action(KeyAction::SaveLayout, &mut win, WindowId::for_test(1));

        assert_eq!(gui.pending_save_layout.as_deref(), Some(""));
        let files = std::fs::read_dir(dir.path()).expect("list").count();
        assert_eq!(files, 0, "nothing is saved before a name is given");
        assert_eq!(
            win.follow_up,
            FollowUpFrame::Needed,
            "the prompt appears without further input"
        );
    }

    #[test]
    fn the_save_layout_action_keeps_a_name_being_typed() {
        let (mut gui, _, _dir) = gui_with_layout_library(&Config::default(), &[1]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        gui.pending_save_layout = Some("half a na".to_owned());

        gui.apply_deferred_action(KeyAction::SaveLayout, &mut win, WindowId::for_test(1));

        assert_eq!(gui.pending_save_layout.as_deref(), Some("half a na"));
    }

    #[test]
    fn save_layout_writes_into_the_injected_library_and_rediscovers_it() {
        let (mut gui, _, dir) = gui_with_layout_library(&Config::default(), &[1]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        gui.save_layout_to_library("my work", &mut win);

        let saved = dir.path().join("my_work.toml");
        assert!(saved.is_file(), "the layout is saved in the library");
        let paths: Vec<_> = gui.discovered_layouts.iter().map(|l| &l.path).collect();
        assert_eq!(paths, [&saved]);
    }

    /// Under the session file's name the layout would replace the last session,
    /// and the next auto-save would replace the layout.
    #[test]
    fn save_layout_refuses_the_session_file_name() {
        for name in ["last session", "last_session", "Last Session"] {
            let (mut gui, _, dir) = gui_with_layout_library(&Config::default(), &[1]);
            let session = dir.path().join("last_session.toml");
            std::fs::write(&session, "the user's").expect("write the session");
            let mut win = gui
                .windows
                .remove(&WindowId::for_test(1))
                .expect("window 1 exists");
            gui.save_layout_to_library(name, &mut win);

            assert_eq!(std::fs::read_to_string(&session).unwrap(), "the user's");
            let files = std::fs::read_dir(dir.path()).expect("list").count();
            assert_eq!(files, 1, "nothing else is written");
            assert_eq!(gui.toasts.borrow().len(), 1, "an error toast explains why");
        }
    }

    #[test]
    fn save_layout_without_a_library_saves_nothing_and_says_so() {
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        gui.save_layout_to_library("mine", &mut win);

        assert!(gui.discovered_layouts.is_empty());
        assert_eq!(gui.toasts.borrow().len(), 1, "an error toast explains why");
    }
}

/// An action queued without a key (the menu queue) must do what its bound key
/// does in the active pane, including the actions only the input layer handles.
#[cfg(test)]
mod keyless_dispatch_tests {
    use std::collections::HashSet;
    use std::sync::Arc;
    use std::time::SystemTime;

    use crossbeam_channel::Receiver;
    use freminal_common::buffer_states::command_block::{
        CommandBlock, CommandBlockId, FinishVerdict,
    };
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_common::config::Config;
    use freminal_common::keybindings::KeyAction;
    use freminal_terminal_emulator::interface::TerminalEmulator;
    use freminal_terminal_emulator::io::InputEvent;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::WindowId;

    use crate::gui::FreminalGui;
    use crate::gui::panes::reflow_anchors::follow_reflow;
    use crate::gui::panes::{Pane, PaneIdGenerator};
    use crate::gui::terminal::input::dispatch_binding_action;
    use crate::gui::test_support::gui_with_windows;
    use crate::gui::window::PerWindowState;

    /// The actions only the input layer handles.
    const INPUT_LAYER_ACTIONS: [KeyAction; 12] = [
        KeyAction::ScrollPageUp,
        KeyAction::ScrollPageDown,
        KeyAction::ScrollToTop,
        KeyAction::ScrollToBottom,
        KeyAction::ScrollLineUp,
        KeyAction::ScrollLineDown,
        KeyAction::ClearScrollback,
        KeyAction::FoldPreviousCommand,
        KeyAction::FoldAll,
        KeyAction::UnfoldAll,
        KeyAction::CopyLastCommandOutput,
        KeyAction::CopyCommandOutputAtCursor,
    ];

    fn window() -> (PerWindowState, Receiver<InputEvent>) {
        let (mut gui, mut panes) = gui_with_windows(&Config::default(), &[1]);
        let win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        let (_, rx) = panes.remove(0).remove(0);
        (win, rx)
    }

    fn active_pane(win: &mut PerWindowState) -> &mut Pane {
        win.tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("the active tab has an active pane")
    }

    /// A 40x10 terminal holding 100 lines.
    fn emulator() -> TerminalEmulator {
        let (mut emu, _pty_rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(40, 10, 8, 16);
        for n in 0..100 {
            emu.handle_incoming_data(
                format!("L{n:03}abcdefghijklmnopqrstuvwxyz012345\r\n").as_bytes(),
            );
        }
        emu
    }

    /// `snap` with one finished command block over its last ten rows, the
    /// cursor's row included, and the view scrolled back by `scroll_offset`.
    fn with_block(mut snap: TerminalSnapshot, scroll_offset: usize) -> TerminalSnapshot {
        let row = |index: usize| -> RowNumber { snap.row_number_at(index) };
        let first = snap.total_rows - 10;
        let block = CommandBlock {
            id: CommandBlockId::next(),
            key: MarkerKey::freminal("t"),
            prompt_start_row: row(first),
            command_start_row: Some(row(first)),
            output_start_row: Some(row(first + 1)),
            end_row: Some(row(snap.total_rows - 1)),
            exit_code: Some(0),
            cwd: None,
            started_at: SystemTime::UNIX_EPOCH,
            executed_at: Some(SystemTime::UNIX_EPOCH),
            finished_at: Some(SystemTime::UNIX_EPOCH),
            verdict: FinishVerdict::FromExitCode,
        };
        snap.command_blocks = Arc::from(vec![block]);
        snap.scroll_offset = scroll_offset;
        snap
    }

    /// What an action left behind: the events sent (with their contents), the
    /// scroll offset, the folded blocks, and whether a copy is in flight.
    type Effect = (Vec<String>, usize, HashSet<CommandBlockId>, bool);

    /// The active pane's [`Effect`], leaving its view as new for the next one.
    fn effect(win: &mut PerWindowState, rx: &Receiver<InputEvent>) -> Effect {
        let view = std::mem::take(&mut active_pane(win).view_state);
        (
            rx.try_iter().map(|event| format!("{event:?}")).collect(),
            view.scroll_offset,
            view.folded_blocks,
            view.copy_request.is_in_flight(),
        )
    }

    /// Bring the active pane's view up to `snap`, as the pane loop does before
    /// any key is handled.
    fn follow(win: &mut PerWindowState, snap: &TerminalSnapshot) {
        let pane = active_pane(win);
        follow_reflow(&mut pane.view_state, snap, &pane.input_tx);
        pane.view_state.scroll_offset = snap.scroll_offset;
    }

    #[test]
    fn an_input_layer_action_does_the_same_queued_as_from_its_key() {
        let snap = Arc::new(with_block(emulator().build_snapshot(), 5));
        let (mut win, rx) = window();
        active_pane(&mut win).arc_swap.store(Arc::clone(&snap));

        // Following the snapshot alone; anything beyond it is the action's.
        follow(&mut win, &snap);
        let untouched = effect(&mut win, &rx);

        for action in INPUT_LAYER_ACTIONS {
            FreminalGui::dispatch_menu_action(&mut win, action, &mut Vec::new());
            let queued = effect(&mut win, &rx);

            follow(&mut win, &snap);
            let pane = active_pane(&mut win);
            dispatch_binding_action(
                action,
                &mut pane.view_state,
                &pane.input_tx,
                &snap,
                pane.life,
                &mut Vec::new(),
            );
            let bound = effect(&mut win, &rx);

            assert_eq!(queued, bound, "{action:?}");
            assert_ne!(queued, untouched, "{action:?} did nothing");
        }
    }

    #[test]
    fn a_queued_scroll_starts_from_the_snapshot_not_from_a_stale_offset() {
        let snap = Arc::new(with_block(emulator().build_snapshot(), 5));
        let (mut win, _rx) = window();
        let pane = active_pane(&mut win);
        pane.arc_swap.store(Arc::clone(&snap));
        pane.view_state.scroll_offset = 40;

        FreminalGui::dispatch_menu_action(&mut win, KeyAction::ScrollLineUp, &mut Vec::new());

        assert_eq!(active_pane(&mut win).view_state.scroll_offset, 6);
    }

    #[test]
    fn a_queued_output_copy_names_rows_in_the_generation_it_is_sent_with() {
        let mut emu = emulator();
        let before = emu.build_snapshot();
        emu.handle_resize_event(20, 10, 8, 16);
        let after = with_block(emu.build_snapshot(), 0);
        assert_ne!(
            before.reflow_latest, after.reflow_latest,
            "fixture: the resize reflowed"
        );
        let block = after.command_blocks[0].clone();

        // The view has not followed the reflow the newest snapshot carries.
        let (mut win, rx) = window();
        let pane = active_pane(&mut win);
        pane.view_state.applied_reflow = before.reflow_latest;
        pane.arc_swap.store(Arc::new(after.clone()));

        FreminalGui::dispatch_menu_action(
            &mut win,
            KeyAction::CopyLastCommandOutput,
            &mut Vec::new(),
        );

        let sent: Vec<InputEvent> = rx.try_iter().collect();
        assert!(
            matches!(
                sent.as_slice(),
                [
                    InputEvent::ReflowApplied(applied),
                    InputEvent::ExtractSelection { start_row, end_row, reflow, .. },
                ] if *applied == after.reflow_latest
                    && *reflow == after.reflow_latest
                    && Some(*start_row) == block.output_start_row
                    && Some(*end_row) == block.end_row
            ),
            "unexpected events {sent:?}"
        );
    }

    #[test]
    fn an_input_layer_action_with_no_active_pane_does_nothing() {
        let (mut win, rx) = window();
        win.tabs.active_tab_mut().active_pane = PaneIdGenerator::new(100).next_id();
        for action in INPUT_LAYER_ACTIONS {
            let mut deferred = Vec::new();
            FreminalGui::dispatch_menu_action(&mut win, action, &mut deferred);
            assert!(rx.try_recv().is_err(), "{action:?}");
            assert_eq!(deferred, Vec::new(), "{action:?}");
        }
    }

    /// Every action reaches the input layer, is applied directly, or is
    /// handed to the deferred pipeline; none is dropped on the way.
    #[test]
    fn every_other_action_is_applied_directly_or_deferred_as_itself() {
        let (mut win, _rx) = window();
        for &action in KeyAction::ALL {
            if INPUT_LAYER_ACTIONS.contains(&action) {
                continue;
            }
            let mut deferred = Vec::new();
            FreminalGui::dispatch_menu_action(&mut win, action, &mut deferred);
            let applied_directly = matches!(
                action,
                KeyAction::Copy | KeyAction::SelectAll | KeyAction::ResetTerminal
            );
            let expected = if applied_directly {
                vec![]
            } else {
                vec![action]
            };
            assert_eq!(deferred, expected, "{action:?}");
        }
    }
}

#[cfg(test)]
mod pane_move_tests {
    use freminal_common::config::Config;
    use freminal_common::geometry::{Rect, point};
    use freminal_common::keybindings::KeyAction;
    use freminal_windowing::WindowId;

    use crate::gui::FreminalGui;
    use crate::gui::follow_up_frame::FollowUpFrame;
    use crate::gui::panes::{PaneId, PaneIdGenerator, SplitDirection};
    use crate::gui::test_support::{gui_with_windows, pane_with_input_rx};
    use crate::gui::window::PerWindowState;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;

    const MOVES: [KeyAction; 5] = [
        KeyAction::MovePaneLeft,
        KeyAction::MovePaneDown,
        KeyAction::MovePaneUp,
        KeyAction::MovePaneRight,
        KeyAction::StackPaneWithNeighbor,
    ];

    /// A window whose one tab holds three panes in a line along `direction`,
    /// the middle one active, and the three ids in order.
    fn line(direction: SplitDirection) -> (FreminalGui, PerWindowState, [PaneId; 3]) {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        let first = win.tabs.active_tab().active_pane;
        let mut ids = PaneIdGenerator::new(100);
        let (second, third) = (ids.next_id(), ids.next_id());
        for (target, new) in [(first, second), (second, third)] {
            let (pane, _rx) = pane_with_input_rx(new, TerminalSnapshot::empty());
            win.tabs
                .active_tab_mut()
                .pane_tree
                .split_with_id(target, direction, pane)
                .expect("the split succeeds");
        }
        win.tabs.active_tab_mut().active_pane = second;
        (gui, win, [first, second, third])
    }

    fn layout(win: &PerWindowState) -> Vec<(PaneId, Rect)> {
        let rect = Rect::from_min_max(point(0.0, 0.0), point(800.0, 800.0));
        win.tabs
            .active_tab()
            .pane_tree
            .layout(rect)
            .expect("the tree is not empty")
    }

    fn order(win: &PerWindowState) -> Vec<PaneId> {
        layout(win).into_iter().map(|(id, _)| id).collect()
    }

    fn apply(gui: &mut FreminalGui, win: &mut PerWindowState, action: KeyAction) {
        gui.apply_deferred_action(action, win, WindowId::for_test(1));
    }

    #[test]
    fn each_move_takes_the_active_pane_its_own_way() {
        for (direction, action, expected) in [
            (
                SplitDirection::Horizontal,
                KeyAction::MovePaneLeft,
                [1, 0, 2],
            ),
            (
                SplitDirection::Horizontal,
                KeyAction::MovePaneRight,
                [0, 2, 1],
            ),
            (SplitDirection::Vertical, KeyAction::MovePaneUp, [1, 0, 2]),
            (SplitDirection::Vertical, KeyAction::MovePaneDown, [0, 2, 1]),
        ] {
            let (mut gui, mut win, ids) = line(direction);
            apply(&mut gui, &mut win, action);
            assert_eq!(order(&win), expected.map(|i| ids[i]), "{action:?}");
            let line_kept = layout(&win).windows(2).all(|pair| match direction {
                SplitDirection::Horizontal => pair[0].1.min.y.total_cmp(&pair[1].1.min.y).is_eq(),
                SplitDirection::Vertical => pair[0].1.min.x.total_cmp(&pair[1].1.min.x).is_eq(),
            });
            assert!(line_kept, "{action:?} only swaps");
            assert_eq!(win.tabs.active_tab().active_pane, ids[1], "{action:?}");
            assert_eq!(win.follow_up, FollowUpFrame::Needed, "{action:?}");
        }
    }

    #[test]
    fn stacking_puts_the_active_pane_above_the_next_one() {
        let (mut gui, mut win, ids) = line(SplitDirection::Horizontal);
        apply(&mut gui, &mut win, KeyAction::StackPaneWithNeighbor);
        assert_eq!(order(&win), ids);
        let after = layout(&win);
        let (active, next) = (after[1].1, after[2].1);
        assert!(active.min.x.total_cmp(&next.min.x).is_eq(), "{after:?}");
        assert!(active.max.y <= next.min.y, "{after:?}");
        assert_eq!(win.tabs.active_tab().active_pane, ids[1]);
        assert_eq!(win.follow_up, FollowUpFrame::Needed);
    }

    #[test]
    fn a_zoomed_pane_is_not_moved() {
        for action in MOVES {
            let (mut gui, mut win, ids) = line(SplitDirection::Horizontal);
            win.tabs.active_tab_mut().zoomed_pane = Some(ids[1]);
            let before = layout(&win);
            apply(&mut gui, &mut win, action);
            assert_eq!(layout(&win), before, "{action:?}");
            assert_eq!(win.tabs.active_tab().active_pane, ids[1]);
            assert_eq!(win.tabs.active_tab().zoomed_pane, Some(ids[1]));
        }
    }

    #[test]
    fn a_lone_pane_is_not_moved() {
        for action in MOVES {
            let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
            let mut win = gui
                .windows
                .remove(&WindowId::for_test(1))
                .expect("window 1 exists");
            let active = win.tabs.active_tab().active_pane;
            let before = layout(&win);
            apply(&mut gui, &mut win, action);
            assert_eq!(layout(&win), before, "{action:?}");
            assert_eq!(win.tabs.active_tab().active_pane, active);
            assert_eq!(win.tabs.active_tab().zoomed_pane, None);
        }
    }

    #[test]
    fn a_move_leaves_broadcast_and_zoom_as_they_were() {
        for action in MOVES {
            let (mut gui, mut win, _ids) = line(SplitDirection::Horizontal);
            assert!(win.tabs.active_tab_mut().toggle_broadcast());
            apply(&mut gui, &mut win, action);
            assert!(win.tabs.active_tab().broadcast_input, "{action:?}");
            assert_eq!(win.tabs.active_tab().zoomed_pane, None, "{action:?}");
        }
    }

    #[test]
    fn the_menu_route_defers_every_move() {
        let (_gui, mut win, _ids) = line(SplitDirection::Horizontal);
        let before = layout(&win);
        let mut deferred = Vec::new();
        for action in MOVES {
            FreminalGui::dispatch_menu_action(&mut win, action, &mut deferred);
        }
        assert_eq!(deferred, MOVES);
        assert_eq!(layout(&win), before);
    }
}

#[cfg(test)]
mod pane_zoom_tests {
    use crossbeam_channel::Receiver;
    use freminal_common::config::Config;
    use freminal_common::keybindings::KeyAction;
    use freminal_terminal_emulator::io::InputEvent;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::WindowId;

    use super::follow_up_tests::exit_program;
    use crate::gui::FreminalGui;
    use crate::gui::panes::{PaneId, PaneIdGenerator, SplitDirection};
    use crate::gui::test_support::{gui_with_windows, pane_with_input_rx};
    use crate::gui::window::PerWindowState;

    /// The grid and cell size every pane is recorded as last told.
    const SENT_GRID: (usize, usize) = (80, 24);
    const SENT_CELL: (usize, usize) = (8, 16);

    /// A window whose one tab holds `COUNT` panes side by side, the first
    /// active, with each pane's id and input receiver in order.
    fn zoom_window<const COUNT: usize>() -> (
        FreminalGui,
        PerWindowState,
        [PaneId; COUNT],
        Vec<Receiver<InputEvent>>,
    ) {
        let (mut gui, mut panes) = gui_with_windows(&Config::default(), &[1]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        let (first, first_rx) = panes.remove(0).remove(0);
        let mut generator = PaneIdGenerator::new(100);
        let mut ids = [first; COUNT];
        let mut receivers = vec![first_rx];
        for index in 1..COUNT {
            ids[index] = generator.next_id();
            let (pane, rx) = pane_with_input_rx(ids[index], TerminalSnapshot::empty());
            win.tabs
                .active_tab_mut()
                .pane_tree
                .split_with_id(ids[index - 1], SplitDirection::Horizontal, pane)
                .expect("the split succeeds");
            receivers.push(rx);
        }
        let tab = win.tabs.active_tab_mut();
        tab.active_pane = first;
        for pane in tab.pane_tree.iter_panes_mut().expect("a tree") {
            pane.view_state.record_sent_size(SENT_GRID, SENT_CELL);
        }
        (gui, win, ids, receivers)
    }

    fn zoom_key(gui: &mut FreminalGui, win: &mut PerWindowState) {
        gui.apply_deferred_action(KeyAction::ZoomPane, win, WindowId::for_test(1));
    }

    /// Close `pane` as the menu, the key and a confirmed prompt do.
    fn close(win: &mut PerWindowState, pane: PaneId) {
        egui::Context::default()
            .run_ui(egui::RawInput::default(), |ui| {
                FreminalGui::close_pane(ui, win, pane);
            })
            .drop_without_applying_deltas();
    }

    #[test]
    fn the_zoom_key_leaves_a_lone_pane_unzoomed() {
        let (mut gui, mut win, [_only], _receivers) = zoom_window::<1>();

        zoom_key(&mut gui, &mut win);

        assert_eq!(win.tabs.active_tab().zoomed_pane, None);
    }

    #[test]
    fn the_zoom_key_marks_no_size_as_unsent_and_sends_nothing() {
        let (mut gui, mut win, [first, _second], receivers) = zoom_window::<2>();

        for expected in [Some(first), None] {
            zoom_key(&mut gui, &mut win);

            let tab = win.tabs.active_tab();
            assert_eq!(tab.zoomed_pane, expected);
            let sent: Vec<(usize, usize)> = tab
                .pane_tree
                .iter_panes()
                .expect("a tree")
                .iter()
                .map(|pane| pane.view_state.last_sent_size)
                .collect();
            assert_eq!(sent, vec![(80, 24), (80, 24)]);
            for rx in &receivers {
                assert!(rx.try_recv().is_err(), "the next frame sends sizes");
            }
        }
    }

    #[test]
    fn closing_the_only_other_pane_ends_the_zoom() {
        let (mut gui, mut win, [first, second], _receivers) = zoom_window::<2>();
        zoom_key(&mut gui, &mut win);
        assert_eq!(win.tabs.active_tab().zoomed_pane, Some(first), "setup");

        close(&mut win, second);

        assert_eq!(win.tabs.active_tab().zoomed_pane, None);
    }

    #[test]
    fn the_only_other_pane_exiting_ends_the_zoom() {
        let (mut gui, mut win, [first, second], _receivers) = zoom_window::<2>();
        zoom_key(&mut gui, &mut win);
        assert_eq!(win.tabs.active_tab().zoomed_pane, Some(first), "setup");

        exit_program(&mut win, second);

        assert_eq!(win.tabs.active_tab().zoomed_pane, None);
    }

    #[test]
    fn closing_an_unzoomed_pane_of_three_keeps_the_zoom() {
        let (mut gui, mut win, [first, second, _third], _receivers) = zoom_window::<3>();
        zoom_key(&mut gui, &mut win);

        close(&mut win, second);

        assert_eq!(win.tabs.active_tab().zoomed_pane, Some(first));
    }

    #[test]
    fn an_unzoomed_pane_of_three_exiting_keeps_the_zoom() {
        let (mut gui, mut win, [first, second, _third], _receivers) = zoom_window::<3>();
        zoom_key(&mut gui, &mut win);

        exit_program(&mut win, second);

        assert_eq!(win.tabs.active_tab().zoomed_pane, Some(first));
    }

    #[test]
    fn closing_the_zoomed_pane_of_three_ends_the_zoom() {
        let (mut gui, mut win, [first, _second, _third], _receivers) = zoom_window::<3>();
        zoom_key(&mut gui, &mut win);

        close(&mut win, first);

        assert_eq!(win.tabs.active_tab().zoomed_pane, None);
    }

    #[test]
    fn the_zoomed_pane_of_three_exiting_ends_the_zoom() {
        let (mut gui, mut win, [first, _second, _third], _receivers) = zoom_window::<3>();
        zoom_key(&mut gui, &mut win);

        exit_program(&mut win, first);

        assert_eq!(win.tabs.active_tab().zoomed_pane, None);
    }
}
