//! Applying a resolved consent prompt.

use freminal_common::buffer_states::consent::ConsentDecision;

use super::{BroadcastPrompt, ConsentOutcome, ConsentRequest};
use crate::gui::FreminalGui;
use crate::gui::close_guard::CloseScope;
use crate::gui::frame_drain::hold_ended_panes;
use crate::gui::window::PerWindowState;

/// Whether the Settings OS window still has to be torn down after a confirmed
/// close that discarded unsaved settings edits.
///
/// That teardown needs the windowing handle, which only the frame has, so
/// [`FreminalGui::apply_consent_outcome`] does everything else and reports
/// here what is left for [`FreminalGui::finish_settings_discard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum SettingsTeardown {
    /// The Settings window must be closed and its session ended.
    Needed,
    /// Nothing is left to do.
    NotNeeded,
}

/// The outcome of a `ForceClose` key action for `win`.
///
/// The flag is consumed every frame. A close prompt that is on screen is
/// removed and returned as confirmed; when the shown prompt is anything else
/// the key does nothing, since a prompt the user cannot see is never answered
/// by a key.
pub(in crate::gui) fn forced_close_outcome(win: &mut PerWindowState) -> ConsentOutcome {
    if !std::mem::take(&mut win.pending_force_close) {
        return ConsentOutcome::Idle;
    }
    win.consent
        .take_shown_close()
        .map_or(ConsentOutcome::Idle, ConsentOutcome::Confirmed)
}

impl FreminalGui {
    /// Show the window's consent prompts for one frame and apply what the user
    /// decided, including a `ForceClose` key action.
    pub(in crate::gui) fn run_consent_prompts(
        &mut self,
        win: &mut PerWindowState,
        ui: &egui::Ui,
        window_id: freminal_windowing::WindowId,
        handle: &freminal_windowing::WindowHandle<'_>,
    ) {
        // A pane that closed takes its prompts with it, so none is drawn for a
        // pane that is gone. When ForceClose removes the shown close prompt,
        // the next prompt is drawn in this frame but cannot be answered until
        // the following one. Names are read now, from where the pane stands.
        win.consent.drop_closed_pane_prompts();
        let forced = forced_close_outcome(win);
        self.refresh_protocol_names(win);
        let shown = win.consent.show(ui.ctx());
        for outcome in [forced, shown] {
            if self.apply_consent_outcome(&outcome, win, ui, window_id) == SettingsTeardown::Needed
            {
                self.finish_settings_discard(win, ui.ctx(), handle);
            }
        }
    }

    /// Apply what the user decided about a consent prompt.
    ///
    /// `Idle` and every cancellation change nothing: a declined prompt leaves
    /// the state it asked about as it was. One exception: declining to close
    /// the window keeps a last pane whose program has ended, which would
    /// otherwise ask for the same close at once.
    pub(in crate::gui) fn apply_consent_outcome(
        &mut self,
        outcome: &ConsentOutcome,
        win: &mut PerWindowState,
        ui: &egui::Ui,
        window_id: freminal_windowing::WindowId,
    ) -> SettingsTeardown {
        match outcome {
            ConsentOutcome::Cancelled(ConsentRequest::Paste(prompt)) => {
                self.route_freminal_toast(
                    freminal_common::config::FreminalToastCategory::PasteBlocked,
                    crate::gui::toast::ToastKind::Warning,
                    "Paste blocked",
                    None,
                    crate::gui::toast::ToastPlacement::WINDOW_CENTERED
                        .with_origin(Some((window_id, prompt.target().pane_id))),
                );
                SettingsTeardown::NotNeeded
            }
            ConsentOutcome::Cancelled(ConsentRequest::Protocol(prompt)) => {
                prompt.answer(ConsentDecision::Denied);
                SettingsTeardown::NotNeeded
            }
            ConsentOutcome::Confirmed(ConsentRequest::Protocol(prompt)) => {
                prompt.answer(ConsentDecision::Allowed);
                SettingsTeardown::NotNeeded
            }
            ConsentOutcome::ConfirmedForSession(ConsentRequest::Protocol(prompt)) => {
                prompt.answer(ConsentDecision::AllowedForSession);
                SettingsTeardown::NotNeeded
            }
            ConsentOutcome::Cancelled(ConsentRequest::Close(prompt))
                if prompt.scope.closes_window() =>
            {
                hold_ended_panes(win);
                SettingsTeardown::NotNeeded
            }
            // Only a protocol prompt offers "allow for this session".
            ConsentOutcome::ConfirmedForSession(_)
            | ConsentOutcome::Idle
            | ConsentOutcome::Cancelled(_) => SettingsTeardown::NotNeeded,
            ConsentOutcome::Confirmed(ConsentRequest::Paste(prompt)) => {
                // Route to the pane captured when the prompt opened, not the
                // currently-active pane: focus-follows-mouse can change the
                // active pane when the cursor moves onto the prompt buttons.
                Self::send_paste_to_target(
                    win,
                    prompt.target(),
                    prompt.confirmed_payload(),
                    prompt.audience(),
                );
                SettingsTeardown::NotNeeded
            }
            ConsentOutcome::Confirmed(ConsentRequest::Broadcast(prompt)) => {
                self.enable_confirmed_broadcast(win, *prompt);
                SettingsTeardown::NotNeeded
            }
            ConsentOutcome::Confirmed(ConsentRequest::Close(prompt)) => {
                self.perform_confirmed_close(&prompt.scope, win, ui, window_id)
            }
        }
    }

    /// Carry out the close the user confirmed, with the guard bypassed.
    fn perform_confirmed_close(
        &mut self,
        scope: &CloseScope,
        win: &mut PerWindowState,
        ui: &egui::Ui,
        window_id: freminal_windowing::WindowId,
    ) -> SettingsTeardown {
        match scope {
            CloseScope::Pane(target) => {
                Self::close_pane(ui, win, *target);
                // The pane layout above was computed before the
                // pane closed; the next frame lays out the rest.
                win.follow_up.request();
            }
            CloseScope::Tab(id) => {
                win.close_tabs_by_id(&[*id]);
                win.follow_up.request();
            }
            CloseScope::Group { tabs, .. } => {
                win.close_tabs_by_id(tabs);
                win.follow_up.request();
            }
            CloseScope::Window => {
                // Mark this window as user-confirmed so the
                // on_close_requested guard lets the resulting
                // ViewportCommand::Close through without re-prompting.
                self.force_close_windows.insert(window_id);
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            CloseScope::LoadLayout(request) => {
                // `update()` applies it at the end of this frame.
                self.load_requested_layout(request.clone());
                win.follow_up.request();
            }
            CloseScope::WindowUnsavedSettings => {
                // User chose to discard the unsaved settings edits.
                // Clearing `settings_owner` here (rather than a separate
                // "confirmed" flag) is what makes the retry's
                // `on_close_requested` call see `is_owner == false` and skip
                // the guard without re-prompting.
                self.settings_modal.is_open = false;
                self.settings_owner = None;
                return SettingsTeardown::Needed;
            }
        }
        SettingsTeardown::NotNeeded
    }

    /// Close the Settings OS window directly and re-issue this window's close,
    /// after a confirmed close discarded unsaved settings edits.
    ///
    /// `handle` is available in the frame, unlike in `on_close_requested`.
    /// `win` is the window being closed.
    fn finish_settings_discard(
        &mut self,
        win: &mut PerWindowState,
        ctx: &egui::Context,
        handle: &freminal_windowing::WindowHandle<'_>,
    ) {
        // The Settings window is closed directly here,
        // so its self-close branch never runs: end the
        // session now, or the discarded previews stay
        // live and written into `self.config`.
        self.discard_settings_from(win, handle);
        if let Some(sid) = self.settings_window_id.take() {
            handle.close_window(sid);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Turn broadcast input on for the tab a confirmed prompt named.
    ///
    /// The tab is found by its [`TabId`](crate::gui::tabs::TabId), not by
    /// position: it may have moved or closed while the prompt was up. A tab
    /// that no longer exists is ignored.
    fn enable_confirmed_broadcast(&self, win: &mut PerWindowState, prompt: BroadcastPrompt) {
        let Some(tab) = win.tabs.iter_mut().find(|t| t.id == prompt.tab_id) else {
            return;
        };
        tab.broadcast_input = true;
        let pane_count = tab.pane_tree.iter_panes().map_or(1, |p| p.len());
        self.push_info_toast(
            "Broadcast input enabled",
            Some(format!(
                "Keyboard input is now sent to all {pane_count} pane(s) in this tab."
            )),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::close_guard::RunningCommandInfo;
    use crate::gui::consent::ClosePrompt;
    use crate::gui::layout_ops::RequestedLayout;
    use crate::gui::panes::PaneId;
    use crate::gui::tabs::TabId;
    use crate::gui::test_support::gui_with_windows;
    use freminal_common::config::Config;
    use freminal_windowing::WindowId;
    use std::sync::Arc;

    fn window_id() -> WindowId {
        WindowId::for_test(1)
    }

    /// An app and its one window, which holds `tabs` tabs (ids 0, 1, ...) with
    /// tab 0 active.
    fn app_with_tabs(tabs: u64) -> (FreminalGui, PerWindowState) {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[tabs]);
        let mut win = gui
            .windows
            .remove(&window_id())
            .unwrap_or_else(|| panic!("window 1 exists"));
        if let Err(e) = win.tabs.switch_to(0) {
            panic!("switch to tab 0: {e}");
        }
        (gui, win)
    }

    fn app_with_two_tabs() -> (FreminalGui, PerWindowState) {
        app_with_tabs(2)
    }

    /// Apply `outcome` inside one headless frame. Returns what the apply
    /// reported and the viewport commands the frame sent.
    fn apply(
        gui: &mut FreminalGui,
        win: &mut PerWindowState,
        outcome: &ConsentOutcome,
    ) -> (SettingsTeardown, Vec<egui::ViewportCommand>) {
        let ctx = egui::Context::default();
        let mut teardown = SettingsTeardown::NotNeeded;
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            teardown = gui.apply_consent_outcome(outcome, win, ui, window_id());
        });
        // No painter here: defuse the `TexturesDelta` drop-bomb.
        full_output.textures_delta.clear();
        let commands = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|v| v.commands.clone())
            .unwrap_or_default();
        (teardown, commands)
    }

    fn broadcast_flags(win: &PerWindowState) -> Vec<bool> {
        win.tabs.iter().map(|tab| tab.broadcast_input).collect()
    }

    fn prompt_for(tab: u64) -> BroadcastPrompt {
        BroadcastPrompt {
            tab_id: TabId::offset(tab),
            pane_count: 1,
        }
    }

    fn close_prompt(scope: CloseScope) -> ClosePrompt {
        ClosePrompt {
            scope,
            running: vec![RunningCommandInfo {
                pane_id: PaneId::first(),
                tab_id: TabId::first(),
                tab_name: "T".to_owned(),
                command: "cmd".to_owned(),
                elapsed: None,
            }],
        }
    }

    fn confirmed_close(scope: CloseScope) -> ConsentOutcome {
        ConsentOutcome::Confirmed(ConsentRequest::Close(close_prompt(scope)))
    }

    #[test]
    fn a_confirmed_prompt_enables_broadcast_on_the_tab_it_names() {
        let (mut gui, mut win) = app_with_two_tabs();
        assert_eq!(
            win.tabs.active_tab().id,
            TabId::first(),
            "setup: tab 0 active"
        );

        apply(
            &mut gui,
            &mut win,
            &ConsentOutcome::Confirmed(ConsentRequest::Broadcast(prompt_for(1))),
        );

        assert_eq!(
            broadcast_flags(&win),
            vec![false, true],
            "the named tab, not the active one"
        );
    }

    #[test]
    fn a_cancelled_prompt_changes_nothing() {
        let (mut gui, mut win) = app_with_two_tabs();

        apply(
            &mut gui,
            &mut win,
            &ConsentOutcome::Cancelled(ConsentRequest::Broadcast(prompt_for(1))),
        );

        assert_eq!(broadcast_flags(&win), vec![false, false]);
    }

    #[test]
    fn an_idle_outcome_changes_nothing() {
        let (mut gui, mut win) = app_with_two_tabs();
        apply(&mut gui, &mut win, &ConsentOutcome::Idle);
        assert_eq!(broadcast_flags(&win), vec![false, false]);
    }

    #[test]
    fn a_confirmed_prompt_for_a_closed_tab_changes_nothing() {
        let (mut gui, mut win) = app_with_two_tabs();

        apply(
            &mut gui,
            &mut win,
            &ConsentOutcome::Confirmed(ConsentRequest::Broadcast(prompt_for(7))),
        );

        assert_eq!(broadcast_flags(&win), vec![false, false]);
    }

    #[test]
    fn a_cancelled_close_changes_nothing() {
        let (mut gui, mut win) = app_with_two_tabs();
        for scope in [
            CloseScope::Pane(PaneId::first()),
            CloseScope::Tab(TabId::offset(1)),
            CloseScope::Window,
            CloseScope::WindowUnsavedSettings,
            CloseScope::LoadLayout(RequestedLayout::for_test("Dev")),
        ] {
            let outcome =
                ConsentOutcome::Cancelled(ConsentRequest::Close(close_prompt(scope.clone())));
            let (teardown, commands) = apply(&mut gui, &mut win, &outcome);
            assert_eq!(teardown, SettingsTeardown::NotNeeded, "{scope:?}");
            assert!(
                !commands.contains(&egui::ViewportCommand::Close),
                "{scope:?}"
            );
        }
        assert_eq!(win.tabs.tab_count(), 2);
        assert!(gui.force_close_windows.is_empty());
        assert!(gui.pending_load_layout.is_none());
    }

    #[test]
    fn a_confirmed_pane_close_closes_the_focused_pane_and_owes_a_frame() {
        let (mut gui, mut win) = app_with_two_tabs();

        let focused = win.tabs.active_tab().active_pane;

        let (teardown, _) = apply(
            &mut gui,
            &mut win,
            &confirmed_close(CloseScope::Pane(focused)),
        );

        assert_eq!(teardown, SettingsTeardown::NotNeeded);
        assert_eq!(
            win.follow_up,
            crate::gui::follow_up_frame::FollowUpFrame::Needed
        );
        // Each tab holds one pane, so closing the focused pane closes its tab.
        assert_eq!(win.tabs.tab_count(), 1);
        assert_eq!(win.tabs.active_tab().id, TabId::offset(1));
    }

    #[test]
    fn a_confirmed_tab_close_closes_the_tab_it_names() {
        let (mut gui, mut win) = app_with_tabs(3);

        let scope = CloseScope::Tab(TabId::offset(1));
        let (teardown, _) = apply(&mut gui, &mut win, &confirmed_close(scope));

        assert_eq!(teardown, SettingsTeardown::NotNeeded);
        assert_eq!(
            win.follow_up,
            crate::gui::follow_up_frame::FollowUpFrame::Needed
        );
        let ids: Vec<_> = win.tabs.iter().map(|tab| tab.id).collect();
        assert_eq!(ids, vec![TabId::first(), TabId::offset(2)]);
    }

    #[test]
    fn a_confirmed_window_close_marks_the_window_and_closes_it() {
        let (mut gui, mut win) = app_with_two_tabs();

        let (teardown, commands) = apply(&mut gui, &mut win, &confirmed_close(CloseScope::Window));

        assert_eq!(teardown, SettingsTeardown::NotNeeded);
        assert!(gui.force_close_windows.contains(&window_id()));
        assert!(commands.contains(&egui::ViewportCommand::Close));
        assert_eq!(win.tabs.tab_count(), 2, "the tabs are untouched");
    }

    #[test]
    fn a_confirmed_unsaved_settings_close_clears_the_owner_and_asks_for_teardown() {
        let (mut gui, mut win) = app_with_two_tabs();
        gui.settings_modal.is_open = true;
        gui.settings_owner = Some(window_id());

        let (teardown, commands) = apply(
            &mut gui,
            &mut win,
            &confirmed_close(CloseScope::WindowUnsavedSettings),
        );

        assert_eq!(teardown, SettingsTeardown::Needed);
        assert!(!gui.settings_modal.is_open);
        assert_eq!(gui.settings_owner, None);
        assert!(
            !commands.contains(&egui::ViewportCommand::Close),
            "the close is re-issued by the teardown, which needs a window handle"
        );
    }

    #[test]
    fn force_close_confirms_the_shown_close_prompt() {
        let (_gui, mut win) = app_with_two_tabs();
        win.consent.open_broadcast(prompt_for(1));
        win.consent.open_close(close_prompt(CloseScope::Window));
        win.pending_force_close = true;
        super::super::headless_frame(&mut win.consent, &egui::Context::default(), Vec::new());

        let outcome = forced_close_outcome(&mut win);

        assert_eq!(
            outcome,
            ConsentOutcome::Confirmed(ConsentRequest::Close(close_prompt(CloseScope::Window)))
        );
        assert!(!win.pending_force_close, "the flag is consumed");
        assert!(win.consent.is_open(), "the broadcast prompt stays");
        assert_eq!(
            win.consent.take_shown_close(),
            None,
            "the close prompt is gone"
        );
    }

    #[test]
    fn the_force_close_key_confirms_a_layout_load() {
        let (mut gui, mut win) = app_with_two_tabs();
        let request = RequestedLayout::for_test("Dev");
        win.consent
            .open_close(close_prompt(CloseScope::LoadLayout(request.clone())));
        super::super::headless_frame(&mut win.consent, &egui::Context::default(), Vec::new());
        win.pending_force_close = true;

        let outcome = forced_close_outcome(&mut win);
        apply(&mut gui, &mut win, &outcome);

        assert!(!win.consent.is_open());
        assert!(
            gui.pending_load_layout
                .as_ref()
                .is_some_and(|queued| Arc::ptr_eq(queued, &request.layout)),
            "the layout the prompt held is the one queued"
        );
        assert_eq!(
            win.follow_up,
            crate::gui::follow_up_frame::FollowUpFrame::Needed
        );
    }

    #[test]
    fn force_close_key_closes_the_pane_the_prompt_named() {
        use crate::gui::panes::{PaneIdGenerator, SplitDirection};

        let (mut gui, mut win) = app_with_tabs(1);
        let named = win.tabs.active_tab().active_pane;
        let other = win
            .tabs
            .active_tab_mut()
            .pane_tree
            .split(
                named,
                SplitDirection::Vertical,
                &mut PaneIdGenerator::new(500),
                |id| crate::gui::app_impl::window_bench::detached_pane(id).0,
            )
            .unwrap_or_else(|e| panic!("the pane splits: {e}"));
        // A pane that has seen no shell marker counts as running.
        gui.config.close_guard.unknown_blocks = true;
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            gui.guarded_close_pane(ui, &mut win);
        })
        .drop_without_applying_deltas();
        super::super::headless_frame(&mut win.consent, &ctx, Vec::new());
        win.focus_pane_in_active_tab(other);

        win.pending_force_close = true;
        let outcome = forced_close_outcome(&mut win);
        apply(&mut gui, &mut win, &outcome);

        let left: Vec<PaneId> = win
            .tabs
            .active_tab()
            .pane_tree
            .iter_panes()
            .unwrap_or_else(|e| panic!("a tree: {e}"))
            .iter()
            .map(|pane| pane.id)
            .collect();
        assert_eq!(left, vec![other]);
    }

    #[test]
    fn force_close_without_a_close_prompt_does_nothing_and_still_clears_the_flag() {
        let (_gui, mut win) = app_with_two_tabs();
        win.consent.open_broadcast(prompt_for(1));
        win.pending_force_close = true;

        assert_eq!(forced_close_outcome(&mut win), ConsentOutcome::Idle);

        assert!(!win.pending_force_close);
        assert!(win.consent.is_open());
    }

    #[test]
    fn a_close_prompt_without_the_force_close_key_is_left_alone() {
        let (_gui, mut win) = app_with_two_tabs();
        win.consent.open_close(close_prompt(CloseScope::Window));

        assert_eq!(forced_close_outcome(&mut win), ConsentOutcome::Idle);

        assert!(win.consent.is_open());
    }

    /// An app with one single-pane window; the pane's input receiver is returned.
    fn app_with_one_pane() -> (
        FreminalGui,
        PerWindowState,
        crate::gui::paste_guard::PasteTarget,
        crossbeam_channel::Receiver<freminal_terminal_emulator::io::InputEvent>,
    ) {
        let (mut gui, mut panes) = gui_with_windows(&Config::default(), &[1]);
        let (pane_id, rx) = panes.remove(0).remove(0);
        let win = gui
            .windows
            .remove(&window_id())
            .unwrap_or_else(|| panic!("window 1 exists"));
        let target = crate::gui::paste_guard::PasteTarget {
            tab_id: TabId::first(),
            pane_id,
        };
        (gui, win, target, rx)
    }

    fn flagged_prompt(
        text: &str,
        target: crate::gui::paste_guard::PasteTarget,
    ) -> crate::gui::consent::PastePrompt {
        let analysis = crate::gui::paste_guard::PasteAnalysis::Multiline {
            line_count: 2,
            byte_count: text.len(),
        };
        crate::gui::consent::PastePrompt::new(text.to_owned(), analysis, target)
            .unwrap_or_else(|| panic!("flagged"))
    }

    fn sent_text(
        rx: &crossbeam_channel::Receiver<freminal_terminal_emulator::io::InputEvent>,
    ) -> String {
        rx.try_iter()
            .filter_map(|event| match event {
                freminal_terminal_emulator::io::InputEvent::Key(bytes) => {
                    Some(String::from_utf8_lossy(&bytes).into_owned())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_confirmed_paste_reaches_its_target_pane() {
        let (mut gui, mut win, target, rx) = app_with_one_pane();

        apply(
            &mut gui,
            &mut win,
            &ConsentOutcome::Confirmed(ConsentRequest::Paste(flagged_prompt("a\nb", target))),
        );

        assert!(sent_text(&rx).contains("a\nb"));
    }

    #[test]
    fn a_cancelled_paste_sends_nothing_and_raises_the_paste_blocked_toast() {
        let (mut gui, mut win, target, rx) = app_with_one_pane();
        assert_eq!(gui.toasts.borrow().len(), 0, "setup: no toast yet");

        apply(
            &mut gui,
            &mut win,
            &ConsentOutcome::Cancelled(ConsentRequest::Paste(flagged_prompt("a\nb", target))),
        );

        assert_eq!(sent_text(&rx), "");
        assert_eq!(gui.toasts.borrow().len(), 1, "one Paste blocked toast");
        assert_eq!(
            gui.toasts.borrow().last_kind(),
            Some(crate::gui::toast::ToastKind::Warning),
            "the Paste blocked toast is a warning"
        );
        assert_eq!(
            gui.toasts.borrow().last_placement().and_then(|p| p.origin),
            Some((window_id(), target.pane_id)),
            "it is about the pane the paste was for"
        );
    }

    /// Make the active tab's pane run a command.
    fn run_command_in_active_tab(win: &PerWindowState) {
        use freminal_common::buffer_states::command_block::CommandBlock;
        use freminal_common::buffer_states::ftcs::MarkerKey;
        use freminal_common::buffer_states::row_number::RowNumber;

        let pane = win
            .tabs
            .active_tab()
            .active_pane()
            .unwrap_or_else(|| panic!("the active tab has a pane"));
        let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f"));
        block.output_start_row = Some(RowNumber::new(1));
        let mut snapshot = (**pane.arc_swap.load()).clone();
        snapshot.command_blocks = vec![block].into();
        pane.arc_swap.store(std::sync::Arc::new(snapshot));
    }

    #[test]
    fn force_close_in_the_same_frame_does_not_confirm_a_prompt_never_drawn() {
        use freminal_common::keybindings::KeyAction;

        let (mut gui, mut win) = app_with_two_tabs();
        gui.config.close_guard.enabled = true;
        run_command_in_active_tab(&win);

        gui.apply_deferred_action(KeyAction::ForceClose, &mut win, window_id());
        gui.apply_deferred_action(KeyAction::CloseTab, &mut win, window_id());

        assert_eq!(forced_close_outcome(&mut win), ConsentOutcome::Idle);
        assert!(win.consent.is_open(), "the close prompt still waits");
        assert_eq!(win.tabs.tab_count(), 2);

        // Once the prompt has been drawn, the same key confirms it.
        super::super::headless_frame(&mut win.consent, &egui::Context::default(), Vec::new());
        gui.apply_deferred_action(KeyAction::ForceClose, &mut win, window_id());
        let outcome = forced_close_outcome(&mut win);
        apply(&mut gui, &mut win, &outcome);

        assert!(!win.consent.is_open());
        let ids: Vec<_> = win.tabs.iter().map(|tab| tab.id).collect();
        assert_eq!(ids, vec![TabId::offset(1)]);
    }

    #[test]
    fn a_prompt_revealed_by_force_close_does_not_take_that_frames_enter() {
        let (_gui, mut win) = app_with_two_tabs();
        win.consent.open_broadcast(prompt_for(1));
        win.consent.open_close(close_prompt(CloseScope::Window));
        let ctx = egui::Context::default();
        super::super::headless_frame(&mut win.consent, &ctx, Vec::new());
        win.pending_force_close = true;
        let enter = || {
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: Some(egui::Key::Enter),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]
        };

        // The same order `run_consent_prompts` uses: force the close, then
        // draw the head with this frame's keys.
        let forced = forced_close_outcome(&mut win);
        let shown = super::super::headless_frame(&mut win.consent, &ctx, enter());

        assert_eq!(
            forced,
            ConsentOutcome::Confirmed(ConsentRequest::Close(close_prompt(CloseScope::Window)))
        );
        assert_eq!(shown, ConsentOutcome::Idle, "the broadcast prompt waits");
        assert!(win.consent.is_open());

        let next = super::super::headless_frame(
            &mut win.consent,
            &ctx,
            vec![
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: Some(egui::Key::Enter),
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
                enter().remove(0),
            ],
        );
        assert!(matches!(
            next,
            ConsentOutcome::Confirmed(ConsentRequest::Broadcast(_))
        ));
    }
}
