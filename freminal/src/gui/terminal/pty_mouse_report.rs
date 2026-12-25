// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The out-of-frame immediate PTY mouse-report path.
//!
//! `FreminalGui::on_pointer_moved` (in `app_impl.rs`) resolves the active
//! pane's `ViewState`, `TerminalSnapshot`, `input_tx`, and published
//! [`PanePointerReportInputs`], plus the window-owned held-button state
//! (`PerWindowState::held_pointer_button`), then delegates here to decide
//! whether an immediate PTY mouse report should be sent for this pointer
//! event, and to send it. Mirrors the rest of `gui::terminal`'s convention
//! (see `dispatch_context_menu_action`'s doc in `widget.rs`) of receiving
//! explicit parameters rather than reaching into `FreminalGui` itself, so
//! every decision here is headlessly unit-testable.
//!
//! The held-button OBSERVATION itself (`App::on_pointer_button`) lives in
//! `gui::window` now, not here — see
//! `PerWindowState::held_pointer_button`'s doc for why button identity
//! moved to window ownership while this module keeps only the per-pane
//! report-position history.
//!
//! Repaint scheduling (`App::pointer_motion_needs_repaint`) is a
//! completely separate axis, untouched by this module — see
//! `Documents/DESIGN_DECISIONS.md`, "Damage Model" / "Pointer
//! motion and PTY mouse reports are separate axes".

use crossbeam_channel::Sender;
use freminal_windowing::PointerMotionEvent;

use freminal_common::buffer_states::modes::mouse::MouseTrack;
use freminal_terminal_emulator::{io::InputEvent, snapshot::TerminalSnapshot};

use crate::gui::mouse::{
    FreminalMousePosition, PreviousMouseState, handle_pointer_button, handle_pointer_moved,
};
use crate::gui::panes::PaneLife;
use crate::gui::published_frame_state::PanePointerReportInputs;
use crate::gui::view_state::ViewState;

use super::coords::encode_egui_mouse_pos;
use super::input::send_mouse_report;
use super::reported_presses::PressReport;
use super::shift_override::{HeldPress, PressOrigin};

/// Whether `inputs`' cell dimensions
/// and pixels-per-point are safe to feed into [`encode_egui_mouse_pos`].
///
/// Zero, negative, NaN, or infinite cell dimensions would divide the
/// pointer position by zero or a non-finite value inside the cell-index
/// computation; a non-finite or non-positive `pixels_per_point` would do
/// the same to the physical-pixel computation. Rather than let either flow
/// into that conversion's own clamping fallback (designed for "a real but
/// out-of-range value", not "the geometry itself is nonsensical") and
/// silently emit a report at a bogus synthetic position, this rejects the
/// frame's published geometry outright — conservative, exactly like every
/// other early-return in [`maybe_send_immediate_motion_report`].
fn has_valid_report_geometry(inputs: &PanePointerReportInputs) -> bool {
    inputs.cell_size.x.is_finite()
        && inputs.cell_size.x > 0.0
        && inputs.cell_size.y.is_finite()
        && inputs.cell_size.y > 0.0
        && inputs.pixels_per_point.is_finite()
        && inputs.pixels_per_point > 0.0
}

/// The pointer position `pos` as the pane's program is told positions: cell
/// and physical-pixel coordinates from the pane's terminal origin, computed
/// exactly as [`maybe_send_immediate_motion_report`] computes them.
///
/// `None` when the published geometry is unusable (see
/// [`has_valid_report_geometry`]).
pub(in crate::gui) fn pointer_position_in_pane(
    report_inputs: &PanePointerReportInputs,
    pos: egui::Pos2,
) -> Option<FreminalMousePosition> {
    if !has_valid_report_geometry(report_inputs) {
        return None;
    }
    Some(encode_egui_mouse_pos(
        pos,
        (report_inputs.cell_size.x, report_inputs.cell_size.y),
        report_inputs.terminal_rect.min,
        report_inputs.pixels_per_point,
    ))
}

/// Decide whether to send an immediate PTY motion report for
/// this pointer position, and send it if so.
///
/// `report_inputs` is `None` when this pane has not yet published a
/// geometry/suppressor snapshot (no frame has rendered it yet, or the
/// active pane resolution failed upstream) — conservative: no report.
/// Every other early-return below is equally conservative and mirrors the
/// exact gates `write_input_to_terminal`'s old frame-time `PointerMoved`
/// arm applied before report delivery moved out of it:
/// scrolled-back suppression, every `InputSuppressors` field, the
/// terminal-rect containment check, `MouseTrack::NoTracking`, and invalid published geometry.
/// It also sends nothing while the Shift override owns the pointer
/// gesture (`ViewState::override_presses` for the held button, or a held press that began with
/// Shift and that the frame has not yet recorded), and nothing while the held
/// press began over window chrome: the previous frame's `report_inputs` cannot
/// yet say so, so a motion that carries a tab or menu press into the terminal
/// before the next frame would otherwise be reported.
///
/// While a button is held, a drag is reported only for a press this pane
/// reported: the held button's slot in `ViewState::reported_presses` must be
/// [`PressReport::Reported`]. The frame that handles the press records it, so
/// a press that went nowhere (a fold placeholder click, a press made while
/// scrolled back or before the tracking mode was set, one the Shift override
/// took, one reported to another pane) never has its drag reported, and a
/// motion that arrives before that frame sends nothing rather than a drag
/// ahead of its own press. Nothing is sent in those cases and the position
/// baseline is left alone; the frame that reports a press sets the baseline to
/// the press position, so the first motion after it is judged against where
/// the program last saw the pointer. A motion that arrives before the frame
/// settles the press is held in `ViewState::pending_drag_motion` (the latest
/// one only: every motion clears it first, so one that fails a gate holds
/// nothing), and [`replay_pending_drag_motion`] delivers it after the frame if
/// the press was reported, so a pointer that then stops still has its drag
/// position reported. A button released out of frame leaves its slot
/// [`PressReport::ReleasePending`], which is not `Reported`, so a quick
/// re-press cannot drag ahead of its own report either. That includes
/// `?1003`: while a button is held whose press this pane did not report, not
/// even a hover is sent; hover resumes with the release.
///
/// `held_press` is the WINDOW-owned physical button state
/// (`PerWindowState::held_pointer_button`) — see that field's doc for why
/// button identity is not tracked per-pane. It also records whether Shift was
/// down when the press began and whether it began over chrome or the
/// terminal. `None` means no button is
/// currently held, which `PreviousMouseState::new`'s `button` field
/// defaults to `Primary` for (matching its own `Default` impl) since the
/// identity is meaningless when nothing is held.
pub(in crate::gui) fn maybe_send_immediate_motion_report(
    view_state: &mut ViewState,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
    report_inputs: Option<PanePointerReportInputs>,
    held_press: Option<HeldPress>,
    motion: PointerMotionEvent,
) {
    let PointerMotionEvent { pos, modifiers } = motion;
    // The latest motion wins: whatever an earlier motion held for the frame is
    // stale now, and a motion that fails a gate below holds nothing.
    view_state.pending_drag_motion = None;
    let Some(report_inputs) = report_inputs else {
        return;
    };

    // A scrolled-back pane must not emit reports for content that is not
    // live — standard terminal-emulator behavior, mirrored from the old
    // frame-time gate (`effective_mouse_tracking` in `write_input_to_terminal`).
    if view_state.scroll_offset > 0 {
        return;
    }

    if report_inputs.any_suppressor() {
        return;
    }

    if !report_inputs.terminal_rect.contains(pos) {
        return;
    }

    if snap.mouse_tracking == MouseTrack::NoTracking {
        return;
    }

    if !has_valid_report_geometry(&report_inputs) {
        return;
    }

    // A press that began over window chrome (a tab label, the menu bar, a
    // split border, a toast) is the chrome's gesture, and stays so when the
    // pointer crosses into the terminal. The previous frame's published
    // suppressors cannot know it yet (they are set by a frame that has seen
    // the press), so the press's own recorded origin gates it here.
    if held_press.is_some_and(|held| held.origin == PressOrigin::Chrome) {
        return;
    }

    // A press the Shift override took keeps the terminal in charge of that
    // button's whole gesture, so its motion is never reported. The press is
    // recorded in `override_presses` by the frame that handles it, but a motion
    // can arrive before that frame runs: a held press that began with Shift is
    // the press the override will take, so it counts too. Only how the press
    // began matters (Shift pressed later in an ordinary drag changes nothing),
    // and only the held button's own press: another button's override press
    // does not silence this drag.
    if view_state
        .override_presses
        .owns_motion(held_press.map(|held| held.button))
        || held_press.is_some_and(|held| held.is_override_press(&snap.mouse_tracking))
    {
        return;
    }

    // The drag belongs to the pane whose program saw the press. The frame that
    // handles the press records whether this pane reported it; until then, and
    // for a press this pane did not report, the drag is not this pane's to
    // report. The baseline is left alone so the next motion after the frame is
    // judged against what the program last saw. The motion is held for that
    // frame, which delivers it only if the press turns out reported: if the
    // pointer stops here, nothing else would report this drag position.
    if held_press.is_some_and(|held| {
        view_state.reported_presses.press_of(held.button) != PressReport::Reported
    }) {
        view_state.pending_drag_motion = Some(motion);
        return;
    }

    let position = encode_egui_mouse_pos(
        pos,
        (report_inputs.cell_size.x, report_inputs.cell_size.y),
        report_inputs.terminal_rect.min,
        report_inputs.pixels_per_point,
    );

    let button = held_press.map_or(egui::PointerButton::Primary, |held| held.button);
    let button_held = held_press.is_some();

    let report = &mut view_state.immediate_mouse_report;
    // `report.position` is `None`
    // before the first observed motion in this pane — that must produce an
    // unambiguous "changed" answer even when `position` itself is the
    // cell/pixel origin, so no synthetic `(0, 0)` `PreviousMouseState` is
    // built here. See `motion_position_changed`'s doc.
    let previous = report.position.as_ref().map(|prev_position| {
        PreviousMouseState::new(button, button_held, *prev_position, modifiers)
    });
    let current = PreviousMouseState::new(button, button_held, position, modifiers);

    if let Some(bytes) = handle_pointer_moved(
        &current,
        previous.as_ref(),
        &snap.mouse_tracking,
        &snap.mouse_encoding,
        snap.s8c1t,
    ) {
        send_mouse_report(bytes, input_tx);
        report.last_reported = Some(position);
    }

    // The hover baseline moves whether or not a report went out; only a sent
    // report moves `last_reported`.
    report.position = Some(position);
}

/// Deliver the drag motion [`maybe_send_immediate_motion_report`] held for a
/// press the frame had not yet recorded, now that the frame has run.
///
/// Call it right after the pane's `write_input_to_terminal`: the press report
/// is queued on the same `input_tx` there, so the replay goes out after it and
/// the drag never precedes its own press. The motion is taken either way, and
/// delivered only if the window's button is still held and its press is now
/// [`PressReport::Reported`] (a fold placeholder press, the Shift override, a
/// release or a cleared record all leave it undelivered). Delivery re-runs
/// the hook with the held press and the frame's report inputs, so every gate
/// applies again and the baseline the press report set keeps a motion that
/// stayed in the press cell from reporting.
pub(in crate::gui) fn replay_pending_drag_motion(
    view_state: &mut ViewState,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
    report_inputs: Option<PanePointerReportInputs>,
    held_press: Option<HeldPress>,
) {
    let Some(motion) = view_state.pending_drag_motion.take() else {
        return;
    };
    let Some(held) = held_press else {
        return;
    };
    if view_state.reported_presses.press_of(held.button) != PressReport::Reported {
        return;
    }
    maybe_send_immediate_motion_report(
        view_state,
        snap,
        input_tx,
        report_inputs,
        held_press,
        motion,
    );
}

/// Send the child the release of `button`, at the last position reported to
/// it, for a press the pane reported and is now forgetting.
///
/// Built through the ordinary release encoder, so the encoding, S8C1T framing
/// and the tracking levels that send no release (X10) behave as for a real
/// release. The modifiers are none: the pane keeps no modifiers for its last
/// report, and a release with none is a valid report. Nothing is sent when the
/// pane's program has ended, tracking has since been turned off, or no
/// report was ever sent. The position is `last_reported`, not the hover
/// baseline: presence loss clears the baseline but not where the program last
/// saw the pointer.
fn send_forgotten_release(
    view_state: &ViewState,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
    pane_life: PaneLife,
    button: egui::PointerButton,
) {
    if !pane_life.accepts_reports() {
        return;
    }
    let Some(position) = view_state.immediate_mouse_report.last_reported else {
        return;
    };
    let released = PreviousMouseState::new(button, false, position, egui::Modifiers::NONE);
    if let Some(bytes) = handle_pointer_button(
        button,
        &released,
        &snap.mouse_tracking,
        &snap.mouse_encoding,
        snap.s8c1t,
    ) {
        send_mouse_report(bytes, input_tx);
    }
}

/// Forget every press the pane reported (and the drag motion held for a press
/// not yet recorded), and send the child the paired release of each, one per
/// button in a fixed order, at the last position reported to it.
///
/// For a gesture whose real release can no longer be paired: a suppressed
/// frame, window focus loss, a pane that is not shown. A press that was not
/// reported owes nothing.
pub(in crate::gui) fn release_forgotten_presses(
    view_state: &mut ViewState,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
    pane_life: PaneLife,
) {
    for button in view_state.forget_reported_presses() {
        send_forgotten_release(view_state, snap, input_tx, pane_life, button);
    }
}

/// End `button`'s record for a release that will not be reported (it landed
/// outside the pane, or in a pane that is no longer active), and send the
/// child the release it is owed at the last position reported to it. The
/// release that arrives is then unpaired and sends nothing.
pub(in crate::gui) fn release_forgotten_press(
    view_state: &mut ViewState,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
    pane_life: PaneLife,
    button: egui::PointerButton,
) {
    if view_state.reported_presses.take_release(button) == PressReport::Reported {
        send_forgotten_release(view_state, snap, input_tx, pane_life, button);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::modes::mouse::MouseEncoding;

    /// A minimal live `Receiver`/`Sender` pair plus the pieces
    /// `maybe_send_immediate_motion_report` needs, constructible headlessly
    /// (no `FreminalGui`/windowing types required).
    struct Fixture {
        view_state: ViewState,
        snap: TerminalSnapshot,
        input_tx: Sender<InputEvent>,
        input_rx: crossbeam_channel::Receiver<InputEvent>,
    }

    fn fixture(mouse_track: MouseTrack, encoding: MouseEncoding) -> Fixture {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = mouse_track;
        snap.mouse_encoding = encoding;
        Fixture {
            view_state: ViewState::new(),
            snap,
            input_tx,
            input_rx,
        }
    }

    /// A published geometry snapshot covering a 100x100 logical-point
    /// terminal area at the window origin, 8x16 cells, unity pixel scale,
    /// no suppressors active.
    fn clean_report_inputs() -> PanePointerReportInputs {
        PanePointerReportInputs {
            terminal_rect: egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(100.0, 100.0),
            ),
            cell_size: egui::vec2(8.0, 16.0),
            pixels_per_point: 1.0,
            modal_or_drag: false,
            context_menu: false,
            search_overlay: false,
            command_history: false,
            scrollbar_drag: false,
            scrollbar_hit_rect: None,
        }
    }

    fn sent_bytes(rx: &crossbeam_channel::Receiver<InputEvent>) -> Option<Vec<u8>> {
        match rx.try_recv() {
            Ok(InputEvent::PointerInput(bytes)) => Some(bytes),
            Ok(_) | Err(_) => None,
        }
    }

    // ── Conservative-fallback tests ───────────────────────────────────

    #[test]
    fn unpublished_geometry_sends_nothing() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            None,
            None,
            PointerMotionEvent {
                pos: egui::pos2(10.0, 10.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    #[test]
    fn scrolled_back_sends_nothing() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        f.view_state.scroll_offset = 1;
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            PointerMotionEvent {
                pos: egui::pos2(10.0, 10.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    #[test]
    fn each_suppressor_individually_sends_nothing() {
        for field in [
            "modal_or_drag",
            "context_menu",
            "search_overlay",
            "command_history",
            "scrollbar_drag",
        ] {
            let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
            let mut inputs = clean_report_inputs();
            match field {
                "modal_or_drag" => inputs.modal_or_drag = true,
                "context_menu" => inputs.context_menu = true,
                "search_overlay" => inputs.search_overlay = true,
                "command_history" => inputs.command_history = true,
                "scrollbar_drag" => inputs.scrollbar_drag = true,
                _ => unreachable!(),
            }
            maybe_send_immediate_motion_report(
                &mut f.view_state,
                &f.snap,
                &f.input_tx,
                Some(inputs),
                None,
                PointerMotionEvent {
                    pos: egui::pos2(10.0, 10.0),
                    modifiers: egui::Modifiers::default(),
                },
            );
            assert_eq!(
                sent_bytes(&f.input_rx),
                None,
                "suppressor {field} must block delivery"
            );
        }
    }

    #[test]
    fn position_outside_terminal_rect_sends_nothing() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            PointerMotionEvent {
                pos: egui::pos2(500.0, 500.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    #[test]
    fn no_tracking_sends_nothing() {
        let mut f = fixture(MouseTrack::NoTracking, MouseEncoding::Sgr);
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            PointerMotionEvent {
                pos: egui::pos2(10.0, 10.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    // ── Shift override ─────────────────────────────────────────────

    const SHIFT: egui::Modifiers = egui::Modifiers {
        shift: true,
        ..egui::Modifiers::NONE
    };

    /// A held press of `button` that began with `at_press` modifiers over the
    /// terminal.
    fn held(button: egui::PointerButton, at_press: egui::Modifiers) -> HeldPress {
        HeldPress::at_press(button, at_press, PressOrigin::Terminal)
    }

    /// Feed one motion at a fixed position, after the frame has recorded the
    /// held press as reported to this pane, and say whether it sent a report.
    /// Each test below then isolates the one gate it is about.
    fn motion_sends_bytes(
        f: &mut Fixture,
        held_press: Option<HeldPress>,
        modifiers: egui::Modifiers,
    ) -> bool {
        if let Some(held) = held_press {
            f.view_state
                .reported_presses
                .note_press(held.button, PressReport::Reported);
        }
        motion_sends_bytes_unrecorded(f, held_press, modifiers)
    }

    /// Feed one motion without touching `reported_presses`: the frame has not
    /// recorded the held press, or recorded it as not reported.
    fn motion_sends_bytes_unrecorded(
        f: &mut Fixture,
        held_press: Option<HeldPress>,
        modifiers: egui::Modifiers,
    ) -> bool {
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            held_press,
            PointerMotionEvent {
                pos: egui::pos2(10.0, 10.0),
                modifiers,
            },
        );
        sent_bytes(&f.input_rx).is_some()
    }

    #[test]
    fn motion_is_reported_without_an_override_press() {
        let mut f = fixture(MouseTrack::XtMseBtn, MouseEncoding::Sgr);
        assert!(motion_sends_bytes(
            &mut f,
            Some(held(egui::PointerButton::Primary, egui::Modifiers::NONE)),
            egui::Modifiers::NONE
        ));
    }

    #[test]
    fn shift_pressed_during_a_plain_drag_still_reports_motion() {
        for button in [egui::PointerButton::Primary, egui::PointerButton::Middle] {
            let mut f = fixture(MouseTrack::XtMseBtn, MouseEncoding::Sgr);
            // The press had no Shift; Shift is down only for this motion.
            assert!(
                motion_sends_bytes(&mut f, Some(held(button, egui::Modifiers::NONE)), SHIFT),
                "{button:?}"
            );
        }
    }

    #[test]
    fn motion_under_a_recorded_override_press_sends_nothing() {
        for button in [egui::PointerButton::Primary, egui::PointerButton::Middle] {
            let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
            f.view_state.override_presses.record(button);
            // Shift released mid-drag, and the window-owned held button is
            // still down: the record alone silences the report.
            assert!(
                !motion_sends_bytes(
                    &mut f,
                    Some(held(button, egui::Modifiers::NONE)),
                    egui::Modifiers::NONE
                ),
                "{button:?}"
            );
        }
    }

    #[test]
    fn another_buttons_override_press_does_not_silence_a_plain_drag() {
        // Shift+middle is held (recorded); a plain left drag runs meanwhile.
        let mut f = fixture(MouseTrack::XtMseBtn, MouseEncoding::Sgr);
        f.view_state
            .override_presses
            .record(egui::PointerButton::Middle);
        assert!(motion_sends_bytes(
            &mut f,
            Some(held(egui::PointerButton::Primary, egui::Modifiers::NONE)),
            egui::Modifiers::NONE
        ));
    }

    #[test]
    fn a_stale_record_with_no_button_held_does_not_silence_hover() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        f.view_state
            .override_presses
            .record(egui::PointerButton::Primary);
        assert!(motion_sends_bytes(&mut f, None, egui::Modifiers::NONE));
    }

    #[test]
    fn a_shift_started_press_is_silent_before_the_frame_records_it() {
        // The press arrives out of frame before the frame that records
        // `override_presses` runs; the motion in between must not be reported,
        // whether or not Shift is still down for it.
        for button in [egui::PointerButton::Primary, egui::PointerButton::Middle] {
            for now in [SHIFT, egui::Modifiers::NONE] {
                let mut f = fixture(MouseTrack::XtMseBtn, MouseEncoding::Sgr);
                assert!(
                    !motion_sends_bytes(&mut f, Some(held(button, SHIFT)), now),
                    "{button:?} with shift now {}",
                    now.shift
                );
            }
        }
    }

    // ── Press origin ───────────────────────────────────────────────

    #[test]
    fn a_press_that_began_over_chrome_is_never_reported() {
        // The chrome's gesture (a tab drag, a menu press) continues into the
        // terminal; the application must not see its motion, whatever the
        // button, tracking level or Shift.
        for tracking in [MouseTrack::XtMseBtn, MouseTrack::XtMseAny] {
            for button in [
                egui::PointerButton::Primary,
                egui::PointerButton::Secondary,
                egui::PointerButton::Middle,
            ] {
                let mut f = fixture(tracking.clone(), MouseEncoding::Sgr);
                let press = HeldPress::at_press(button, egui::Modifiers::NONE, PressOrigin::Chrome);
                assert!(
                    !motion_sends_bytes(&mut f, Some(press), egui::Modifiers::NONE),
                    "{tracking:?} {button:?}"
                );
            }
        }
    }

    #[test]
    fn a_shift_press_that_began_over_chrome_is_never_reported() {
        // Chrome takes precedence over the Shift override: the press is the
        // chrome's, not an override press, and either way nothing is sent,
        // whether or not Shift is still down for the motion.
        for tracking in [MouseTrack::XtMseBtn, MouseTrack::XtMseAny] {
            for button in [egui::PointerButton::Primary, egui::PointerButton::Middle] {
                for now in [SHIFT, egui::Modifiers::NONE] {
                    let mut f = fixture(tracking.clone(), MouseEncoding::Sgr);
                    let press = HeldPress::at_press(button, SHIFT, PressOrigin::Chrome);
                    assert!(
                        !motion_sends_bytes(&mut f, Some(press), now),
                        "{tracking:?} {button:?} with shift now {}",
                        now.shift
                    );
                }
            }
        }
    }

    #[test]
    fn a_chrome_press_leaves_the_report_baseline_alone() {
        // Nothing was reported, so the next motion after the gesture is judged
        // against the baseline from before it, not against a position the
        // application never saw.
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        let press = HeldPress::at_press(
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
            PressOrigin::Chrome,
        );
        assert!(!motion_sends_bytes(
            &mut f,
            Some(press),
            egui::Modifiers::NONE
        ));
        assert_eq!(f.view_state.immediate_mouse_report.position, None);
    }

    #[test]
    fn a_press_that_began_over_the_terminal_is_reported() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        let press = HeldPress::at_press(
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
            PressOrigin::Terminal,
        );
        assert!(motion_sends_bytes(
            &mut f,
            Some(press),
            egui::Modifiers::NONE
        ));
    }

    // ── Drag only for a press this pane reported ─────────────────────

    fn left_press() -> HeldPress {
        held(egui::PointerButton::Primary, egui::Modifiers::NONE)
    }

    #[test]
    fn a_drag_is_not_reported_for_a_press_this_pane_did_not_report() {
        // Never recorded: the press went to another pane, was a fold
        // placeholder click, was made while scrolled back, or before the
        // tracking mode was set. All leave the slot at `NotReported`.
        for tracking in [MouseTrack::XtMseBtn, MouseTrack::XtMseAny] {
            let mut f = fixture(tracking.clone(), MouseEncoding::Sgr);
            f.view_state
                .reported_presses
                .note_press(egui::PointerButton::Primary, PressReport::NotReported);
            assert!(
                !motion_sends_bytes_unrecorded(&mut f, Some(left_press()), egui::Modifiers::NONE),
                "{tracking:?}"
            );
            assert_eq!(
                f.view_state.immediate_mouse_report.position, None,
                "{tracking:?}: the baseline is left alone"
            );
        }
    }

    #[test]
    fn a_drag_is_reported_for_a_press_this_pane_reported() {
        for tracking in [MouseTrack::XtMseBtn, MouseTrack::XtMseAny] {
            let mut f = fixture(tracking.clone(), MouseEncoding::Sgr);
            assert!(
                motion_sends_bytes(&mut f, Some(left_press()), egui::Modifiers::NONE),
                "{tracking:?}"
            );
            assert!(f.view_state.immediate_mouse_report.position.is_some());
        }
    }

    #[test]
    fn only_the_held_buttons_own_press_record_counts() {
        // Middle was reported, but the held button is primary.
        let mut f = fixture(MouseTrack::XtMseBtn, MouseEncoding::Sgr);
        f.view_state
            .reported_presses
            .note_press(egui::PointerButton::Middle, PressReport::Reported);
        assert!(!motion_sends_bytes_unrecorded(
            &mut f,
            Some(left_press()),
            egui::Modifiers::NONE
        ));
    }

    #[test]
    fn a_held_press_the_frame_has_not_recorded_sends_nothing_until_it_does() {
        // The motion arrives between the press and the frame that reports it:
        // a drag now would reach the child before its own press.
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        assert!(!motion_sends_bytes_unrecorded(
            &mut f,
            Some(left_press()),
            egui::Modifiers::NONE
        ));
        assert_eq!(f.view_state.immediate_mouse_report.position, None);

        // The frame reports the press; the next motion, at the same place, is
        // judged against the untouched baseline and is sent.
        assert!(motion_sends_bytes(
            &mut f,
            Some(left_press()),
            egui::Modifiers::NONE
        ));
    }

    #[test]
    fn hover_is_not_reported_while_a_button_is_held_that_this_pane_did_not_report() {
        // Under ?1003 too: the gesture belongs to whoever took the press, and
        // hover resumes with the release.
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        assert!(!motion_sends_bytes_unrecorded(
            &mut f,
            Some(left_press()),
            egui::Modifiers::NONE
        ));
        assert!(motion_sends_bytes(&mut f, None, egui::Modifiers::NONE));
    }

    #[test]
    fn hover_is_reported_with_no_button_held() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        assert!(motion_sends_bytes(&mut f, None, egui::Modifiers::NONE));
    }

    #[test]
    fn shift_hover_with_no_button_held_is_still_reported() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        assert!(motion_sends_bytes(&mut f, None, SHIFT));
    }

    #[test]
    fn a_held_right_button_is_still_reported_whatever_shift_does() {
        let mut f = fixture(MouseTrack::XtMseBtn, MouseEncoding::Sgr);
        assert!(motion_sends_bytes(
            &mut f,
            Some(held(egui::PointerButton::Secondary, SHIFT)),
            SHIFT
        ));
    }

    // ── geometry validation ────────────────────────────────────────

    #[test]
    fn zero_cell_size_sends_nothing() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        let inputs = PanePointerReportInputs {
            cell_size: egui::vec2(0.0, 16.0),
            ..clean_report_inputs()
        };
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(inputs),
            None,
            PointerMotionEvent {
                pos: egui::pos2(10.0, 10.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    #[test]
    fn negative_cell_size_sends_nothing() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        let inputs = PanePointerReportInputs {
            cell_size: egui::vec2(8.0, -16.0),
            ..clean_report_inputs()
        };
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(inputs),
            None,
            PointerMotionEvent {
                pos: egui::pos2(10.0, 10.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    #[test]
    fn nan_cell_size_sends_nothing() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        let inputs = PanePointerReportInputs {
            cell_size: egui::vec2(f32::NAN, 16.0),
            ..clean_report_inputs()
        };
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(inputs),
            None,
            PointerMotionEvent {
                pos: egui::pos2(10.0, 10.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    #[test]
    fn infinite_cell_size_sends_nothing() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        let inputs = PanePointerReportInputs {
            cell_size: egui::vec2(f32::INFINITY, 16.0),
            ..clean_report_inputs()
        };
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(inputs),
            None,
            PointerMotionEvent {
                pos: egui::pos2(10.0, 10.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    #[test]
    fn zero_pixels_per_point_sends_nothing() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::SgrPixels);
        let inputs = PanePointerReportInputs {
            pixels_per_point: 0.0,
            ..clean_report_inputs()
        };
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(inputs),
            None,
            PointerMotionEvent {
                pos: egui::pos2(10.0, 10.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    #[test]
    fn negative_pixels_per_point_sends_nothing() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::SgrPixels);
        let inputs = PanePointerReportInputs {
            pixels_per_point: -1.0,
            ..clean_report_inputs()
        };
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(inputs),
            None,
            PointerMotionEvent {
                pos: egui::pos2(10.0, 10.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    #[test]
    fn nan_pixels_per_point_sends_nothing() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::SgrPixels);
        let inputs = PanePointerReportInputs {
            pixels_per_point: f32::NAN,
            ..clean_report_inputs()
        };
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(inputs),
            None,
            PointerMotionEvent {
                pos: egui::pos2(10.0, 10.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    #[test]
    fn infinite_pixels_per_point_sends_nothing() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::SgrPixels);
        let inputs = PanePointerReportInputs {
            pixels_per_point: f32::INFINITY,
            ..clean_report_inputs()
        };
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(inputs),
            None,
            PointerMotionEvent {
                pos: egui::pos2(10.0, 10.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    #[test]
    fn valid_geometry_with_unity_scale_still_reports() {
        // Regression guard for the geometry-validation gate itself: a
        // perfectly ordinary frame (matching `clean_report_inputs`) must
        // not be caught by the new finite/positive checks.
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            PointerMotionEvent {
                pos: egui::pos2(10.0, 10.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert!(sent_bytes(&f.input_rx).is_some());
    }

    // ── Delivery tests ─────────────────────────────────────────────────

    #[test]
    fn xtmseany_reports_plain_motion_regardless_of_button_state() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            PointerMotionEvent {
                pos: egui::pos2(16.0, 16.0), // cell (2, 1) at 8x16 cells
                modifiers: egui::Modifiers::default(),
            },
        );
        let bytes = sent_bytes(&f.input_rx).expect("XtMseAny motion must report");
        let s = std::str::from_utf8(&bytes).expect("valid UTF-8");
        // No button held: code 3 + motion bit 32 = 35, final `M` (xterm
        // `BtnCode`); cell (2+1=3, 1+1=2).
        assert_eq!(s, "\x1b[<35;3;2M");
    }

    #[test]
    fn xtmsebtn_reports_only_while_a_button_is_held() {
        let mut f = fixture(MouseTrack::XtMseBtn, MouseEncoding::Sgr);

        // No button held -> no report.
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            PointerMotionEvent {
                pos: egui::pos2(16.0, 16.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(
            sent_bytes(&f.input_rx),
            None,
            "?1002 must not report without a held button"
        );

        // Hold the primary button (as `app_impl.rs` would pass in from
        // `PerWindowState::held_pointer_button`) whose press the frame has
        // reported to this pane, then move again.
        f.view_state
            .reported_presses
            .note_press(egui::PointerButton::Primary, PressReport::Reported);
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            Some(held(egui::PointerButton::Primary, egui::Modifiers::NONE)),
            PointerMotionEvent {
                pos: egui::pos2(24.0, 16.0), // moved one cell right
                modifiers: egui::Modifiers::default(),
            },
        );
        let bytes = sent_bytes(&f.input_rx).expect("?1002 must report while a button is held");
        let s = std::str::from_utf8(&bytes).expect("valid UTF-8");
        assert!(s.starts_with("\x1b[<"), "expected SGR framing, got {s:?}");
    }

    #[test]
    fn sgr_pixels_two_sub_cell_moves_produce_two_distinct_reports_and_no_third_repeat() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::SgrPixels);

        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            PointerMotionEvent {
                pos: egui::pos2(10.0, 10.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        let first = sent_bytes(&f.input_rx).expect("first sub-cell move should report");

        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            PointerMotionEvent {
                pos: egui::pos2(11.0, 10.0), // same cell (8x16), different pixel
                modifiers: egui::Modifiers::default(),
            },
        );
        let second = sent_bytes(&f.input_rx).expect("second sub-cell move should also report");
        assert_ne!(
            first, second,
            "distinct sub-cell pixel positions must produce distinct reports"
        );

        // Repeating the exact same position produces no third report (no
        // spurious duplicate at a stationary pointer).
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            PointerMotionEvent {
                pos: egui::pos2(11.0, 10.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(
            sent_bytes(&f.input_rx),
            None,
            "an unchanged position must not produce a repeat report"
        );
    }

    // ── first motion at the origin ──────────────────────────────────

    #[test]
    fn first_motion_landing_at_the_cell_origin_still_reports() {
        // Regression: the very first call on a fresh `ViewState`
        // (`immediate_mouse_report.position == None`) landing exactly at
        // cell (0, 0) must still report -- it must not compare equal to a
        // synthetic "no previous position" baseline.
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        assert_eq!(f.view_state.immediate_mouse_report.position, None);

        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            PointerMotionEvent {
                pos: egui::pos2(0.0, 0.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        let bytes = sent_bytes(&f.input_rx)
            .expect("the first motion at the origin must report, not be suppressed");
        let s = std::str::from_utf8(&bytes).expect("valid UTF-8");
        assert_eq!(s, "\x1b[<35;1;1M");
    }

    #[test]
    fn first_motion_landing_at_the_pixel_origin_still_reports() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::SgrPixels);
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            PointerMotionEvent {
                pos: egui::pos2(0.0, 0.0),
                modifiers: egui::Modifiers::default(),
            },
        );
        let bytes = sent_bytes(&f.input_rx)
            .expect("the first pixel-granular motion at the origin must report");
        let s = std::str::from_utf8(&bytes).expect("valid UTF-8");
        assert_eq!(s, "\x1b[<35;1;1M");
    }

    // ── first report after a
    // pointer-presence-loss reset ─────────────────────────────────────

    #[test]
    fn first_report_after_reset_is_unambiguous_even_at_a_previously_reported_position() {
        // Simulates the full sequence `App::on_pointer_presence_lost`
        // exists to protect: a report goes out for position `pos`, the
        // SAME position is then a no-op (unchanged), presence is lost
        // (`ImmediateMouseReportState::reset`, as `on_pointer_presence_lost`
        // calls), and the pointer returns to the EXACT SAME `pos` — which
        // must still report, because reset cleared the baseline entirely
        // rather than merely repeating the last-known position.
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        let pos = egui::pos2(16.0, 16.0);

        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            PointerMotionEvent {
                pos,
                modifiers: egui::Modifiers::default(),
            },
        );
        assert!(
            sent_bytes(&f.input_rx).is_some(),
            "the first motion to `pos` must report"
        );

        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            PointerMotionEvent {
                pos,
                modifiers: egui::Modifiers::default(),
            },
        );
        assert_eq!(
            sent_bytes(&f.input_rx),
            None,
            "without a reset, repeating the identical position must not report again"
        );

        // Pointer presence lost — `App::on_pointer_presence_lost` would
        // call this on the active pane's `ImmediateMouseReportState`.
        f.view_state.immediate_mouse_report.reset();

        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            PointerMotionEvent {
                pos,
                modifiers: egui::Modifiers::default(),
            },
        );
        assert!(
            sent_bytes(&f.input_rx).is_some(),
            "after reset, the identical position must be treated as a fresh \
             first motion and report again -- not be compared against the \
             pre-loss baseline"
        );
    }

    // ── A mouse report is not a key event ─────────────────

    #[test]
    fn motion_report_is_sent_raw_under_kitty_report_all_keys() {
        for (flags, encoding, expected) in [
            (8, MouseEncoding::Sgr, &b"\x1b[<35;2;1M"[..]),
            (1 | 2 | 8, MouseEncoding::Sgr, b"\x1b[<35;2;1M"),
            (8, MouseEncoding::X11, b"\x1b[MC\"!"),
            (1 | 2 | 8, MouseEncoding::X11, b"\x1b[MC\"!"),
        ] {
            let mut f = fixture(MouseTrack::XtMseAny, encoding.clone());
            f.snap.kitty_keyboard_flags = flags;
            maybe_send_immediate_motion_report(
                &mut f.view_state,
                &f.snap,
                &f.input_tx,
                Some(clean_report_inputs()),
                None,
                PointerMotionEvent {
                    pos: egui::pos2(10.0, 10.0),
                    modifiers: egui::Modifiers::default(),
                },
            );
            assert_eq!(
                sent_bytes(&f.input_rx).as_deref(),
                Some(expected),
                "kitty flags {flags}, {encoding:?}"
            );
            assert_eq!(sent_bytes(&f.input_rx), None, "one message per report");
        }
    }

    // ── A drag that arrives before the press frame ───────────────────

    /// Where the press happened: cell (1, 0).
    const PRESS_POS: egui::Pos2 = egui::pos2(10.0, 10.0);
    /// A later cell on the same row: cell (7, 0).
    const DRAG_POS: egui::Pos2 = egui::pos2(60.0, 10.0);

    fn primary() -> HeldPress {
        held(egui::PointerButton::Primary, egui::Modifiers::NONE)
    }

    fn motion_to(pos: egui::Pos2) -> PointerMotionEvent {
        PointerMotionEvent {
            pos,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// A pane whose primary press has begun and whose pointer then moved to
    /// [`DRAG_POS`] before any frame recorded the press: the motion is held
    /// back, nothing is sent.
    fn drag_ahead_of_the_press_frame() -> Fixture {
        let mut f = fixture(MouseTrack::XtMseBtn, MouseEncoding::Sgr);
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            Some(primary()),
            motion_to(DRAG_POS),
        );
        assert_eq!(sent_bytes(&f.input_rx), None, "ahead of its own press");
        assert_eq!(
            f.view_state.pending_drag_motion,
            Some(motion_to(DRAG_POS)),
            "the motion is held for the frame"
        );
        f
    }

    /// What the frame that reports the press does: queue the press report and
    /// record the press, with the report baseline at the press position.
    fn frame_reports_the_press(f: &mut Fixture) {
        f.input_tx
            .send(InputEvent::PointerInput(b"PRESS".to_vec()))
            .expect("the receiver is alive");
        f.view_state
            .reported_presses
            .note_press(egui::PointerButton::Primary, PressReport::Reported);
        if let Some(position) = pointer_position_in_pane(&clean_report_inputs(), PRESS_POS) {
            f.view_state.immediate_mouse_report.note_sent(position);
        }
    }

    fn replay(f: &mut Fixture, held_press: Option<HeldPress>) {
        replay_pending_drag_motion(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            held_press,
        );
    }

    #[test]
    fn a_drag_held_for_the_press_frame_is_sent_after_the_press_report() {
        let mut f = drag_ahead_of_the_press_frame();
        frame_reports_the_press(&mut f);
        replay(&mut f, Some(primary()));

        assert_eq!(sent_bytes(&f.input_rx), Some(b"PRESS".to_vec()));
        assert_eq!(
            sent_bytes(&f.input_rx),
            Some(b"\x1b[<32;8;1M".to_vec()),
            "the drag to cell (7, 0), after its press"
        );
        assert_eq!(sent_bytes(&f.input_rx), None);
        assert_eq!(f.view_state.pending_drag_motion, None);
    }

    #[test]
    fn a_held_drag_that_stayed_in_the_press_cell_sends_nothing() {
        let mut f = fixture(MouseTrack::XtMseBtn, MouseEncoding::Sgr);
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            Some(primary()),
            motion_to(egui::pos2(11.0, 11.0)),
        );
        assert!(f.view_state.pending_drag_motion.is_some());
        frame_reports_the_press(&mut f);
        let _ = sent_bytes(&f.input_rx);
        replay(&mut f, Some(primary()));
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    #[test]
    fn a_held_drag_of_an_unreported_press_is_dropped() {
        let mut f = drag_ahead_of_the_press_frame();
        f.view_state
            .reported_presses
            .note_press(egui::PointerButton::Primary, PressReport::NotReported);
        replay(&mut f, Some(primary()));
        assert_eq!(sent_bytes(&f.input_rx), None);
        assert_eq!(f.view_state.pending_drag_motion, None);
    }

    #[test]
    fn a_held_drag_is_dropped_when_the_gesture_ended_before_the_frame() {
        // The frame saw the press and the release together, so the press is no
        // longer recorded and the button is no longer held.
        let mut f = drag_ahead_of_the_press_frame();
        replay(&mut f, None);
        assert_eq!(sent_bytes(&f.input_rx), None);
        assert_eq!(f.view_state.pending_drag_motion, None);

        // Released out of frame, the press report still owed: not a drag.
        let mut f = drag_ahead_of_the_press_frame();
        f.view_state
            .reported_presses
            .note_press(egui::PointerButton::Primary, PressReport::ReleasePending);
        replay(&mut f, Some(primary()));
        assert_eq!(sent_bytes(&f.input_rx), None);
        assert_eq!(f.view_state.pending_drag_motion, None);
    }

    #[test]
    fn a_held_drag_is_replaced_by_a_later_motion_that_left_the_terminal() {
        let mut f = drag_ahead_of_the_press_frame();
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            Some(primary()),
            motion_to(egui::pos2(500.0, 500.0)),
        );
        assert_eq!(f.view_state.pending_drag_motion, None);
        frame_reports_the_press(&mut f);
        let _ = sent_bytes(&f.input_rx);
        replay(&mut f, Some(primary()));
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    #[test]
    fn only_the_latest_held_drag_is_sent() {
        let mut f = drag_ahead_of_the_press_frame();
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            Some(primary()),
            motion_to(egui::pos2(90.0, 10.0)),
        );
        frame_reports_the_press(&mut f);
        let _ = sent_bytes(&f.input_rx);
        replay(&mut f, Some(primary()));
        assert_eq!(
            sent_bytes(&f.input_rx),
            Some(b"\x1b[<32;12;1M".to_vec()),
            "cell (11, 0), the last motion, not cell (7, 0)"
        );
        assert_eq!(sent_bytes(&f.input_rx), None);
    }

    #[test]
    fn forgetting_the_presses_drops_a_held_drag() {
        let mut f = drag_ahead_of_the_press_frame();
        release_forgotten_presses(&mut f.view_state, &f.snap, &f.input_tx, PaneLife::Running);
        assert_eq!(f.view_state.pending_drag_motion, None);
    }

    // ── The release owed for a forgotten press ───────────────────────

    /// A pane that reported a press at [`PRESS_POS`] (cell (1, 0)).
    fn pane_holding(buttons: &[egui::PointerButton], f: &mut Fixture) {
        for button in buttons {
            f.view_state
                .reported_presses
                .note_press(*button, PressReport::Reported);
        }
        if let Some(position) = pointer_position_in_pane(&clean_report_inputs(), PRESS_POS) {
            f.view_state.immediate_mouse_report.note_sent(position);
        }
    }

    fn forget_all(f: &mut Fixture) {
        release_forgotten_presses(&mut f.view_state, &f.snap, &f.input_tx, PaneLife::Running);
    }

    fn drain(f: &Fixture) -> Vec<Vec<u8>> {
        std::iter::from_fn(|| sent_bytes(&f.input_rx)).collect()
    }

    #[test]
    fn a_forgotten_press_is_released_at_the_last_reported_position_in_sgr() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        pane_holding(&[egui::PointerButton::Primary], &mut f);
        forget_all(&mut f);
        assert_eq!(drain(&f), vec![b"\x1b[<0;2;1m".to_vec()]);
        assert!(f.view_state.reported_presses.is_empty());
    }

    #[test]
    fn a_forgotten_press_is_released_in_the_legacy_encoding() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::X11);
        pane_holding(&[egui::PointerButton::Primary], &mut f);
        forget_all(&mut f);
        // Legacy release is button 3 (32 + 3 = '#'); cell (1, 0) is
        // column 32 + 2 = '"' and row 32 + 1 = '!'.
        assert_eq!(drain(&f), vec![b"\x1b[M#\"!".to_vec()]);
    }

    #[test]
    fn each_forgotten_button_gets_its_own_release_in_a_fixed_order() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        pane_holding(
            &[
                egui::PointerButton::Middle,
                egui::PointerButton::Primary,
                egui::PointerButton::Secondary,
            ],
            &mut f,
        );
        f.view_state
            .reported_presses
            .note_release_pending(egui::PointerButton::Secondary);
        forget_all(&mut f);
        assert_eq!(
            drain(&f),
            vec![
                b"\x1b[<0;2;1m".to_vec(),
                b"\x1b[<2;2;1m".to_vec(),
                b"\x1b[<1;2;1m".to_vec(),
            ]
        );
    }

    #[test]
    fn a_press_that_was_not_reported_is_not_released() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        pane_holding(&[], &mut f);
        f.view_state
            .reported_presses
            .note_press(egui::PointerButton::Primary, PressReport::NotReported);
        forget_all(&mut f);
        assert_eq!(drain(&f), Vec::<Vec<u8>>::new());
    }

    #[test]
    fn nothing_is_sent_when_tracking_was_turned_off_meanwhile() {
        let mut f = fixture(MouseTrack::NoTracking, MouseEncoding::Sgr);
        pane_holding(&[egui::PointerButton::Primary], &mut f);
        forget_all(&mut f);
        assert_eq!(drain(&f), Vec::<Vec<u8>>::new());
        assert!(f.view_state.reported_presses.is_empty(), "still forgotten");
    }

    #[test]
    fn x10_sends_no_release() {
        let mut f = fixture(MouseTrack::XtMsex10, MouseEncoding::X11);
        pane_holding(&[egui::PointerButton::Primary], &mut f);
        forget_all(&mut f);
        assert_eq!(drain(&f), Vec::<Vec<u8>>::new());
    }

    #[test]
    fn nothing_is_sent_to_a_program_that_has_exited_or_when_no_position_was_reported() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        pane_holding(&[egui::PointerButton::Primary], &mut f);
        release_forgotten_presses(&mut f.view_state, &f.snap, &f.input_tx, PaneLife::Held);
        assert_eq!(drain(&f), Vec::<Vec<u8>>::new());
        assert!(f.view_state.reported_presses.is_empty());

        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        f.view_state
            .reported_presses
            .note_press(egui::PointerButton::Primary, PressReport::Reported);
        forget_all(&mut f);
        assert_eq!(drain(&f), Vec::<Vec<u8>>::new());
        assert!(f.view_state.reported_presses.is_empty());
    }

    /// A pane holding a reported press at cell (1, 0) that was then dragged to
    /// cell (7, 0), the drag report drained.
    fn pane_dragged_to_a_second_cell() -> Fixture {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        pane_holding(&[egui::PointerButton::Primary], &mut f);
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            Some(primary()),
            motion_to(DRAG_POS),
        );
        assert_eq!(drain(&f), vec![b"\x1b[<32;8;1M".to_vec()]);
        f
    }

    #[test]
    fn a_forgotten_press_is_released_at_the_drag_cell_after_presence_loss() {
        let mut f = pane_dragged_to_a_second_cell();
        // The pointer leaves the pane: the hover baseline goes, the program's
        // last-seen position does not.
        f.view_state.immediate_mouse_report.reset();
        forget_all(&mut f);
        assert_eq!(drain(&f), vec![b"\x1b[<0;8;1m".to_vec()]);
        assert!(f.view_state.reported_presses.is_empty());
    }

    #[test]
    fn a_single_forgotten_release_is_at_the_drag_cell_after_presence_loss() {
        let mut f = pane_dragged_to_a_second_cell();
        f.view_state.immediate_mouse_report.reset();
        release_forgotten_press(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            PaneLife::Running,
            egui::PointerButton::Primary,
        );
        assert_eq!(drain(&f), vec![b"\x1b[<0;8;1m".to_vec()]);
    }

    #[test]
    fn the_first_hover_after_presence_loss_is_still_reported_at_the_same_cell() {
        let mut f = pane_dragged_to_a_second_cell();
        f.view_state.immediate_mouse_report.reset();
        // The press is gone (released); hover resumes at the very cell the
        // program last saw.
        f.view_state.reported_presses.clear();
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            motion_to(DRAG_POS),
        );
        assert_eq!(drain(&f), vec![b"\x1b[<35;8;1M".to_vec()]);
    }

    #[test]
    fn only_a_sent_report_moves_the_last_reported_position() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        assert_eq!(f.view_state.immediate_mouse_report.last_reported, None);

        // A motion that sends: both move.
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            motion_to(PRESS_POS),
        );
        assert_eq!(drain(&f).len(), 1);
        let first = pointer_position_in_pane(&clean_report_inputs(), PRESS_POS);
        assert_eq!(f.view_state.immediate_mouse_report.last_reported, first);

        // The same position again sends nothing; a no-send leaves it alone.
        f.view_state.immediate_mouse_report.last_reported = None;
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            motion_to(PRESS_POS),
        );
        assert_eq!(drain(&f), Vec::<Vec<u8>>::new());
        assert_eq!(f.view_state.immediate_mouse_report.last_reported, None);
        assert_eq!(f.view_state.immediate_mouse_report.position, first);

        // A motion to a new cell sends and moves it.
        maybe_send_immediate_motion_report(
            &mut f.view_state,
            &f.snap,
            &f.input_tx,
            Some(clean_report_inputs()),
            None,
            motion_to(DRAG_POS),
        );
        assert_eq!(drain(&f).len(), 1);
        assert_eq!(
            f.view_state.immediate_mouse_report.last_reported,
            pointer_position_in_pane(&clean_report_inputs(), DRAG_POS)
        );
    }

    #[test]
    fn a_single_forgotten_release_sends_only_that_buttons_release_once() {
        let mut f = fixture(MouseTrack::XtMseAny, MouseEncoding::Sgr);
        pane_holding(
            &[egui::PointerButton::Primary, egui::PointerButton::Middle],
            &mut f,
        );
        for _ in 0..2 {
            release_forgotten_press(
                &mut f.view_state,
                &f.snap,
                &f.input_tx,
                PaneLife::Running,
                egui::PointerButton::Primary,
            );
        }
        assert_eq!(drain(&f), vec![b"\x1b[<0;2;1m".to_vec()]);
        assert_eq!(
            f.view_state
                .reported_presses
                .press_of(egui::PointerButton::Middle),
            PressReport::Reported,
            "another button is untouched"
        );
    }
}
