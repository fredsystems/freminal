// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which pane the pointer is over, and the mouse-leave report sent to a pane
//! the pointer has left.
//!
//! Kitty's misc protocol ("Reporting when the mouse leaves the window") has a
//! program that asked for SGR-pixel mouse reports (`?1016`) told when the
//! pointer leaves its area: a motion report with bit 256 set on the first
//! number. Freminal sends it when the pointer leaves the OS window, and when
//! it moves from one pane to another or onto window chrome (the pane it left
//! is told). It is not sent on focus loss, nor while a button is held (a drag
//! or grab owns the pointer), and entering a pane sends nothing.
//!
//! The decision lives in [`PointerHover`], which holds the pane under the
//! pointer and knows nothing of panes' contents; [`send_leave_report`] applies
//! the per-pane gates (encoding, ended child) and writes the bytes. The two
//! window-level entry points, [`track_pointer_motion`] and
//! [`report_window_leave`], are called from the out-of-frame pointer callbacks
//! and resolve the pane under the pointer from the geometry the last frame
//! published, so nothing here locks or waits.

use crossbeam_channel::Sender;
use freminal_common::buffer_states::modes::mouse::MouseEncoding;
use freminal_terminal_emulator::{io::InputEvent, snapshot::TerminalSnapshot};

use super::{PaneId, PaneLife};
use crate::gui::mouse::{FreminalMousePosition, PointerButtonHold, encode_sgr_pixel_leave};
use crate::gui::published_frame_state::PaneAreaPart;
use crate::gui::terminal::input::send_mouse_report;
use crate::gui::terminal::pty_mouse_report::pointer_position_in_pane;
use crate::gui::window::PerWindowState;

/// The pane the pointer is over and where in it, as of the last motion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::gui) struct PaneHover {
    /// The pane under the pointer.
    pub(in crate::gui) pane_id: PaneId,
    /// The pointer position in that pane, as the pane's program is told
    /// positions.
    pub(in crate::gui) position: FreminalMousePosition,
    /// The modifiers down at that motion.
    pub(in crate::gui) modifiers: egui::Modifiers,
}

/// A window's record of the pane under its pointer.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(in crate::gui) struct PointerHover {
    /// The pane the last motion was over, or `None` over chrome (the tab bar,
    /// the menu, a split border) or before any motion.
    current: Option<PaneHover>,
}

impl PointerHover {
    /// The last recorded position in `pane_id`, if the pointer is over it.
    pub(in crate::gui) fn position_in(&self, pane_id: PaneId) -> Option<FreminalMousePosition> {
        self.current
            .filter(|hover| hover.pane_id == pane_id)
            .map(|hover| hover.position)
    }

    /// Record a pointer motion over `now` (`None` over no pane) and return the
    /// hover to send a leave report for, if there is one.
    ///
    /// A leave is owed to the pane the pointer was over when the pointer is now
    /// over a different pane or over none, and no button is held. The returned
    /// hover carries the pane's last position and `modifiers`, the modifiers
    /// of this motion, whether or not the motion landed on a pane. A motion
    /// that stays in one pane, or enters a pane from none, owes nothing. The
    /// record always follows the pointer, held button or not.
    pub(in crate::gui) fn pointer_moved(
        &mut self,
        now: Option<PaneHover>,
        modifiers: egui::Modifiers,
        hold: PointerButtonHold,
    ) -> Option<PaneHover> {
        let previous = std::mem::replace(&mut self.current, now);
        let previous = previous?;
        let still_in_pane = now.is_some_and(|hover| hover.pane_id == previous.pane_id);
        if still_in_pane || hold == PointerButtonHold::Held {
            return None;
        }
        Some(PaneHover {
            modifiers,
            ..previous
        })
    }

    /// Record that the pointer left the OS window and return the hover to send
    /// a leave report for, if there is one (none while a button is held). The
    /// report carries the modifiers of the last motion over the pane, the
    /// last known, since a window leave brings no modifiers of its own.
    pub(in crate::gui) const fn left_window(
        &mut self,
        hold: PointerButtonHold,
    ) -> Option<PaneHover> {
        let previous = self.current.take();
        match hold {
            PointerButtonHold::Held => None,
            PointerButtonHold::NotHeld => previous,
        }
    }
}

/// Send the mouse-leave report for `hover` to the pane's program, if the pane
/// wants it: its child is running and its encoding is SGR-pixel (`?1016`).
///
/// Deliberately no check of the tracking mode: the report goes to any program
/// that selected the SGR-pixel encoding, as kitty's does.
pub(in crate::gui) fn send_leave_report(
    hover: &PaneHover,
    life: PaneLife,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
) {
    if !life.accepts_reports() || !matches!(snap.mouse_encoding, MouseEncoding::SgrPixels) {
        return;
    }
    send_mouse_report(
        encode_sgr_pixel_leave(hover.modifiers, &hover.position, snap.s8c1t),
        input_tx,
    );
}

/// Whether a button is held in `win`, as the hold state the decision takes.
const fn hold_of(win: &PerWindowState) -> PointerButtonHold {
    match win.held_pointer_button {
        Some(_) => PointerButtonHold::Held,
        None => PointerButtonHold::NotHeld,
    }
}

/// Deliver `hover`'s leave report to its pane, if that pane is still in the
/// window's active tab. A pane that was closed, or whose tab is no longer
/// shown, is dropped without a report.
fn deliver_leave(win: &mut PerWindowState, hover: &PaneHover) {
    let Some(pane) = win.tabs.active_tab_mut().pane_tree.find_mut(hover.pane_id) else {
        return;
    };
    let snap = pane.arc_swap.load();
    send_leave_report(hover, pane.life, &snap, &pane.input_tx);
}

/// Note a pointer motion to `pos` in `win` and send the leave report it owes.
///
/// Called from the out-of-frame motion callback before the active pane's
/// motion report is decided; it does not alter that decision.
pub(in crate::gui) fn track_pointer_motion(
    win: &mut PerWindowState,
    pos: egui::Pos2,
    modifiers: egui::Modifiers,
) {
    let now = win.published.pane_at(pos).and_then(|hit| {
        let position = match hit.part {
            PaneAreaPart::Terminal => pointer_position_in_pane(&hit.inputs, pos),
            // Over the pane's own gutter or scrollbar the pointer is still in
            // the pane (kitty's leave fires when the pointer leaves the whole
            // window, padding included), so the hover stays on it and keeps
            // the last position inside the terminal area. Entering the pane
            // by its margin, with no such position yet, uses the margin point
            // clamped into the terminal area.
            PaneAreaPart::Margin => win.pointer_hover.position_in(hit.pane_id).or_else(|| {
                pointer_position_in_pane(&hit.inputs, hit.inputs.terminal_rect.clamp(pos))
            }),
        };
        position.map(|position| PaneHover {
            pane_id: hit.pane_id,
            position,
            modifiers,
        })
    });
    let hold = hold_of(win);
    if let Some(left) = win.pointer_hover.pointer_moved(now, modifiers, hold) {
        deliver_leave(win, &left);
    }
}

/// Note that the pointer left `win`'s OS window and send the leave report it
/// owes. Must run before the held-button state is reset, which this reads.
pub(in crate::gui) fn report_window_leave(win: &mut PerWindowState) {
    let hold = hold_of(win);
    if let Some(left) = win.pointer_hover.left_window(hold) {
        deliver_leave(win, &left);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::modes::mouse::MouseTrack;
    use freminal_common::buffer_states::modes::s8c1t::S8c1t;

    fn pane(n: u64) -> PaneId {
        let mut ids = super::super::PaneIdGenerator::new(n);
        ids.next_id()
    }

    fn hover(pane_id: PaneId, px: usize, modifiers: egui::Modifiers) -> PaneHover {
        PaneHover {
            pane_id,
            position: FreminalMousePosition::new_with_pixels(0, 0, px, px),
            modifiers,
        }
    }

    // ── The decision ──────────────────────────────────────────────────

    const NONE: egui::Modifiers = egui::Modifiers::NONE;

    /// Feed a motion over `now` carrying `now`'s own modifiers.
    fn moved(
        state: &mut PointerHover,
        now: PaneHover,
        hold: PointerButtonHold,
    ) -> Option<PaneHover> {
        state.pointer_moved(Some(now), now.modifiers, hold)
    }

    #[test]
    fn entering_a_pane_owes_nothing() {
        let mut state = PointerHover::default();
        let entered = hover(pane(1), 5, NONE);
        assert_eq!(moved(&mut state, entered, PointerButtonHold::NotHeld), None);
    }

    #[test]
    fn staying_in_a_pane_owes_nothing_and_updates_the_position() {
        let a = pane(1);
        let mut state = PointerHover::default();
        moved(&mut state, hover(a, 5, NONE), PointerButtonHold::NotHeld);
        assert_eq!(
            moved(&mut state, hover(a, 9, NONE), PointerButtonHold::NotHeld),
            None
        );
        // The leave that follows names the updated position.
        let left = state.left_window(PointerButtonHold::NotHeld);
        assert_eq!(left, Some(hover(a, 9, NONE)));
    }

    #[test]
    fn moving_from_pane_a_to_pane_b_owes_a_only() {
        let (a, b) = (pane(1), pane(2));
        let mut state = PointerHover::default();
        moved(&mut state, hover(a, 5, NONE), PointerButtonHold::NotHeld);
        let left = moved(&mut state, hover(b, 1, NONE), PointerButtonHold::NotHeld);
        assert_eq!(left, Some(hover(a, 5, NONE)));
        // B is now the hovered pane and owes nothing until left.
        assert_eq!(
            state.left_window(PointerButtonHold::NotHeld),
            Some(hover(b, 1, NONE))
        );
    }

    #[test]
    fn moving_onto_chrome_owes_the_pane_left() {
        let a = pane(1);
        let mut state = PointerHover::default();
        moved(&mut state, hover(a, 5, NONE), PointerButtonHold::NotHeld);
        assert_eq!(
            state.pointer_moved(None, NONE, PointerButtonHold::NotHeld),
            Some(hover(a, 5, NONE))
        );
        // Over chrome nothing is hovered, so leaving the window owes nothing.
        assert_eq!(state.left_window(PointerButtonHold::NotHeld), None);
    }

    #[test]
    fn the_leave_carries_the_modifiers_of_the_motion_that_left() {
        let (a, b) = (pane(1), pane(2));
        let mut state = PointerHover::default();
        moved(&mut state, hover(a, 5, NONE), PointerButtonHold::NotHeld);
        let left = moved(
            &mut state,
            hover(b, 1, egui::Modifiers::SHIFT),
            PointerButtonHold::NotHeld,
        )
        .map(|h| h.modifiers);
        assert_eq!(left, Some(egui::Modifiers::SHIFT));
    }

    #[test]
    fn moving_onto_chrome_carries_the_modifiers_of_that_motion() {
        let a = pane(1);
        let mut state = PointerHover::default();
        // Over the pane without Shift, then onto chrome with Shift down.
        moved(&mut state, hover(a, 5, NONE), PointerButtonHold::NotHeld);
        let left = state.pointer_moved(None, egui::Modifiers::SHIFT, PointerButtonHold::NotHeld);
        assert_eq!(left, Some(hover(a, 5, egui::Modifiers::SHIFT)));
    }

    #[test]
    fn leaving_the_window_owes_the_hovered_pane_once() {
        let a = pane(1);
        let mut state = PointerHover::default();
        moved(
            &mut state,
            hover(a, 5, egui::Modifiers::CTRL),
            PointerButtonHold::NotHeld,
        );
        assert_eq!(
            state.left_window(PointerButtonHold::NotHeld),
            Some(hover(a, 5, egui::Modifiers::CTRL))
        );
        assert_eq!(state.left_window(PointerButtonHold::NotHeld), None);
    }

    #[test]
    fn a_held_button_owes_nothing_on_a_pane_change() {
        let (a, b) = (pane(1), pane(2));
        let mut state = PointerHover::default();
        moved(&mut state, hover(a, 5, NONE), PointerButtonHold::NotHeld);
        assert_eq!(
            moved(&mut state, hover(b, 1, NONE), PointerButtonHold::Held),
            None
        );
        // The record followed the pointer, so B is owed the leave later.
        assert_eq!(
            state.pointer_moved(None, NONE, PointerButtonHold::NotHeld),
            Some(hover(b, 1, NONE))
        );
    }

    #[test]
    fn a_held_button_owes_nothing_on_a_window_leave() {
        let a = pane(1);
        let mut state = PointerHover::default();
        moved(&mut state, hover(a, 5, NONE), PointerButtonHold::NotHeld);
        assert_eq!(state.left_window(PointerButtonHold::Held), None);
        assert_eq!(state.left_window(PointerButtonHold::NotHeld), None);
    }

    // ── The send gates ────────────────────────────────────────────────

    struct Fixture {
        snap: TerminalSnapshot,
        input_tx: Sender<InputEvent>,
        input_rx: crossbeam_channel::Receiver<InputEvent>,
    }

    fn fixture(track: MouseTrack, encoding: MouseEncoding) -> Fixture {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = track;
        snap.mouse_encoding = encoding;
        Fixture {
            snap,
            input_tx,
            input_rx,
        }
    }

    fn sent(f: &Fixture) -> Vec<InputEvent> {
        f.input_rx.try_iter().collect()
    }

    fn at_pixel_9_19(modifiers: egui::Modifiers) -> PaneHover {
        PaneHover {
            pane_id: pane(1),
            position: FreminalMousePosition::new_with_pixels(1, 1, 9, 19),
            modifiers,
        }
    }

    #[test]
    fn sgr_pixels_gets_the_leave_report() {
        let f = fixture(MouseTrack::XtMseAny, MouseEncoding::SgrPixels);
        send_leave_report(
            &at_pixel_9_19(egui::Modifiers::NONE),
            PaneLife::Running,
            &f.snap,
            &f.input_tx,
        );
        let events = sent(&f);
        assert!(
            matches!(events.as_slice(), [InputEvent::PointerInput(bytes)] if bytes == b"\x1b[<288;10;20M"),
            "{events:?}"
        );
    }

    #[test]
    fn the_leave_report_follows_s8c1t_and_modifiers() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::SgrPixels);
        f.snap.s8c1t = S8c1t::EightBit;
        send_leave_report(
            &at_pixel_9_19(egui::Modifiers::SHIFT),
            PaneLife::Running,
            &f.snap,
            &f.input_tx,
        );
        let events = sent(&f);
        assert!(
            matches!(events.as_slice(), [InputEvent::PointerInput(bytes)] if bytes == b"\x9b<292;10;20M"),
            "{events:?}"
        );
    }

    #[test]
    fn sgr_pixels_without_tracking_still_gets_the_leave_report() {
        let f = fixture(MouseTrack::NoTracking, MouseEncoding::SgrPixels);
        send_leave_report(
            &at_pixel_9_19(egui::Modifiers::NONE),
            PaneLife::Running,
            &f.snap,
            &f.input_tx,
        );
        assert_eq!(sent(&f).len(), 1);
    }

    #[test]
    fn every_other_encoding_gets_nothing() {
        for encoding in [MouseEncoding::X11, MouseEncoding::Utf8, MouseEncoding::Sgr] {
            let f = fixture(MouseTrack::XtMseAny, encoding);
            send_leave_report(
                &at_pixel_9_19(egui::Modifiers::NONE),
                PaneLife::Running,
                &f.snap,
                &f.input_tx,
            );
            assert!(
                sent(&f).is_empty(),
                "{:?} must send nothing",
                f.snap.mouse_encoding
            );
        }
    }

    #[test]
    fn a_pane_whose_child_has_ended_gets_nothing() {
        for life in [PaneLife::Held, PaneLife::CloseRequested] {
            let f = fixture(MouseTrack::XtMseAny, MouseEncoding::SgrPixels);
            send_leave_report(
                &at_pixel_9_19(egui::Modifiers::NONE),
                life,
                &f.snap,
                &f.input_tx,
            );
            assert!(sent(&f).is_empty(), "{life:?} must send nothing");
        }
    }
}
