// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Whether an action would do anything useful if it were invoked now.
//!
//! Menus ask this to grey out an entry, and anything else that offers actions
//! by name can ask it too, so the condition is written once. It describes what
//! invoking the action does, never which entries a menu chooses to offer: a
//! menu with a stricter rule of its own states that rule separately, as
//! [`ClosePaneMenuEntry`] does.

use freminal_common::config::FreminalToastCategory;
use freminal_common::keybindings::KeyAction;

use super::FreminalGui;
use super::app_impl::TabBarVisibility;
use super::panes::PaneLife;
use super::terminal::input::pane_action_applicability;
use super::window::PerWindowState;
use super::window_overlay::pane_overlay_open;

/// Whether invoking an action now would do something useful.
///
/// Give a new action [`Self::DoesNothing`] when it would be inert and silent
/// and the state is knowable here. Otherwise it is available: because it acts
/// ([`Self::Applies`]), because it says why it does not
/// ([`Self::OnlyExplains`]), or because the state cannot be determined here
/// ([`Self::Applies`] too: Copy of a selection of blank text, Paste with an
/// empty clipboard).
///
/// [`Self::DoesNothing`] means no useful effect, not no effect at all. With a
/// single tab, Next Tab and Previous Tab stay on that tab, but their keys still
/// settle on it as after any switch, which clears its bell. In the other
/// direction, [`Self::Applies`] may still turn out to change nothing (moving
/// focus left from the leftmost pane).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActionApplicability {
    /// Invoking the action can have a useful effect.
    Applies,
    /// Invoking the action changes nothing, but shows a message that says
    /// why. Something that offers actions by name lists it as available; the
    /// menus, which explain in their own way, grey it out.
    OnlyExplains,
    /// Invoking the action has no useful effect.
    DoesNothing,
}

impl ActionApplicability {
    /// [`Self::Applies`] when `condition`, what the action needs, holds.
    pub(super) const fn when(condition: bool) -> Self {
        if condition {
            Self::Applies
        } else {
            Self::DoesNothing
        }
    }
}

/// Declare the actions decided from the active pane's state, as an enum of
/// their own whose variants carry the [`KeyAction`]s' names.
macro_rules! pane_decided_actions {
    ($(#[$doc:meta])* $visibility:vis enum $name:ident { $($action:ident,)+ }) => {
        $(#[$doc])*
        $visibility enum $name {
            $($action,)+
        }

        impl $name {
            /// Every action decided from the pane.
            #[cfg(test)]
            $visibility const ALL: &[Self] = &[$(Self::$action),+];

            /// The action itself.
            #[cfg(test)]
            $visibility const fn action(self) -> KeyAction {
                match self {
                    $(Self::$action => KeyAction::$action,)+
                }
            }
        }
    };
}

pane_decided_actions! {
    /// An action whose applicability is read from the active pane.
    ///
    /// [`FreminalGui::action_applicability`] can only ask the pane about one of
    /// these, and [`pane_action_applicability`] matches them all, so an action
    /// cannot be sent to the pane without the pane having an answer for it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum PaneDecidedAction {
        Copy,
        SearchNext,
        SearchPrev,
        ScrollPageUp,
        ScrollPageDown,
        ScrollLineUp,
        ScrollLineDown,
        ScrollToTop,
        ScrollToBottom,
        ResetTerminal,
        FoldPreviousCommand,
        FoldAll,
        UnfoldAll,
        PrevCommand,
        NextCommand,
        CopyLastCommandOutput,
        CopyCommandOutputAtCursor,
    }
}

/// Ask the active pane of `win` whether `decided` applies. Without an active
/// pane there is nothing for it to act on.
fn in_active_pane(win: &PerWindowState, decided: PaneDecidedAction) -> ActionApplicability {
    win.tabs
        .active_tab()
        .active_pane()
        .map_or(ActionApplicability::DoesNothing, |pane| {
            // Whatever runs the action first takes the snapshot's scroll
            // offset, so that is where a scroll starts.
            let snap = pane.arc_swap.load();
            pane_action_applicability(
                decided,
                &pane.view_state,
                snap.scroll_offset,
                &snap,
                pane.life,
            )
        })
}

/// Whether the Pane menu offers its "Close Pane" entry.
///
/// This is deliberately not [`ActionApplicability`]. Closing a tab's only pane
/// closes the tab, and the window with its last tab, so the action always
/// applies and its key must keep doing that. The menu is stricter: an entry
/// that names a pane should not take the whole tab with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClosePaneMenuEntry {
    /// Another pane stays behind, so only the pane closes.
    Offered,
    /// The tab's only pane: the entry is greyed out.
    WouldCloseTab,
}

impl ClosePaneMenuEntry {
    /// The entry for the active tab of `win`.
    pub(super) fn of(win: &PerWindowState) -> Self {
        if active_tab_pane_count(win) > 1 {
            Self::Offered
        } else {
            Self::WouldCloseTab
        }
    }
}

/// How many panes the active tab has. A tree that cannot be read counts as one
/// pane, so nothing that needs a second pane is offered.
fn active_tab_pane_count(win: &PerWindowState) -> usize {
    win.tabs.active_tab().pane_tree.pane_count().unwrap_or(1)
}

impl FreminalGui {
    /// Whether invoking `action` in `win` now would do something useful.
    ///
    /// The match names every action, so a new one has to say when it applies.
    // As long as there are actions: splitting the match would need a catch-all
    // arm, and a new action could then go without an answer unnoticed. An arm
    // that needs more than a condition belongs in a function of its own.
    #[allow(clippy::too_many_lines)]
    pub(super) fn action_applicability(
        &self,
        action: KeyAction,
        win: &PerWindowState,
    ) -> ActionApplicability {
        let tabs = &win.tabs;
        match action {
            KeyAction::CloseTab
            | KeyAction::NextTab
            | KeyAction::PrevTab
            | KeyAction::MoveTabLeft
            | KeyAction::MoveTabRight => ActionApplicability::when(tabs.tab_count() > 1),
            KeyAction::SwitchToTab1 => ActionApplicability::when(tabs.tab_count() >= 1),
            KeyAction::SwitchToTab2 => ActionApplicability::when(tabs.tab_count() >= 2),
            KeyAction::SwitchToTab3 => ActionApplicability::when(tabs.tab_count() >= 3),
            KeyAction::SwitchToTab4 => ActionApplicability::when(tabs.tab_count() >= 4),
            KeyAction::SwitchToTab5 => ActionApplicability::when(tabs.tab_count() >= 5),
            KeyAction::SwitchToTab6 => ActionApplicability::when(tabs.tab_count() >= 6),
            KeyAction::SwitchToTab7 => ActionApplicability::when(tabs.tab_count() >= 7),
            KeyAction::SwitchToTab8 => ActionApplicability::when(tabs.tab_count() >= 8),
            KeyAction::SwitchToTab9 => ActionApplicability::when(tabs.tab_count() >= 9),
            KeyAction::RemoveTabFromGroup => {
                ActionApplicability::when(tabs.active_tab().group().is_some())
            }
            // Collapsing hides the group's tabs, so another tab has to be
            // there to show instead.
            KeyAction::ToggleTabGroupCollapsed => ActionApplicability::when(
                tabs.active_tab()
                    .group()
                    .is_some_and(|group| tabs.tab_to_show_instead_of_group(group).is_ok()),
            ),
            // These act on the panes as laid out side by side, which a zoomed
            // pane hides.
            KeyAction::FocusPaneLeft
            | KeyAction::FocusPaneDown
            | KeyAction::FocusPaneUp
            | KeyAction::FocusPaneRight
            | KeyAction::MovePaneLeft
            | KeyAction::MovePaneDown
            | KeyAction::MovePaneUp
            | KeyAction::MovePaneRight
            | KeyAction::StackPaneWithNeighbor => ActionApplicability::when(
                active_tab_pane_count(win) > 1 && tabs.active_tab().zoomed_pane.is_none(),
            ),
            KeyAction::ZoomPane
            | KeyAction::ResizePaneLeft
            | KeyAction::ResizePaneDown
            | KeyAction::ResizePaneUp
            | KeyAction::ResizePaneRight => {
                ActionApplicability::when(active_tab_pane_count(win) > 1)
            }
            // With no file read at startup there is nothing to read again.
            KeyAction::ReloadConfig => self.reload_applicability(),
            // It answers a close prompt, so it needs a prompt.
            KeyAction::ForceClose => ActionApplicability::when(win.consent.is_open()),
            KeyAction::Copy => in_active_pane(win, PaneDecidedAction::Copy),
            KeyAction::SearchNext => in_active_pane(win, PaneDecidedAction::SearchNext),
            KeyAction::SearchPrev => in_active_pane(win, PaneDecidedAction::SearchPrev),
            KeyAction::ScrollPageUp => in_active_pane(win, PaneDecidedAction::ScrollPageUp),
            KeyAction::ScrollPageDown => in_active_pane(win, PaneDecidedAction::ScrollPageDown),
            KeyAction::ScrollLineUp => in_active_pane(win, PaneDecidedAction::ScrollLineUp),
            KeyAction::ScrollLineDown => in_active_pane(win, PaneDecidedAction::ScrollLineDown),
            KeyAction::ScrollToTop => in_active_pane(win, PaneDecidedAction::ScrollToTop),
            KeyAction::ScrollToBottom => in_active_pane(win, PaneDecidedAction::ScrollToBottom),
            KeyAction::ResetTerminal => self.reset_applicability(win),
            KeyAction::FoldPreviousCommand => {
                in_active_pane(win, PaneDecidedAction::FoldPreviousCommand)
            }
            KeyAction::FoldAll => in_active_pane(win, PaneDecidedAction::FoldAll),
            KeyAction::UnfoldAll => in_active_pane(win, PaneDecidedAction::UnfoldAll),
            KeyAction::PrevCommand => in_active_pane(win, PaneDecidedAction::PrevCommand),
            KeyAction::NextCommand => in_active_pane(win, PaneDecidedAction::NextCommand),
            // The inline editor is in the tab bar.
            KeyAction::RenameTab => {
                ActionApplicability::when(self.tab_bar_visibility(win) == TabBarVisibility::Shown)
            }
            // The palette yields to the focused pane's search bar and history
            // list, so it would not be seen.
            KeyAction::OpenCommandPalette => ActionApplicability::when(!pane_overlay_open(win)),
            KeyAction::CopyLastCommandOutput => {
                in_active_pane(win, PaneDecidedAction::CopyLastCommandOutput)
            }
            KeyAction::CopyCommandOutputAtCursor => {
                in_active_pane(win, PaneDecidedAction::CopyCommandOutputAtCursor)
            }
            // They change the focused pane, so they need one.
            KeyAction::SwitchPreset | KeyAction::ToggleLigatures | KeyAction::EnterHintsMode => {
                ActionApplicability::when(tabs.active_tab().active_pane().is_some())
            }
            KeyAction::NewTab
            | KeyAction::NewTabWithPreset
            | KeyAction::AddTabToNewGroup
            | KeyAction::Paste
            | KeyAction::PasteUnsafe
            | KeyAction::SelectAll
            | KeyAction::OpenSearch
            | KeyAction::ZoomIn
            | KeyAction::ZoomOut
            | KeyAction::ZoomReset
            | KeyAction::ToggleMenuBar
            | KeyAction::OpenSettings
            | KeyAction::NewWindow
            | KeyAction::QuitAll
            | KeyAction::ClearScrollback
            | KeyAction::ToggleRecording
            | KeyAction::ShowCommandHistory
            | KeyAction::SplitVertical
            | KeyAction::SplitHorizontal
            | KeyAction::ClosePane
            | KeyAction::ToggleBroadcastInput
            | KeyAction::LoadLayout
            | KeyAction::SaveLayout => ActionApplicability::Applies,
        }
    }

    /// With no config file there is nothing to read again, and reloading
    /// says so.
    fn reload_applicability(&self) -> ActionApplicability {
        if self.config_layers().is_empty() {
            ActionApplicability::OnlyExplains
        } else {
            ActionApplicability::Applies
        }
    }

    /// Reset Terminal is refused in a pane whose program has ended, with a
    /// toast saying so where the config asks for one.
    fn reset_applicability(&self, win: &PerWindowState) -> ActionApplicability {
        let answer = in_active_pane(win, PaneDecidedAction::ResetTerminal);
        let held = win
            .tabs
            .active_tab()
            .active_pane()
            .is_some_and(|pane| pane.life == PaneLife::Held);
        let toasts = self
            .config
            .notifications
            .routing_for_category(FreminalToastCategory::HeldPaneReset)
            .wants_toast();
        if answer == ActionApplicability::DoesNothing && held && toasts {
            ActionApplicability::OnlyExplains
        } else {
            answer
        }
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::config::Config;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::WindowId;

    use super::ActionApplicability::{Applies, DoesNothing, OnlyExplains};
    use super::*;
    use crate::gui::panes::{PaneIdGenerator, SplitDirection};
    use crate::gui::test_support::{gui_with_windows, pane_with_input_rx};
    use crate::gui::window_overlay::PaneSurface;
    use freminal_common::config::FreminalToastRouting;

    fn app(tabs: u64) -> (FreminalGui, PerWindowState) {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[tabs]);
        gui.config_layers.clear();
        let win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        (gui, win)
    }

    /// Split the active tab in two.
    fn split(win: &mut PerWindowState) {
        let id = PaneIdGenerator::new(100).next_id();
        let (pane, _rx) = pane_with_input_rx(id, TerminalSnapshot::empty());
        let tab = win.tabs.active_tab_mut();
        tab.pane_tree
            .split_with_id(tab.active_pane, SplitDirection::Horizontal, pane)
            .expect("the split succeeds");
    }

    fn group_active_tab(win: &mut PerWindowState) {
        win.tabs
            .create_group_from_tab(win.tabs.active_index())
            .expect("the active tab can start a group");
    }

    #[track_caller]
    fn assert_all(
        gui: &FreminalGui,
        win: &PerWindowState,
        actions: &[KeyAction],
        expected: ActionApplicability,
    ) {
        for &action in actions {
            assert_eq!(
                gui.action_applicability(action, win),
                expected,
                "{action:?}"
            );
        }
    }

    #[test]
    fn tab_actions_need_the_tabs_they_act_on() {
        let between = [
            KeyAction::CloseTab,
            KeyAction::NextTab,
            KeyAction::PrevTab,
            KeyAction::MoveTabLeft,
            KeyAction::MoveTabRight,
            KeyAction::SwitchToTab2,
        ];
        let (gui, win) = app(1);
        assert_all(&gui, &win, &between, DoesNothing);
        assert_all(&gui, &win, &[KeyAction::SwitchToTab1], Applies);
        let (gui, win) = app(2);
        assert_all(&gui, &win, &between, Applies);
        assert_all(
            &gui,
            &win,
            &[KeyAction::SwitchToTab3, KeyAction::SwitchToTab9],
            DoesNothing,
        );
    }

    #[test]
    fn group_actions_need_a_group_and_collapsing_a_tab_outside_it() {
        let both = [
            KeyAction::RemoveTabFromGroup,
            KeyAction::ToggleTabGroupCollapsed,
        ];
        let (gui, mut win) = app(2);
        assert_all(&gui, &win, &both, DoesNothing);
        group_active_tab(&mut win);
        assert_all(&gui, &win, &both, Applies);

        let (gui, mut win) = app(1);
        group_active_tab(&mut win);
        assert_all(&gui, &win, &[KeyAction::RemoveTabFromGroup], Applies);
        assert_all(
            &gui,
            &win,
            &[KeyAction::ToggleTabGroupCollapsed],
            DoesNothing,
        );
    }

    #[test]
    fn pane_layout_actions_need_a_second_pane() {
        let actions = [
            KeyAction::ZoomPane,
            KeyAction::FocusPaneLeft,
            KeyAction::FocusPaneDown,
            KeyAction::FocusPaneUp,
            KeyAction::FocusPaneRight,
            KeyAction::ResizePaneLeft,
            KeyAction::ResizePaneDown,
            KeyAction::ResizePaneUp,
            KeyAction::ResizePaneRight,
        ];
        let (gui, mut win) = app(1);
        assert_all(&gui, &win, &actions, DoesNothing);
        split(&mut win);
        assert_all(&gui, &win, &actions, Applies);
    }

    #[test]
    fn a_zoomed_pane_cannot_be_moved_or_left_but_can_be_unzoomed_and_resized() {
        let needs_the_layout_shown = [
            KeyAction::FocusPaneLeft,
            KeyAction::FocusPaneDown,
            KeyAction::FocusPaneUp,
            KeyAction::FocusPaneRight,
            KeyAction::MovePaneLeft,
            KeyAction::MovePaneDown,
            KeyAction::MovePaneUp,
            KeyAction::MovePaneRight,
            KeyAction::StackPaneWithNeighbor,
        ];
        let works_zoomed = [
            KeyAction::ZoomPane,
            KeyAction::ResizePaneLeft,
            KeyAction::ResizePaneDown,
            KeyAction::ResizePaneUp,
            KeyAction::ResizePaneRight,
        ];
        let (gui, mut win) = app(1);
        assert_all(&gui, &win, &needs_the_layout_shown, DoesNothing);
        split(&mut win);
        assert_all(&gui, &win, &needs_the_layout_shown, Applies);
        let tab = win.tabs.active_tab_mut();
        tab.zoomed_pane = Some(tab.active_pane);
        assert_all(&gui, &win, &needs_the_layout_shown, DoesNothing);
        assert_all(&gui, &win, &works_zoomed, Applies);
    }

    #[test]
    fn closing_the_only_pane_applies_but_the_menu_does_not_offer_it() {
        let (gui, mut win) = app(1);
        assert_all(&gui, &win, &[KeyAction::ClosePane], Applies);
        assert_eq!(
            ClosePaneMenuEntry::of(&win),
            ClosePaneMenuEntry::WouldCloseTab
        );
        split(&mut win);
        assert_all(&gui, &win, &[KeyAction::ClosePane], Applies);
        assert_eq!(ClosePaneMenuEntry::of(&win), ClosePaneMenuEntry::Offered);
    }

    #[test]
    fn reload_needs_a_config_file_and_force_close_a_prompt() {
        let actions = [KeyAction::ReloadConfig, KeyAction::ForceClose];
        let (mut gui, mut win) = app(1);
        assert_all(&gui, &win, &[KeyAction::ReloadConfig], OnlyExplains);
        assert_all(&gui, &win, &[KeyAction::ForceClose], DoesNothing);
        gui.config_layers = vec![std::path::PathBuf::from("/tmp/freminal-layered.toml")];
        win.consent.open_close(crate::gui::consent::ClosePrompt {
            scope: crate::gui::close_guard::CloseScope::Pane(crate::gui::panes::PaneId::first()),
            running: Vec::new(),
        });
        assert_all(&gui, &win, &actions, Applies);
    }

    #[test]
    fn a_pane_action_reads_the_active_pane_and_needs_one() {
        let (gui, mut win) = app(1);
        assert_all(&gui, &win, &[KeyAction::ResetTerminal], Applies);
        assert_all(&gui, &win, &[KeyAction::EnterHintsMode], Applies);
        win.tabs.active_tab_mut().active_pane = PaneIdGenerator::new(100).next_id();
        assert_all(&gui, &win, &[KeyAction::ResetTerminal], DoesNothing);
        assert_all(&gui, &win, &[KeyAction::SwitchPreset], DoesNothing);
        assert_all(&gui, &win, &[KeyAction::ToggleLigatures], DoesNothing);
        assert_all(&gui, &win, &[KeyAction::EnterHintsMode], DoesNothing);
    }

    #[test]
    fn a_scroll_applies_by_where_it_would_start_not_by_a_stale_view() {
        let (gui, mut win) = app(1);
        let mut snap = TerminalSnapshot::empty();
        snap.term_width = 80;
        snap.term_height = 24;
        snap.total_rows = 74;
        snap.max_scroll_offset = 50;
        let pane = win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("the active tab has an active pane");
        pane.arc_swap.store(std::sync::Arc::new(snap));
        // The view was at the top; the snapshot is back at the live screen.
        pane.view_state.scroll_offset = 50;
        assert_all(
            &gui,
            &win,
            &[
                KeyAction::ScrollLineUp,
                KeyAction::ScrollPageUp,
                KeyAction::ScrollToTop,
            ],
            Applies,
        );
        assert_all(
            &gui,
            &win,
            &[KeyAction::ScrollLineDown, KeyAction::ScrollToBottom],
            DoesNothing,
        );
    }

    /// Asking the window about an action gives the pane's own answer for it.
    /// These states tell scrolling up, scrolling down and a reset apart;
    /// actions with the same answer in all of them are not told apart.
    #[test]
    fn a_pane_decided_action_gets_the_answer_of_its_pane() {
        let (gui, mut win) = app(1);
        for (offset, life) in [
            (0, PaneLife::Running),
            (20, PaneLife::Held),
            (50, PaneLife::Running),
        ] {
            let mut snap = TerminalSnapshot::empty();
            snap.term_width = 80;
            snap.term_height = 24;
            snap.total_rows = 74;
            snap.max_scroll_offset = 50;
            snap.scroll_offset = offset;
            let pane = win
                .tabs
                .active_tab_mut()
                .active_pane_mut()
                .expect("the active tab has an active pane");
            pane.life = life;
            pane.arc_swap.store(std::sync::Arc::new(snap.clone()));
            for &decided in PaneDecidedAction::ALL {
                // A refused reset that raises a toast is the window's own
                // answer (see `reset_applicability`).
                if decided == PaneDecidedAction::ResetTerminal && life == PaneLife::Held {
                    continue;
                }
                let pane = win
                    .tabs
                    .active_tab()
                    .active_pane()
                    .expect("the active tab has an active pane");
                assert_eq!(
                    gui.action_applicability(decided.action(), &win),
                    pane_action_applicability(decided, &pane.view_state, offset, &snap, life),
                    "{decided:?} at {offset}"
                );
            }
        }
    }

    /// The whole answer for a fresh window: one tab, one empty pane, no
    /// configuration file.
    #[test]
    fn in_a_fresh_window_exactly_these_actions_apply() {
        let (gui, win) = app(1);
        let applying: Vec<KeyAction> = KeyAction::ALL
            .iter()
            .copied()
            .filter(|action| gui.action_applicability(*action, &win) == Applies)
            .collect();
        assert_eq!(
            applying,
            [
                KeyAction::NewTab,
                KeyAction::NewTabWithPreset,
                KeyAction::SwitchPreset,
                KeyAction::SwitchToTab1,
                KeyAction::AddTabToNewGroup,
                KeyAction::Paste,
                KeyAction::PasteUnsafe,
                KeyAction::SelectAll,
                KeyAction::OpenSearch,
                KeyAction::ZoomIn,
                KeyAction::ZoomOut,
                KeyAction::ZoomReset,
                KeyAction::ToggleMenuBar,
                KeyAction::OpenSettings,
                KeyAction::NewWindow,
                KeyAction::QuitAll,
                KeyAction::ClearScrollback,
                KeyAction::ResetTerminal,
                KeyAction::ToggleRecording,
                KeyAction::ShowCommandHistory,
                KeyAction::OpenCommandPalette,
                KeyAction::EnterHintsMode,
                KeyAction::ToggleLigatures,
                KeyAction::SplitVertical,
                KeyAction::SplitHorizontal,
                KeyAction::ClosePane,
                KeyAction::ToggleBroadcastInput,
                KeyAction::LoadLayout,
                KeyAction::SaveLayout,
            ]
        );
    }

    #[test]
    fn a_refused_reset_applies_as_an_explanation_only_where_a_toast_is_raised() {
        for (routing, expected) in [
            (FreminalToastRouting::Toast, OnlyExplains),
            (FreminalToastRouting::Disabled, DoesNothing),
        ] {
            let (mut gui, mut win) = app(1);
            gui.config.notifications.routing_held_pane_reset = routing;
            win.tabs
                .active_tab_mut()
                .active_pane_mut()
                .expect("the active tab has an active pane")
                .life = PaneLife::Held;
            assert_all(&gui, &win, &[KeyAction::ResetTerminal], expected);
        }
    }

    #[test]
    fn renaming_a_tab_needs_the_tab_bar() {
        let (mut gui, win) = app(1);
        assert_all(&gui, &win, &[KeyAction::RenameTab], DoesNothing);
        gui.config.tabs.show_single_tab = true;
        assert_all(&gui, &win, &[KeyAction::RenameTab], Applies);
        let (gui, win) = app(2);
        assert_all(&gui, &win, &[KeyAction::RenameTab], Applies);
    }

    #[test]
    fn the_palette_does_not_apply_under_a_surface_of_the_focused_pane() {
        for surface in PaneSurface::ALL {
            let (gui, mut win) = app(1);
            let pane = win
                .tabs
                .active_tab_mut()
                .active_pane_mut()
                .expect("the active tab has an active pane");
            surface.open(&mut pane.view_state);
            assert_all(&gui, &win, &[KeyAction::OpenCommandPalette], DoesNothing);
        }
    }

    /// The entries of the Session, Tab and Pane menus that are greyed out,
    /// read from what the menus report to a screen reader, sorted.
    fn greyed_entries(gui: &mut FreminalGui, win: &mut PerWindowState) -> Vec<String> {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            gui.show_session_menu(ui, win);
            gui.show_tab_menu(ui, win);
            gui.show_pane_menu(ui, win);
        });
        let mut greyed: Vec<String> = output
            .platform_output
            .accesskit_update
            .as_ref()
            .expect("accesskit is enabled")
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::Button && node.is_disabled())
            .filter_map(|(_, node)| node.label().map(str::to_owned))
            .collect();
        output.drop_without_applying_deltas();
        greyed.sort_unstable();
        greyed
    }

    /// Assert that exactly the entries `expected`, in alphabetical order, are
    /// greyed out.
    #[track_caller]
    fn assert_greyed(gui: &mut FreminalGui, win: &mut PerWindowState, expected: &[&str]) {
        let greyed = greyed_entries(gui, win);
        assert_eq!(greyed.len(), expected.len(), "{greyed:?}");
        for (entry, label) in greyed.iter().zip(expected) {
            // An entry's label is followed by its shortcut, if it has one.
            assert!(entry.starts_with(label), "{entry:?} is not {label:?}");
        }
    }

    #[test]
    fn the_menus_grey_out_the_entries_that_would_do_nothing() {
        let (mut gui, mut win) = app(1);
        assert_greyed(
            &mut gui,
            &mut win,
            &[
                "Close Pane",
                "Close Tab",
                "Collapse Tab's Group",
                "Reload Config",
                "Remove Tab from Group",
                "Zoom Pane",
            ],
        );

        // With only a config file added, only its entry changes.
        gui.config_layers = vec![std::path::PathBuf::from("/tmp/freminal-layered.toml")];
        assert_greyed(
            &mut gui,
            &mut win,
            &[
                "Close Pane",
                "Close Tab",
                "Collapse Tab's Group",
                "Remove Tab from Group",
                "Zoom Pane",
            ],
        );

        // A lone tab in a group can leave it, but not collapse it.
        group_active_tab(&mut win);
        split(&mut win);
        assert_greyed(&mut gui, &mut win, &["Close Tab", "Collapse Tab's Group"]);

        let (mut gui, mut win) = app(2);
        assert_greyed(
            &mut gui,
            &mut win,
            &[
                "Close Pane",
                "Collapse Tab's Group",
                "Reload Config",
                "Remove Tab from Group",
                "Zoom Pane",
            ],
        );
        group_active_tab(&mut win);
        gui.config_layers = vec![std::path::PathBuf::from("/tmp/freminal-layered.toml")];
        split(&mut win);
        assert_greyed(&mut gui, &mut win, &[]);
    }
}
