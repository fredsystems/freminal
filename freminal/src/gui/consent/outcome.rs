//! Applying a resolved consent prompt.

use super::{BroadcastPrompt, ConsentOutcome, ConsentRequest};
use crate::gui::FreminalGui;
use crate::gui::window::PerWindowState;

impl FreminalGui {
    /// Apply what the user decided about a consent prompt.
    ///
    /// `Idle` and every cancellation change nothing: a declined prompt leaves
    /// the state it asked about as it was.
    pub(in crate::gui) fn apply_consent_outcome(
        &self,
        outcome: &ConsentOutcome,
        win: &mut PerWindowState,
    ) {
        match outcome {
            ConsentOutcome::Idle | ConsentOutcome::Cancelled(_) => {}
            ConsentOutcome::Confirmed(ConsentRequest::Broadcast(prompt)) => {
                self.enable_confirmed_broadcast(win, *prompt);
            }
        }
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
    use crate::gui::tabs::TabId;
    use crate::gui::test_support::gui_with_windows;
    use freminal_common::config::Config;
    use freminal_windowing::WindowId;

    /// An app and its one window, which holds two tabs (ids 0 and 1) with tab 0
    /// active.
    fn app_with_two_tabs() -> (FreminalGui, PerWindowState) {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[2]);
        let mut win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .unwrap_or_else(|| panic!("window 1 exists"));
        if let Err(e) = win.tabs.switch_to(0) {
            panic!("switch to tab 0: {e}");
        }
        (gui, win)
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

    #[test]
    fn a_confirmed_prompt_enables_broadcast_on_the_tab_it_names() {
        let (gui, mut win) = app_with_two_tabs();
        assert_eq!(
            win.tabs.active_tab().id,
            TabId::first(),
            "setup: tab 0 active"
        );

        gui.apply_consent_outcome(
            &ConsentOutcome::Confirmed(ConsentRequest::Broadcast(prompt_for(1))),
            &mut win,
        );

        assert_eq!(
            broadcast_flags(&win),
            vec![false, true],
            "the named tab, not the active one"
        );
    }

    #[test]
    fn a_cancelled_prompt_changes_nothing() {
        let (gui, mut win) = app_with_two_tabs();

        gui.apply_consent_outcome(
            &ConsentOutcome::Cancelled(ConsentRequest::Broadcast(prompt_for(1))),
            &mut win,
        );

        assert_eq!(broadcast_flags(&win), vec![false, false]);
    }

    #[test]
    fn an_idle_outcome_changes_nothing() {
        let (gui, mut win) = app_with_two_tabs();
        gui.apply_consent_outcome(&ConsentOutcome::Idle, &mut win);
        assert_eq!(broadcast_flags(&win), vec![false, false]);
    }

    #[test]
    fn a_confirmed_prompt_for_a_closed_tab_changes_nothing() {
        let (gui, mut win) = app_with_two_tabs();

        gui.apply_consent_outcome(
            &ConsentOutcome::Confirmed(ConsentRequest::Broadcast(prompt_for(7))),
            &mut win,
        );

        assert_eq!(broadcast_flags(&win), vec![false, false]);
    }
}
