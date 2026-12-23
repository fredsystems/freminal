//! Protocol consent requests as they travel from a pane to its window's queue.
//!
//! The window-command drain collects a [`ConsentWireEvent`] for each request
//! or withdrawal a pane's emulator made. The drain holds the tab list
//! mutably, so it only collects; [`FreminalGui::queue_consent_events`] turns
//! the events into queued prompts (or removals) once the borrow has ended.

use freminal_common::buffer_states::consent::{ClaimedText, ConsentId};
use freminal_common::buffer_states::window_manipulation::ImageRefusalNotice;
use freminal_common::config::FreminalToastCategory;
use freminal_windowing::WindowId;

use super::{ConsentArrival, ConsentOrigin, PromptNames, ProtocolPrompt};
use crate::gui::FreminalGui;
use crate::gui::panes::PaneId;
use crate::gui::tabs::TabManager;
use crate::gui::window::PerWindowState;

/// What a pane's emulator did about consent during one drain.
#[derive(Debug)]
pub(in crate::gui) enum ConsentWireEvent {
    /// The emulator asks for permission.
    Request(ConsentArrival),
    /// The emulator no longer needs the answer to request `id`.
    Withdraw {
        /// The pane that asked.
        origin: ConsentOrigin,
        /// The request to withdraw.
        id: ConsentId,
    },
    /// The pane refused image files for the first time.
    ImageFilesRefused {
        /// The pane that was refused.
        origin: ConsentOrigin,
        /// Why the user is told.
        notice: ImageRefusalNotice,
    },
}

/// The title and detail of the toast that says a pane refused image files.
///
/// Pure, so the wording is tested without a window.
pub(in crate::gui) const fn image_refusal_toast_text(
    notice: ImageRefusalNotice,
) -> (&'static str, Option<&'static str>) {
    match notice {
        ImageRefusalNotice::Blocked => (
            "Images sent as files were blocked in this pane.",
            Some("To show them, set [security] allow_kitty_file_transfer to \"ask\" or \"allow\"."),
        ),
        ImageRefusalNotice::UserDenied => (
            "Images sent as files were blocked in this pane because you chose Deny.",
            Some(
                "They are allowed again in a new pane, or after changing [security] allow_kitty_file_transfer.",
            ),
        ),
        ImageRefusalNotice::TimedOut => (
            "An image request in this pane went unanswered and was blocked.",
            None,
        ),
    }
}

impl FreminalGui {
    /// Queue the prompts, and remove the withdrawn ones, that a window's
    /// drain collected, in the order the panes produced them.
    ///
    /// A request is queued in the window that owns the pane, whatever tab is
    /// active and whether or not the window has focus. A request whose pane is
    /// already gone is dropped unanswered.
    pub(in crate::gui) fn queue_consent_events(
        &self,
        win: &mut PerWindowState,
        window_id: WindowId,
        events: Vec<ConsentWireEvent>,
    ) {
        for event in events {
            match event {
                ConsentWireEvent::Request(arrival) => {
                    if let Some(prompt) = self.protocol_prompt(win, arrival) {
                        win.consent.open_protocol(prompt);
                    }
                }
                ConsentWireEvent::Withdraw { origin, id } => {
                    win.consent.withdraw_protocol(origin.pane_id, id);
                }
                ConsentWireEvent::ImageFilesRefused { origin, notice } => {
                    let (title, detail) = image_refusal_toast_text(notice);
                    self.route_freminal_toast(
                        FreminalToastCategory::KittyFileImages,
                        crate::gui::toast::ToastKind::Warning,
                        title,
                        detail.map(str::to_owned),
                        crate::gui::toast::ToastPlacement::pane_centered(window_id, origin.pane_id),
                    );
                }
            }
        }
    }

    /// The prompt for `arrival`, named as its pane stands now. `None` when
    /// no tab holds the pane.
    fn protocol_prompt(
        &self,
        win: &PerWindowState,
        arrival: ConsentArrival,
    ) -> Option<ProtocolPrompt> {
        let names = self.prompt_names(win, arrival.origin.pane_id)?;
        Some(ProtocolPrompt::new(arrival, names))
    }

    /// Bring the shown protocol prompt's names up to date with the window's
    /// tabs and panes, dropping it unanswered if no tab holds its pane.
    pub(in crate::gui) fn refresh_protocol_names(&self, win: &mut PerWindowState) {
        let tabs = &win.tabs;
        win.consent
            .refresh_protocol_names(|pane| self.names_in(tabs, pane));
    }

    fn prompt_names(&self, win: &PerWindowState, pane: PaneId) -> Option<PromptNames> {
        self.names_in(&win.tabs, pane)
    }

    /// Where `pane` is among `tabs` now: the position of its tab and of the
    /// pane in that tab, and both titles. `None` when no tab holds it.
    fn names_in(&self, tabs: &TabManager, pane: PaneId) -> Option<PromptNames> {
        tabs.iter().enumerate().find_map(|(tab_index, tab)| {
            let panes = tab.pane_tree.iter_panes().ok()?;
            let pane_index = panes.iter().position(|p| p.id == pane)?;
            let held = panes.get(pane_index)?;
            Some(PromptNames {
                tab_position: tab_index.saturating_add(1),
                pane_position: pane_index.saturating_add(1),
                tab_title: ClaimedText::name(&tab.display_name(
                    self.config.tab_title.policy,
                    &self.config.tab_title.separator,
                )),
                pane_title: ClaimedText::name(&held.title),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use crossbeam_channel::Receiver;
    use freminal_common::buffer_states::consent::{
        ClipboardLocation, ClipboardOperation, ConsentAnswer, ConsentDecision, ConsentId,
        ConsentNotAsked, ConsentProtocol, SessionChoice,
    };
    use freminal_common::buffer_states::window_manipulation::WindowManipulation;
    use freminal_common::config::Config;
    use freminal_notify::PlainSink;
    use freminal_terminal_emulator::io::{InputEvent, WindowCommand};
    use freminal_windowing::{WindowFocusState, WindowGeometry, WindowId};

    use crate::gui::FreminalGui;
    use crate::gui::consent::{ConsentOutcome, ConsentRequest};
    use crate::gui::panes::PaneId;
    use crate::gui::test_support::{
        RecordingSink, WindowCommandFeed, feed_window_commands, gui_with_windows, pane_mut,
    };
    use crate::gui::viewport_effects::ViewportFacts;

    fn window(n: u64) -> WindowId {
        WindowId::for_test(n)
    }

    struct Pane {
        id: PaneId,
        input: Receiver<InputEvent>,
        feed: WindowCommandFeed,
    }

    /// An app with one window per entry of `tab_counts`, each tab holding one
    /// pane, whose panes the test feeds; every window has the facts of a
    /// frame it has drawn, so a pass without a frame can answer.
    fn app(tab_counts: &[u64]) -> (FreminalGui, Vec<Vec<Pane>>) {
        let (mut gui, windows) = gui_with_windows(&Config::default(), tab_counts);
        let mut out = Vec::new();
        for (n, panes) in (1_u64..).zip(windows) {
            let mut window_panes = Vec::new();
            for (id, input) in panes {
                let feed = feed_window_commands(&mut gui, window(n), id);
                window_panes.push(Pane { id, input, feed });
            }
            if let Some(win) = gui.windows.get_mut(&window(n)) {
                win.last_viewport_facts = Some(ViewportFacts::unknown());
            }
            out.push(window_panes);
        }
        (gui, out)
    }

    fn pass(gui: &mut FreminalGui, n: u64, geometry: Option<WindowGeometry>, host: &RecordingSink) {
        gui.run_frameless_pass(window(n), geometry, host, Instant::now(), |_| {
            PlainSink::nowhere()
        });
    }

    fn unfocused() -> WindowGeometry {
        WindowGeometry {
            focus: WindowFocusState::Unfocused,
            ..WindowGeometry::default()
        }
    }

    fn request(id: u64, protocol: ConsentProtocol, session: SessionChoice) -> WindowCommand {
        WindowCommand::Report(WindowManipulation::RequestConsent {
            id: ConsentId::new(id),
            protocol,
            session,
        })
    }

    fn file_request(id: u64) -> WindowCommand {
        request(id, ConsentProtocol::file_send(), SessionChoice::NotOffered)
    }

    fn withdraw(id: u64) -> WindowCommand {
        WindowCommand::Report(WindowManipulation::WithdrawConsent(ConsentId::new(id)))
    }

    /// The headings of the protocol prompts queued in window `n`, in order.
    fn headings(gui: &FreminalGui, n: u64) -> Vec<String> {
        gui.windows[&window(n)]
            .consent
            .entries
            .iter()
            .filter_map(|entry| match &entry.request {
                ConsentRequest::Protocol(prompt) => Some(prompt.heading()),
                _ => None,
            })
            .collect()
    }

    /// The titles lines of the protocol prompts queued in window `n`.
    fn titles_lines(gui: &FreminalGui, n: u64) -> Vec<Option<String>> {
        gui.windows[&window(n)]
            .consent
            .entries
            .iter()
            .filter_map(|entry| match &entry.request {
                ConsentRequest::Protocol(prompt) => Some(prompt.titles_line()),
                _ => None,
            })
            .collect()
    }

    fn queued(gui: &FreminalGui, n: u64) -> usize {
        gui.windows[&window(n)].consent.entries.len()
    }

    #[test]
    fn a_request_from_a_background_tab_prompts_in_its_window_naming_the_tab_and_pane() {
        let (mut gui, panes) = app(&[2]);
        // Tab 0 is active; the request comes from the pane of tab 1.
        let background = &panes[0][1];
        pane_mut(&mut gui, window(1), background.id).title = "vim".to_owned();
        background.feed.send(file_request(1));

        pass(&mut gui, 1, None, &RecordingSink::default());

        assert_eq!(
            headings(&gui, 1),
            vec!["A program in tab 2, pane 1 wants to send files to this computer.".to_owned()]
        );
        let tab_name = {
            let win = &gui.windows[&window(1)];
            let tab = win.tabs.iter().nth(1).expect("tab 1");
            tab.display_name(gui.config.tab_title.policy, &gui.config.tab_title.separator)
                .into_owned()
        };
        assert_eq!(
            titles_lines(&gui, 1),
            vec![Some(format!(
                "Tab \"{tab_name}\", pane \"vim\" (titles set by programs, not checked)"
            ))]
        );
    }

    #[test]
    fn a_pane_without_a_title_is_named_by_its_position() {
        let (mut gui, panes) = app(&[1]);
        pane_mut(&mut gui, window(1), panes[0][0].id).title.clear();
        panes[0][0].feed.send(file_request(1));

        pass(&mut gui, 1, None, &RecordingSink::default());

        assert!(headings(&gui, 1)[0].contains(", pane 1 wants"));
    }

    #[test]
    fn a_request_from_a_second_window_prompts_there_and_not_in_the_first() {
        let (mut gui, panes) = app(&[1, 1]);
        panes[1][0].feed.send(file_request(1));

        pass(&mut gui, 2, None, &RecordingSink::default());

        assert_eq!(queued(&gui, 1), 0);
        assert_eq!(queued(&gui, 2), 1);
    }

    #[test]
    fn an_unfocused_window_requests_attention_and_keeps_the_prompt_queued() {
        let (mut gui, panes) = app(&[1]);
        panes[0][0].feed.send(file_request(1));
        let host = RecordingSink::default();

        pass(&mut gui, 1, Some(unfocused()), &host);

        assert_eq!(
            host.attention_requests(),
            vec![(window(1), egui::UserAttentionType::Informational)]
        );
        assert_eq!(queued(&gui, 1), 1, "queued, answered by nobody");
        assert!(
            panes[0][0].input.try_recv().is_err(),
            "nothing is answered until the prompt is shown and decided"
        );
    }

    #[test]
    fn a_focused_window_asks_for_no_attention() {
        let (mut gui, panes) = app(&[1]);
        panes[0][0].feed.send(file_request(1));
        let host = RecordingSink::default();
        // The window was already focused, so no focus gain is withdrawn.
        if let Some(win) = gui.windows.get_mut(&window(1)) {
            win.attention_focus.step(
                crate::gui::frame_drain::WindowFocus::Focused,
                crate::gui::program_status_watch::ProgramStatusAttentionRequest::NotNeeded,
            );
        }
        let focused = WindowGeometry {
            focus: WindowFocusState::Focused,
            ..WindowGeometry::default()
        };

        pass(&mut gui, 1, Some(focused), &host);

        assert_eq!(host.attention_requests(), vec![]);
        assert_eq!(queued(&gui, 1), 1);
    }

    #[test]
    fn requests_queue_first_in_first_out_and_do_not_replace_each_other() {
        let (mut gui, panes) = app(&[1]);
        panes[0][0].feed.send(request(
            1,
            ConsentProtocol::file_send(),
            SessionChoice::NotOffered,
        ));
        panes[0][0].feed.send(request(
            2,
            ConsentProtocol::file_receive(["/a"]),
            SessionChoice::NotOffered,
        ));

        pass(&mut gui, 1, None, &RecordingSink::default());

        let all = headings(&gui, 1);
        assert_eq!(all.len(), 2);
        assert!(all[0].ends_with("wants to send files to this computer."));
        assert!(all[1].ends_with("wants to read files from this computer."));
    }

    #[test]
    fn closing_the_pane_drops_its_queued_requests_and_answers_nothing() {
        let (mut gui, mut panes) = app(&[2]);
        let doomed = panes[0].remove(0);
        doomed.feed.send(file_request(1));
        pass(&mut gui, 1, None, &RecordingSink::default());
        assert_eq!(queued(&gui, 1), 1, "setup: queued");

        if let Some(win) = gui.windows.get_mut(&window(1)) {
            win.close_tab(0);
        }
        pass(&mut gui, 1, None, &RecordingSink::default());

        assert_eq!(queued(&gui, 1), 0);
        assert!(doomed.input.try_recv().is_err());
    }

    #[test]
    fn a_withdrawal_removes_a_queued_prompt_without_an_answer_or_a_toast() {
        let (mut gui, panes) = app(&[1]);
        panes[0][0].feed.send(file_request(1));
        panes[0][0].feed.send(file_request(2));
        pass(&mut gui, 1, None, &RecordingSink::default());
        assert_eq!(queued(&gui, 1), 2, "setup: both queued");

        panes[0][0].feed.send(withdraw(2));
        pass(&mut gui, 1, None, &RecordingSink::default());

        assert_eq!(queued(&gui, 1), 1);
        assert!(panes[0][0].input.try_recv().is_err(), "no answer");
        assert_eq!(gui.toasts.borrow().len(), 0, "no toast");
    }

    #[test]
    fn a_withdrawal_removes_the_shown_prompt_too() {
        let (mut gui, panes) = app(&[1]);
        panes[0][0].feed.send(file_request(1));
        pass(&mut gui, 1, None, &RecordingSink::default());

        panes[0][0].feed.send(withdraw(1));
        pass(&mut gui, 1, None, &RecordingSink::default());

        assert_eq!(queued(&gui, 1), 0);
        assert!(panes[0][0].input.try_recv().is_err());
        assert_eq!(gui.toasts.borrow().len(), 0);
    }

    #[test]
    fn a_withdrawal_matches_the_pane_as_well_as_the_id() {
        // Ids are allocated per emulator, so two panes may both ask with id 1.
        let (mut gui, panes) = app(&[2]);
        panes[0][0].feed.send(file_request(1));
        panes[0][1].feed.send(file_request(1));
        pass(&mut gui, 1, None, &RecordingSink::default());
        assert_eq!(queued(&gui, 1), 2, "setup: both queued");

        panes[0][1].feed.send(withdraw(1));
        pass(&mut gui, 1, None, &RecordingSink::default());

        assert_eq!(queued(&gui, 1), 1, "only the other pane's request goes");
    }

    #[test]
    fn a_withdrawal_for_an_unknown_request_changes_nothing() {
        let (mut gui, panes) = app(&[1]);
        panes[0][0].feed.send(file_request(1));
        pass(&mut gui, 1, None, &RecordingSink::default());

        panes[0][0].feed.send(withdraw(9));
        pass(&mut gui, 1, None, &RecordingSink::default());

        assert_eq!(queued(&gui, 1), 1);
    }

    fn key(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
        vec![
            egui::Event::ModifiersChanged(modifiers),
            egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers,
            },
        ]
    }

    /// Show window `n`'s consent queue for one frame with `events`, apply what
    /// the user decided, and return the decision's outcome.
    fn decide(
        gui: &mut FreminalGui,
        n: u64,
        events: Vec<egui::Event>,
    ) -> super::super::ConsentOutcome {
        let mut win = gui
            .windows
            .remove(&window(n))
            .unwrap_or_else(|| panic!("window {n} exists"));
        let ctx = egui::Context::default();
        let mut outcome = super::super::ConsentOutcome::Idle;
        // The prompt appears at time zero and is armed a second later, when
        // the user's keys arrive.
        let mut full_output = ctx.run_ui(
            egui::RawInput {
                time: Some(0.0),
                ..egui::RawInput::default()
            },
            |ui| {
                win.consent.show(ui.ctx());
            },
        );
        full_output.textures_delta.clear();
        let raw = egui::RawInput {
            events,
            time: Some(1.0),
            ..egui::RawInput::default()
        };
        let mut full_output = ctx.run_ui(raw, |ui| {
            outcome = win.consent.show(ui.ctx());
            gui.apply_consent_outcome(&outcome, &mut win, ui, window(n));
        });
        full_output.textures_delta.clear();
        gui.windows.insert(window(n), win);
        outcome
    }

    fn decisions(rx: &Receiver<InputEvent>) -> Vec<(u64, ConsentAnswer)> {
        rx.try_iter()
            .filter_map(|event| match event {
                InputEvent::Consent { id, answer } => Some((id.get(), answer)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn allowing_answers_the_requesting_pane_only() {
        let (mut gui, panes) = app(&[2]);
        panes[0][1].feed.send(file_request(7));
        pass(&mut gui, 1, None, &RecordingSink::default());

        decide(&mut gui, 1, key(egui::Key::Enter, egui::Modifiers::CTRL));

        assert_eq!(
            decisions(&panes[0][1].input),
            vec![(7, ConsentAnswer::Decided(ConsentDecision::Allowed))]
        );
        assert_eq!(
            decisions(&panes[0][0].input),
            vec![],
            "the other pane hears nothing"
        );
        assert_eq!(queued(&gui, 1), 0);
    }

    #[test]
    fn a_request_from_the_handler_is_prompted_and_its_decision_is_delivered_to_the_owner() {
        use freminal_terminal_emulator::interface::TerminalEmulator;
        use freminal_terminal_emulator::terminal_handler::{
            ConsentReceipt, ProtocolOwner, SessionKey,
        };

        let (mut gui, panes) = app(&[1]);
        let (mut emulator, _pty_rx) = TerminalEmulator::new_headless(None);
        let owner = ProtocolOwner::FileTransfer(SessionKey::new(11));
        let id = emulator
            .internal
            .handler
            .request_consent(
                ConsentProtocol::file_send(),
                SessionChoice::NotOffered,
                owner,
            )
            .expect("an id");
        for command in emulator.internal.handler.take_window_commands() {
            panes[0][0].feed.send(WindowCommand::Report(command));
        }

        pass(&mut gui, 1, None, &RecordingSink::default());
        assert_eq!(
            queued(&gui, 1),
            1,
            "the request reaches the GUI as a prompt"
        );
        decide(&mut gui, 1, key(egui::Key::Enter, egui::Modifiers::CTRL));

        let mut receipts = Vec::new();
        for event in panes[0][0].input.try_iter() {
            if let InputEvent::Consent { id, answer } = event {
                receipts.push(crate::gui::pty::apply_consent_answer(
                    &mut emulator,
                    id,
                    answer,
                ));
            }
        }
        assert_eq!(
            receipts,
            vec![ConsentReceipt::Delivered {
                owner,
                decision: ConsentDecision::Allowed,
            }]
        );
        assert_eq!(
            emulator
                .internal
                .handler
                .deliver_consent(id, ConsentAnswer::Decided(ConsentDecision::Allowed)),
            ConsentReceipt::Ignored,
            "the request is no longer pending"
        );
    }

    #[test]
    fn denying_answers_denied() {
        let (mut gui, panes) = app(&[1]);
        panes[0][0].feed.send(file_request(3));
        pass(&mut gui, 1, None, &RecordingSink::default());

        decide(&mut gui, 1, key(egui::Key::Escape, egui::Modifiers::NONE));

        assert_eq!(
            decisions(&panes[0][0].input),
            vec![(3, ConsentAnswer::Decided(ConsentDecision::Denied))]
        );
    }

    #[test]
    fn plain_enter_answers_nothing() {
        let (mut gui, panes) = app(&[1]);
        panes[0][0].feed.send(file_request(3));
        pass(&mut gui, 1, None, &RecordingSink::default());

        decide(&mut gui, 1, key(egui::Key::Enter, egui::Modifiers::NONE));

        assert_eq!(decisions(&panes[0][0].input), vec![]);
        assert_eq!(queued(&gui, 1), 1);
    }

    #[test]
    fn the_session_choice_answers_allowed_for_the_session() {
        let (mut gui, panes) = app(&[1]);
        panes[0][0].feed.send(request(
            4,
            ConsentProtocol::clipboard(
                ClipboardOperation::Read,
                ClipboardLocation::Clipboard,
                Some("tool"),
            ),
            SessionChoice::Offered,
        ));
        pass(&mut gui, 1, None, &RecordingSink::default());
        let Some(mut win) = gui.windows.remove(&window(1)) else {
            panic!("window 1 exists");
        };
        let Some(ConsentRequest::Protocol(prompt)) =
            win.consent.entries.pop_front().map(|e| e.request)
        else {
            panic!("a protocol prompt is queued");
        };
        gui.windows.insert(window(1), win);

        // What the session button's click resolves to.
        let outcome = ConsentOutcome::ConfirmedForSession(ConsentRequest::Protocol(prompt));
        let mut win = gui.windows.remove(&window(1)).expect("window 1");
        let ctx = egui::Context::default();
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            gui.apply_consent_outcome(&outcome, &mut win, ui, window(1));
        });
        full_output.textures_delta.clear();

        assert_eq!(
            decisions(&panes[0][0].input),
            vec![(
                4,
                ConsentAnswer::Decided(ConsentDecision::AllowedForSession)
            )]
        );
    }

    #[test]
    fn a_pane_that_asks_over_the_queue_cap_is_not_asked_and_the_rest_are_queued() {
        use crate::gui::consent::MAX_QUEUED_CONSENT_PER_PANE;
        let (mut gui, panes) = app(&[1]);
        for id in 0..=MAX_QUEUED_CONSENT_PER_PANE {
            panes[0][0]
                .feed
                .send(file_request(u64::try_from(id).unwrap_or(0)));
        }

        pass(&mut gui, 1, None, &RecordingSink::default());

        assert_eq!(queued(&gui, 1), MAX_QUEUED_CONSENT_PER_PANE);
        assert_eq!(
            decisions(&panes[0][0].input),
            vec![(
                u64::try_from(MAX_QUEUED_CONSENT_PER_PANE).unwrap_or(0),
                ConsentAnswer::NotAsked(ConsentNotAsked::PromptQueueFull)
            )]
        );
    }

    /// Bring window `n`'s protocol prompt names up to date, as a frame does.
    fn refresh(gui: &mut FreminalGui, n: u64) {
        let mut win = gui.windows.remove(&window(n)).expect("window exists");
        gui.refresh_protocol_names(&mut win);
        gui.windows.insert(window(n), win);
    }

    #[test]
    fn the_names_follow_the_pane_when_an_earlier_tab_closes() {
        let (mut gui, panes) = app(&[2]);
        panes[0][1].feed.send(file_request(1));
        pass(&mut gui, 1, None, &RecordingSink::default());
        assert!(headings(&gui, 1)[0].contains("tab 2, pane 1"), "setup");

        if let Some(win) = gui.windows.get_mut(&window(1)) {
            win.close_tab(0);
        }
        refresh(&mut gui, 1);

        assert_eq!(
            headings(&gui, 1),
            vec!["A program in tab 1, pane 1 wants to send files to this computer.".to_owned()]
        );
    }

    #[test]
    fn the_titles_line_follows_a_retitled_pane() {
        let (mut gui, panes) = app(&[1]);
        pane_mut(&mut gui, window(1), panes[0][0].id).title = "before".to_owned();
        panes[0][0].feed.send(file_request(1));
        pass(&mut gui, 1, None, &RecordingSink::default());
        assert!(
            titles_lines(&gui, 1)[0]
                .as_deref()
                .is_some_and(|l| l.contains("\"before\""))
        );

        pane_mut(&mut gui, window(1), panes[0][0].id).title = "after".to_owned();
        refresh(&mut gui, 1);

        let line = titles_lines(&gui, 1)[0].clone().expect("a titles line");
        assert!(
            line.contains("\"after\"") && !line.contains("before"),
            "{line}"
        );
    }

    #[test]
    fn a_prompt_whose_pane_no_tab_holds_is_dropped_unanswered() {
        let (mut gui, panes) = app(&[2]);
        panes[0][1].feed.send(file_request(1));
        pass(&mut gui, 1, None, &RecordingSink::default());
        assert_eq!(queued(&gui, 1), 1, "setup");

        if let Some(win) = gui.windows.get_mut(&window(1)) {
            win.close_tab(1);
        }
        refresh(&mut gui, 1);

        assert_eq!(queued(&gui, 1), 0);
        assert_eq!(decisions(&panes[0][1].input), vec![]);
    }

    // ── The "image files refused" toast ─────────────────────────────────

    use freminal_common::buffer_states::window_manipulation::ImageRefusalNotice;
    use freminal_common::config::FreminalToastRouting;

    use super::{ConsentWireEvent, image_refusal_toast_text};
    use crate::gui::toast::{ToastKind, ToastPlacement};

    #[test]
    fn each_refusal_notice_has_its_exact_wording() {
        assert_eq!(
            image_refusal_toast_text(ImageRefusalNotice::Blocked),
            (
                "Images sent as files were blocked in this pane.",
                Some(
                    "To show them, set [security] allow_kitty_file_transfer to \"ask\" or \"allow\"."
                )
            )
        );
        let (title, detail) = image_refusal_toast_text(ImageRefusalNotice::UserDenied);
        assert_eq!(
            format!("{title} {}", detail.unwrap_or_default()),
            "Images sent as files were blocked in this pane because you chose Deny. They are allowed again in a new pane, or after changing [security] allow_kitty_file_transfer."
        );
        assert_eq!(
            image_refusal_toast_text(ImageRefusalNotice::TimedOut),
            (
                "An image request in this pane went unanswered and was blocked.",
                None
            )
        );
    }

    /// Route one notice for pane 1 of window 1 through a window built from
    /// `config`, and return the toast stack's length and last kind.
    fn route_one_notice(
        config: &Config,
        notice: ImageRefusalNotice,
    ) -> (usize, Option<ToastKind>, Option<ToastPlacement>) {
        let (mut gui, windows) = gui_with_windows(config, &[1]);
        let pane = windows[0][0].0;
        // The window is owned by the app; take it out the way the frame does.
        let mut owned = gui
            .windows
            .remove(&window(1))
            .unwrap_or_else(|| panic!("window 1 exists"));
        gui.queue_consent_events(
            &mut owned,
            window(1),
            vec![ConsentWireEvent::ImageFilesRefused {
                origin: crate::gui::consent::ConsentOrigin { pane_id: pane },
                notice,
            }],
        );
        let stack = gui.toasts.borrow();
        (stack.len(), stack.last_kind(), stack.last_placement())
    }

    #[test]
    fn a_refusal_notice_is_a_warning_toast_under_the_default_routing() {
        let (count, kind, placement) =
            route_one_notice(&Config::default(), ImageRefusalNotice::Blocked);
        assert_eq!(count, 1);
        assert_eq!(kind, Some(ToastKind::Warning));
        assert_eq!(
            placement,
            Some(ToastPlacement::pane_centered(window(1), PaneId::first())),
            "anchored to the pane that was refused"
        );
        for notice in [ImageRefusalNotice::TimedOut, ImageRefusalNotice::UserDenied] {
            let (count, _, placement) = route_one_notice(&Config::default(), notice);
            assert_eq!(count, 1, "{notice:?}");
            assert_eq!(
                placement,
                Some(ToastPlacement::pane_centered(window(1), PaneId::first())),
                "{notice:?}"
            );
        }
    }

    #[test]
    fn a_refusal_notice_is_not_gated_on_the_notifications_master_switch() {
        let mut config = Config::default();
        config.notifications.enabled = false;
        let (count, _, _) = route_one_notice(&config, ImageRefusalNotice::Blocked);
        assert_eq!(count, 1);
    }

    #[test]
    fn disabled_routing_shows_no_refusal_toast() {
        let mut config = Config::default();
        config.notifications.routing_kitty_file_images = FreminalToastRouting::Disabled;
        let (count, _, _) = route_one_notice(&config, ImageRefusalNotice::Blocked);
        assert_eq!(count, 0);
    }
}
