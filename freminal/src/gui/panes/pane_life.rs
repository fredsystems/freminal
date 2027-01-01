// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The life cycle of a pane whose child may end while the pane stays open.
//!
//! A pane started with a hold policy keeps its place after its child exits and
//! shows the child's last output.  Input meant for the child has no reader any
//! more, so the first of it closes the pane instead.  [`PaneLife::gate_input`]
//! is the one place that decision is made; every path that would send a key,
//! text or paste to the child asks it first.
//!
//! A pane without that policy is held too when closing it would have closed its
//! window and the user declined that ([`Pane::keep_if_ended`]).  From then on
//! the two do not differ.

use freminal_common::send_or_log;
use freminal_terminal_emulator::io::InputEvent;

use super::Pane;
use crate::gui::pane_exit::PaneDeath;

/// Where a pane is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneLife {
    /// The child runs, as far as the last poll knows.
    Running,
    /// The child has ended and the pane is held open, showing its last output.
    Held,
    /// The child of a pane without a hold policy ended, or input meant for the
    /// ended child arrived at a held pane: the next per-frame death poll
    /// ([`Pane::poll_exit`]) closes it.
    CloseRequested,
}

/// What a path that would send input to a pane's child does with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneInputGate {
    /// The child can read it: send it.
    Send,
    /// The pane is held and the child has ended: send nothing; the pane has
    /// been marked to close.
    CloseHeldPane,
}

/// What the per-frame death poll decides for a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneExit {
    /// The pane stays open.
    Keep,
    /// The pane closes (its tab closes when it was the last pane, its window
    /// when that was the last tab).
    Close,
}

impl PaneLife {
    /// Decide whether input meant for the pane's child may be sent.
    ///
    /// A running pane sends.  A held pane (or one already marked to close)
    /// sends nothing and becomes [`PaneLife::CloseRequested`], so a key or a
    /// paste dismisses it.  Every send path in the GUI calls this before it
    /// writes a key, text, paste, dropped file or recalled command; freminal's
    /// own bindings never reach it, and neither do mouse reports and focus
    /// events, which are dropped for a held pane without closing it (see
    /// [`PaneLife::accepts_reports`]).
    ///
    /// Input that does not come from the user's own gesture on this pane is
    /// not gated here: a broadcast fan-out never reaches a held pane at all,
    /// because [`PaneLife::takes_broadcast_input`] leaves it out of the
    /// destinations, so such input neither closes it nor is lost to it.
    pub const fn gate_input(&mut self) -> PaneInputGate {
        match *self {
            Self::Running => PaneInputGate::Send,
            Self::Held | Self::CloseRequested => {
                *self = Self::CloseRequested;
                PaneInputGate::CloseHeldPane
            }
        }
    }

    /// Whether mouse reports and focus events may be sent to the pane's child.
    ///
    /// `false` once the child has ended: there is nobody to report to, and
    /// unlike keys these never close the pane.
    #[must_use]
    pub const fn accepts_reports(self) -> bool {
        matches!(self, Self::Running)
    }

    /// Whether the pane is a destination of a broadcast key or paste made in
    /// another pane.
    ///
    /// `true` only while the child runs.  A held pane has nobody to read the
    /// input, and the user did not aim it at this pane, so it is left out of
    /// the fan-out: it receives nothing and stays open.  A held pane closes
    /// only by input aimed at it ([`PaneLife::gate_input`]).
    #[must_use]
    pub const fn takes_broadcast_input(self) -> bool {
        matches!(self, Self::Running)
    }
}

impl Pane {
    /// Hold this pane open if it waits to close, because the user declined to
    /// close the window along with it, and have its PTY thread show how the
    /// program ended if it does not show that yet.
    pub(in crate::gui) fn keep_if_ended(&mut self) {
        if self.life != PaneLife::CloseRequested {
            return;
        }
        self.life = PaneLife::Held;
        send_or_log!(
            self.input_tx,
            InputEvent::KeepEndedPane,
            "Failed to ask an ended pane's PTY thread to keep it"
        );
    }

    /// [`PaneLife::gate_input`] for this pane.
    pub const fn gate_input(&mut self) -> PaneInputGate {
        self.life.gate_input()
    }

    /// Poll this pane's death channel once and decide whether the pane closes.
    ///
    /// [`PaneDeath::Closed`] closes it.  [`PaneDeath::Held`] marks it held and
    /// keeps it, unless the user already asked to close it.  Either is recorded
    /// in [`Pane::ended`].  A pane marked [`PaneLife::CloseRequested`] closes.
    ///
    /// The child has been reaped either way, so its pid may be reused by an
    /// unrelated process and is forgotten: nothing may read `/proc/<pid>/cwd`
    /// for it. New tabs, splits and layout saves start from the working
    /// directory the pane last reported instead.
    pub fn poll_exit(&mut self) -> PaneExit {
        match self.pty_dead_rx.try_recv() {
            Ok(PaneDeath::Closed(input)) => {
                self.ended = Some(input);
                // Kept, so a later poll says the same: the first one may be
                // made by a caller that does not close panes.
                self.life = PaneLife::CloseRequested;
                self.child_pid = None;
            }
            Ok(PaneDeath::Held(input)) => {
                self.ended = Some(input);
                if self.life == PaneLife::Running {
                    self.life = PaneLife::Held;
                }
                self.child_pid = None;
            }
            Err(_) => {}
        }
        match self.life {
            PaneLife::CloseRequested => PaneExit::Close,
            PaneLife::Running | PaneLife::Held => PaneExit::Keep,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;

    use arc_swap::ArcSwap;
    use crossbeam_channel::Sender;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;

    use super::*;
    use crate::gui::pane_exit::ChildInput;
    use crate::gui::pane_visibility::PaneVisibilityHandle;
    use crate::gui::panes::PaneId;
    use crate::gui::pty::{TabChannels, WindowCommandBudget};
    use crate::gui::renderer::WindowPostRenderer;
    use crate::gui::shell_history::new_seeded_history;

    fn pane_with_death_sender() -> (Pane, Sender<PaneDeath>) {
        let (input_tx, _input_rx) = crossbeam_channel::unbounded();
        let (_window_cmd_tx, window_cmd_rx) = crossbeam_channel::unbounded();
        let (_clipboard_tx, clipboard_rx) = crossbeam_channel::bounded(1);
        let (_search_buffer_tx, search_buffer_rx) = crossbeam_channel::bounded(1);
        let (pty_dead_tx, pty_dead_rx) = crossbeam_channel::bounded(1);
        let (_command_event_tx, command_event_rx) = crossbeam_channel::unbounded();
        let channels = TabChannels {
            arc_swap: Arc::new(ArcSwap::from_pointee(TerminalSnapshot::empty())),
            input_tx,
            window_cmd_rx,
            clipboard_rx,
            search_buffer_rx,
            pty_dead_rx,
            command_event_rx,
            echo_off: Arc::new(AtomicBool::new(false)),
            window_cmd_budget: WindowCommandBudget::default(),
            visibility: PaneVisibilityHandle::default(),
            child_pid: None,
            history_seed: new_seeded_history(),
            shell_program: None,
            spawn_grid: (0, 0),
            spawn_cell_px: (0, 0),
        };
        let pane = Pane::from_channels(
            PaneId::first(),
            channels,
            Arc::new(Mutex::new(WindowPostRenderer::new())),
            "held".to_owned(),
            crate::gui::pane_preset::PanePreset::default(),
        );
        (pane, pty_dead_tx)
    }

    #[test]
    fn a_new_pane_is_running_and_sends() {
        let (mut pane, _tx) = pane_with_death_sender();
        assert_eq!(pane.life, PaneLife::Running);
        assert!(pane.life.accepts_reports());
        assert_eq!(pane.gate_input(), PaneInputGate::Send);
        assert_eq!(pane.life, PaneLife::Running);
    }

    #[test]
    fn only_a_running_pane_takes_broadcast_input() {
        assert!(PaneLife::Running.takes_broadcast_input());
        assert!(!PaneLife::Held.takes_broadcast_input());
        assert!(!PaneLife::CloseRequested.takes_broadcast_input());
    }

    #[test]
    fn a_closed_death_closes_the_pane() {
        let (mut pane, tx) = pane_with_death_sender();
        assert_eq!(pane.poll_exit(), PaneExit::Keep);
        tx.send(PaneDeath::Closed(ChildInput::Never)).unwrap();
        assert_eq!(pane.poll_exit(), PaneExit::Close);
    }

    #[test]
    fn a_closed_death_is_reported_by_every_later_poll() {
        let (mut pane, tx) = pane_with_death_sender();
        tx.send(PaneDeath::Closed(ChildInput::Never)).unwrap();
        for _ in 0..2 {
            assert_eq!(pane.poll_exit(), PaneExit::Close);
        }
    }

    #[test]
    fn a_death_records_whether_the_child_received_input() {
        for (death, expected) in [
            (PaneDeath::Closed(ChildInput::Never), ChildInput::Never),
            (PaneDeath::Held(ChildInput::Received), ChildInput::Received),
        ] {
            let (mut pane, tx) = pane_with_death_sender();
            pane.poll_exit();
            assert_eq!(pane.ended, None, "a running child has not ended");
            tx.send(death).unwrap();
            pane.poll_exit();
            assert_eq!(pane.ended, Some(expected));
        }
    }

    #[test]
    fn a_held_death_forgets_the_reaped_child_pid() {
        let (mut pane, tx) = pane_with_death_sender();
        pane.child_pid = Some(4242);
        assert_eq!(pane.poll_exit(), PaneExit::Keep);
        assert_eq!(pane.child_pid, Some(4242), "a running pane keeps its pid");

        tx.send(PaneDeath::Held(ChildInput::Never)).unwrap();
        assert_eq!(pane.poll_exit(), PaneExit::Keep);
        assert_eq!(pane.child_pid, None, "a held pane has no child to look up");
    }

    #[test]
    fn a_held_death_marks_the_pane_held_and_keeps_it() {
        let (mut pane, tx) = pane_with_death_sender();
        tx.send(PaneDeath::Held(ChildInput::Never)).unwrap();
        assert_eq!(pane.poll_exit(), PaneExit::Keep);
        assert_eq!(pane.life, PaneLife::Held);
        assert!(!pane.life.accepts_reports());
        // Polling again changes nothing.
        assert_eq!(pane.poll_exit(), PaneExit::Keep);
        assert_eq!(pane.life, PaneLife::Held);
    }

    #[test]
    fn input_to_a_held_pane_closes_it_and_sends_nothing() {
        let (mut pane, tx) = pane_with_death_sender();
        tx.send(PaneDeath::Held(ChildInput::Never)).unwrap();
        assert_eq!(pane.poll_exit(), PaneExit::Keep);

        assert_eq!(pane.gate_input(), PaneInputGate::CloseHeldPane);
        assert_eq!(pane.life, PaneLife::CloseRequested);
        // The next poll performs the close through the usual path.
        assert_eq!(pane.poll_exit(), PaneExit::Close);
    }

    #[test]
    fn further_input_while_a_close_is_pending_still_sends_nothing() {
        let (mut pane, tx) = pane_with_death_sender();
        tx.send(PaneDeath::Held(ChildInput::Never)).unwrap();
        pane.poll_exit();
        assert_eq!(pane.gate_input(), PaneInputGate::CloseHeldPane);
        assert_eq!(pane.gate_input(), PaneInputGate::CloseHeldPane);
        assert_eq!(pane.life, PaneLife::CloseRequested);
    }

    #[test]
    fn a_pending_close_is_not_undone_by_a_late_held_death() {
        let (mut pane, tx) = pane_with_death_sender();
        pane.life = PaneLife::CloseRequested;
        tx.send(PaneDeath::Held(ChildInput::Never)).unwrap();
        assert_eq!(pane.poll_exit(), PaneExit::Close);
        assert_eq!(pane.life, PaneLife::CloseRequested);
    }

    #[test]
    fn only_a_pane_that_waits_to_close_is_kept() {
        for (life, expected, requests) in [
            (PaneLife::Running, PaneLife::Running, 0),
            (PaneLife::Held, PaneLife::Held, 0),
            (PaneLife::CloseRequested, PaneLife::Held, 1),
        ] {
            let (mut pane, _tx) = pane_with_death_sender();
            let (input_tx, input_rx) = crossbeam_channel::unbounded();
            pane.input_tx = input_tx;
            pane.life = life;
            pane.keep_if_ended();
            assert_eq!(pane.life, expected, "{life:?}");
            let sent: Vec<_> = input_rx.try_iter().collect();
            assert_eq!(sent.len(), requests, "{life:?}");
            assert!(
                sent.iter()
                    .all(|event| matches!(event, InputEvent::KeepEndedPane))
            );
        }
    }

    #[test]
    fn reports_are_dropped_for_a_held_pane_without_closing_it() {
        let (mut pane, tx) = pane_with_death_sender();
        tx.send(PaneDeath::Held(ChildInput::Never)).unwrap();
        pane.poll_exit();

        assert!(!pane.life.accepts_reports());
        assert_eq!(pane.life, PaneLife::Held);
        assert_eq!(pane.poll_exit(), PaneExit::Keep);
    }
}
