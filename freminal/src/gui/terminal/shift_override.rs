// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The Shift override: terminal-owned mouse presses while reporting is on.
//!
//! When an application turns mouse reporting on, the terminal normally hands it
//! every button press and release. Holding Shift while pressing the left or
//! middle button takes that press back for the terminal: the left button selects
//! text and the middle button is the terminal's own (paste). That is the
//! convention xterm, kitty, `WezTerm` and most other terminals follow.
//!
//! A press is decided once, at the press ([`route_pointer_button`]), and the
//! decision is remembered in `ViewState::override_presses` so its release, and
//! the motion between, follow the same decision whether or not Shift is still
//! held. Nothing about an override press, its drag or its release is reported.
//! The left and middle buttons are remembered independently, so each release
//! pairs with its own press.
//!
//! The record also covers a left click that only focuses an inactive pane: that
//! press is never reported, Shift or not, so the drag and release that follow
//! it, once the pane is active, are the terminal's too.
//!
//! The out-of-frame motion path decides before the frame has recorded the
//! press, so the window-owned held-button state also remembers whether Shift was
//! down when the press began, and whether the press began over the terminal or
//! over window chrome and, over the terminal, which pane ([`HeldPress`],
//! [`PressOrigin`]).

use egui::{Modifiers, PointerButton};
use freminal_common::buffer_states::modes::mouse::MouseTrack;

use crate::gui::panes::PaneId;

/// Which half of a button's press/release pair an event is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum ButtonPhase {
    /// The button went down.
    Press,
    /// The button came up.
    Release,
}

impl ButtonPhase {
    /// The phase egui's `pressed` flag names, converted where it enters the
    /// terminal input code.
    pub(in crate::gui) const fn from_pressed(pressed: bool) -> Self {
        if pressed { Self::Press } else { Self::Release }
    }
}

/// How the terminal handles one pointer-button event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum ButtonRoute {
    /// The ordinary path: reported to the application when reporting is on,
    /// handled by the terminal when it is off.
    Normal,
    /// The Shift override takes this press: the terminal handles it and nothing
    /// is reported.
    OverridePress,
    /// The release of a press the override took: the terminal handles it
    /// (it ends the selection) and nothing is reported.
    OverrideRelease,
}

/// Whether `tracking` makes the terminal report button events to the
/// application. A mode query is not a tracking level.
const fn tracking_reports_buttons(tracking: &MouseTrack) -> bool {
    matches!(
        tracking,
        MouseTrack::XtMsex10 | MouseTrack::XtMseX11 | MouseTrack::XtMseBtn | MouseTrack::XtMseAny
    )
}

/// Whether the override would take a press of `button` made with `modifiers`
/// while `tracking` is in force. Only the left and middle buttons can be taken:
/// the right button's Shift escape (the context menu) is its own path.
pub(in crate::gui) const fn override_takes_press(
    button: PointerButton,
    modifiers: Modifiers,
    tracking: &MouseTrack,
) -> bool {
    modifiers.shift
        && tracking_reports_buttons(tracking)
        && matches!(button, PointerButton::Primary | PointerButton::Middle)
}

/// Whether Shift was down when a button went down. Decided at the press and
/// never revised: pressing Shift later in a drag does not change it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PressShift {
    /// Shift was down at the press.
    Held,
    /// Shift was not down at the press.
    #[default]
    NotHeld,
}

impl PressShift {
    /// The state the modifiers at a press name.
    #[must_use]
    pub const fn from_modifiers(modifiers: Modifiers) -> Self {
        if modifiers.shift {
            Self::Held
        } else {
            Self::NotHeld
        }
    }
}

/// What was under the pointer when a button went down. Decided at the press
/// and never revised: a gesture that begins on window chrome (a tab, the menu
/// bar, a split border, a toast) belongs to that chrome for its whole length,
/// even once the pointer has moved over the terminal.
///
/// A chrome origin takes precedence over the Shift override: a Shift+primary
/// (or Shift+middle) press that begins on chrome is the chrome's, so it is
/// never reported and never treated as an override press.
///
/// A terminal press also names the pane it began in, when that is known: the
/// press was delivered to that pane's program only, so the drag that follows
/// belongs to that pane even if another pane becomes active mid-press. Chrome
/// has no pane, so the pane exists only on the terminal origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressOrigin {
    /// The press began over the terminal, or where the pointer was is not
    /// known. An unknown position counts as the terminal so that a press the
    /// window never saw a motion for keeps the terminal's ordinary handling.
    /// The payload is the pane the pointer was over at the press, `None` when
    /// that is unknown (no pane was resolvable under the pointer).
    Terminal(Option<PaneId>),
    /// The press began over window chrome.
    Chrome,
}

impl PressOrigin {
    /// Whether the drag of a press with this origin belongs to some pane
    /// other than `pane`. An unknown press pane belongs to no other pane, and
    /// chrome is decided separately.
    #[must_use]
    pub fn belongs_to_another_pane(self, pane: PaneId) -> bool {
        matches!(self, Self::Terminal(Some(began_in)) if began_in != pane)
    }
}

/// A button that is physically down, and how its press began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldPress {
    /// The button that is down.
    pub button: PointerButton,
    /// Whether Shift was down when it went down.
    pub shift: PressShift,
    /// What was under the pointer when it went down.
    pub origin: PressOrigin,
}

impl HeldPress {
    /// A press of `button` made with `modifiers` that began over `origin`.
    #[must_use]
    pub const fn at_press(
        button: PointerButton,
        modifiers: Modifiers,
        origin: PressOrigin,
    ) -> Self {
        Self {
            button,
            shift: PressShift::from_modifiers(modifiers),
            origin,
        }
    }

    /// Whether the Shift override takes (or took) this press while `tracking`
    /// is in force. It looks only at how the press began, never at the Shift
    /// state now.
    #[must_use]
    pub const fn is_override_press(self, tracking: &MouseTrack) -> bool {
        let modifiers = match self.shift {
            PressShift::Held => Modifiers::SHIFT,
            PressShift::NotHeld => Modifiers::NONE,
        };
        override_takes_press(self.button, modifiers, tracking)
    }
}

/// Whether one button's press is currently held by the override.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverrideState {
    /// The override holds no press of this button.
    #[default]
    Idle,
    /// The override took this button's press and its release has not arrived.
    Down,
}

/// The presses the terminal holds instead of the application (taken by the
/// Shift override, or a click that only focused the pane), one state per button
/// it can take.
/// Left and middle are independent, so overlapping presses each pair with
/// their own release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OverridePresses {
    primary: OverrideState,
    middle: OverrideState,
}

impl OverridePresses {
    /// The state slot for `button`; the other buttons cannot be overridden.
    const fn slot(&mut self, button: PointerButton) -> Option<&mut OverrideState> {
        match button {
            PointerButton::Primary => Some(&mut self.primary),
            PointerButton::Middle => Some(&mut self.middle),
            _ => None,
        }
    }

    /// Whether the override holds a press of `button`.
    #[must_use]
    pub const fn contains(self, button: PointerButton) -> bool {
        matches!(
            match button {
                PointerButton::Primary => self.primary,
                PointerButton::Middle => self.middle,
                _ => OverrideState::Idle,
            },
            OverrideState::Down
        )
    }

    /// Whether the override holds any press.
    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(self.primary, OverrideState::Down) || matches!(self.middle, OverrideState::Down)
    }

    /// Record that the override took a press of `button`.
    pub const fn record(&mut self, button: PointerButton) {
        if let Some(slot) = self.slot(button) {
            *slot = OverrideState::Down;
        }
    }

    /// Forget the override's press of `button`, if it holds one.
    pub const fn release(&mut self, button: PointerButton) {
        if let Some(slot) = self.slot(button) {
            *slot = OverrideState::Idle;
        }
    }

    /// Forget every press the override holds. For a gesture whose releases can
    /// no longer arrive: the pane was suppressed for a frame, or the window
    /// lost focus.
    pub const fn clear(&mut self) {
        *self = Self {
            primary: OverrideState::Idle,
            middle: OverrideState::Idle,
        };
    }

    /// Whether motion made while `held` is down belongs to the override, so it
    /// is never reported. Only the held button's own record counts: a press of
    /// another button held at the same time does not silence this one, and
    /// with no button down a record is stale and silences nothing.
    #[must_use]
    pub const fn owns_motion(self, held: Option<PointerButton>) -> bool {
        match held {
            Some(button) => self.contains(button),
            None => false,
        }
    }
}

/// Decide how to handle one pointer-button event, keeping `override_presses`
/// (the presses the override took that are still down) up to date.
///
/// - A release of a recorded button is [`ButtonRoute::OverrideRelease`] and
///   clears that button's record, whatever Shift or the tracking mode is by then.
/// - A press the override takes is [`ButtonRoute::OverridePress`] and is
///   recorded against its own button.
/// - Any other press is [`ButtonRoute::Normal`]. If it is of a recorded button,
///   the record is stale (its release never arrived) and is dropped, so this
///   press's release is not mistaken for the override's.
/// - Any other release is [`ButtonRoute::Normal`].
pub(in crate::gui) const fn route_pointer_button(
    override_presses: &mut OverridePresses,
    button: PointerButton,
    phase: ButtonPhase,
    modifiers: Modifiers,
    tracking: &MouseTrack,
) -> ButtonRoute {
    match phase {
        ButtonPhase::Release if override_presses.contains(button) => {
            override_presses.release(button);
            ButtonRoute::OverrideRelease
        }
        ButtonPhase::Release => ButtonRoute::Normal,
        ButtonPhase::Press if override_takes_press(button, modifiers, tracking) => {
            override_presses.record(button);
            ButtonRoute::OverridePress
        }
        ButtonPhase::Press => {
            override_presses.release(button);
            ButtonRoute::Normal
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIFT: Modifiers = Modifiers {
        shift: true,
        ..Modifiers::NONE
    };

    fn presses(buttons: &[PointerButton]) -> OverridePresses {
        let mut held = OverridePresses::default();
        for button in buttons {
            held.record(*button);
        }
        held
    }

    fn route(
        override_presses: &mut OverridePresses,
        button: PointerButton,
        phase: ButtonPhase,
        modifiers: Modifiers,
        tracking: &MouseTrack,
    ) -> ButtonRoute {
        route_pointer_button(override_presses, button, phase, modifiers, tracking)
    }

    #[test]
    fn shift_left_and_middle_presses_are_taken_while_reporting() {
        for button in [PointerButton::Primary, PointerButton::Middle] {
            for tracking in [
                MouseTrack::XtMsex10,
                MouseTrack::XtMseX11,
                MouseTrack::XtMseBtn,
                MouseTrack::XtMseAny,
            ] {
                let mut held = OverridePresses::default();
                assert_eq!(
                    route(&mut held, button, ButtonPhase::Press, SHIFT, &tracking),
                    ButtonRoute::OverridePress,
                    "{button:?} under {tracking:?}"
                );
                assert!(held.contains(button));
            }
        }
    }

    #[test]
    fn presses_without_shift_are_normal_and_record_nothing() {
        let mut held = OverridePresses::default();
        for button in [PointerButton::Primary, PointerButton::Middle] {
            assert_eq!(
                route(
                    &mut held,
                    button,
                    ButtonPhase::Press,
                    Modifiers::NONE,
                    &MouseTrack::XtMseAny
                ),
                ButtonRoute::Normal
            );
        }
        assert!(!held.is_active());
    }

    #[test]
    fn right_and_extra_buttons_are_never_taken() {
        for button in [
            PointerButton::Secondary,
            PointerButton::Extra1,
            PointerButton::Extra2,
        ] {
            let mut held = OverridePresses::default();
            assert_eq!(
                route(
                    &mut held,
                    button,
                    ButtonPhase::Press,
                    SHIFT,
                    &MouseTrack::XtMseAny
                ),
                ButtonRoute::Normal,
                "{button:?}"
            );
            assert!(!held.is_active());
        }
    }

    #[test]
    fn nothing_is_taken_while_reporting_is_off() {
        for tracking in [MouseTrack::NoTracking, MouseTrack::Query(1000)] {
            let mut held = OverridePresses::default();
            assert_eq!(
                route(
                    &mut held,
                    PointerButton::Primary,
                    ButtonPhase::Press,
                    SHIFT,
                    &tracking
                ),
                ButtonRoute::Normal,
                "{tracking:?}"
            );
            assert!(!held.is_active());
        }
    }

    #[test]
    fn release_of_the_recorded_button_is_the_overrides_without_shift() {
        let mut held = presses(&[PointerButton::Primary]);
        assert_eq!(
            route(
                &mut held,
                PointerButton::Primary,
                ButtonPhase::Release,
                Modifiers::NONE,
                &MouseTrack::XtMseAny
            ),
            ButtonRoute::OverrideRelease
        );
        assert!(!held.is_active());
    }

    #[test]
    fn release_of_the_recorded_button_is_the_overrides_after_reporting_stops() {
        let mut held = presses(&[PointerButton::Middle]);
        assert_eq!(
            route(
                &mut held,
                PointerButton::Middle,
                ButtonPhase::Release,
                SHIFT,
                &MouseTrack::NoTracking
            ),
            ButtonRoute::OverrideRelease
        );
        assert!(!held.is_active());
    }

    #[test]
    fn release_of_another_button_is_normal_and_keeps_the_record() {
        let mut held = presses(&[PointerButton::Primary]);
        assert_eq!(
            route(
                &mut held,
                PointerButton::Secondary,
                ButtonPhase::Release,
                Modifiers::NONE,
                &MouseTrack::XtMseAny
            ),
            ButtonRoute::Normal
        );
        assert!(held.contains(PointerButton::Primary));
    }

    #[test]
    fn release_with_nothing_recorded_is_normal() {
        let mut held = OverridePresses::default();
        assert_eq!(
            route(
                &mut held,
                PointerButton::Primary,
                ButtonPhase::Release,
                SHIFT,
                &MouseTrack::XtMseAny
            ),
            ButtonRoute::Normal
        );
    }

    #[test]
    fn a_plain_press_of_the_recorded_button_drops_the_stale_record() {
        let mut held = presses(&[PointerButton::Primary]);
        assert_eq!(
            route(
                &mut held,
                PointerButton::Primary,
                ButtonPhase::Press,
                Modifiers::NONE,
                &MouseTrack::XtMseAny
            ),
            ButtonRoute::Normal
        );
        assert!(!held.is_active());
        // Its release is therefore reported with its press.
        assert_eq!(
            route(
                &mut held,
                PointerButton::Primary,
                ButtonPhase::Release,
                Modifiers::NONE,
                &MouseTrack::XtMseAny
            ),
            ButtonRoute::Normal
        );
    }

    #[test]
    fn a_plain_press_of_another_button_keeps_the_record() {
        let mut held = presses(&[PointerButton::Primary]);
        let _ = route(
            &mut held,
            PointerButton::Secondary,
            ButtonPhase::Press,
            Modifiers::NONE,
            &MouseTrack::XtMseAny,
        );
        assert!(held.contains(PointerButton::Primary));
    }

    #[test]
    fn override_takes_press_matches_the_route() {
        assert!(override_takes_press(
            PointerButton::Primary,
            SHIFT,
            &MouseTrack::XtMseBtn
        ));
        assert!(!override_takes_press(
            PointerButton::Primary,
            Modifiers::NONE,
            &MouseTrack::XtMseBtn
        ));
        assert!(!override_takes_press(
            PointerButton::Secondary,
            SHIFT,
            &MouseTrack::XtMseBtn
        ));
        assert!(!override_takes_press(
            PointerButton::Primary,
            SHIFT,
            &MouseTrack::NoTracking
        ));
    }

    #[test]
    fn overlapping_override_presses_each_pair_with_their_own_release() {
        let mut held = OverridePresses::default();
        let tracking = MouseTrack::XtMseAny;
        assert_eq!(
            route(
                &mut held,
                PointerButton::Primary,
                ButtonPhase::Press,
                SHIFT,
                &tracking
            ),
            ButtonRoute::OverridePress
        );
        assert_eq!(
            route(
                &mut held,
                PointerButton::Middle,
                ButtonPhase::Press,
                SHIFT,
                &tracking
            ),
            ButtonRoute::OverridePress
        );
        assert_eq!(
            route(
                &mut held,
                PointerButton::Middle,
                ButtonPhase::Release,
                Modifiers::NONE,
                &tracking
            ),
            ButtonRoute::OverrideRelease
        );
        assert!(held.is_active(), "left is still held");
        assert!(held.contains(PointerButton::Primary));
        assert_eq!(
            route(
                &mut held,
                PointerButton::Primary,
                ButtonPhase::Release,
                Modifiers::NONE,
                &tracking
            ),
            ButtonRoute::OverrideRelease
        );
        assert!(!held.is_active());
    }

    #[test]
    fn motion_belongs_to_the_override_only_through_the_held_buttons_own_record() {
        let held = presses(&[PointerButton::Middle]);
        assert!(held.owns_motion(Some(PointerButton::Middle)));
        assert!(
            !held.owns_motion(Some(PointerButton::Primary)),
            "another button's drag is not the override's"
        );
        assert!(
            !held.owns_motion(None),
            "a record with no button down is stale"
        );
        assert!(!OverridePresses::default().owns_motion(Some(PointerButton::Primary)));
    }

    #[test]
    fn clear_forgets_every_press() {
        let mut held = presses(&[PointerButton::Primary, PointerButton::Middle]);
        held.clear();
        assert!(!held.is_active());
    }

    #[test]
    fn only_left_and_middle_can_be_recorded() {
        let mut held = OverridePresses::default();
        for button in [
            PointerButton::Secondary,
            PointerButton::Extra1,
            PointerButton::Extra2,
        ] {
            held.record(button);
            assert!(!held.contains(button));
        }
        assert!(!held.is_active());
    }

    #[test]
    fn a_held_press_remembers_shift_at_the_press_only() {
        let tracking = MouseTrack::XtMseBtn;
        let shifted =
            HeldPress::at_press(PointerButton::Primary, SHIFT, PressOrigin::Terminal(None));
        assert_eq!(shifted.shift, PressShift::Held);
        assert!(shifted.is_override_press(&tracking));
        assert!(!shifted.is_override_press(&MouseTrack::NoTracking));

        let plain = HeldPress::at_press(
            PointerButton::Primary,
            Modifiers::NONE,
            PressOrigin::Terminal(None),
        );
        assert_eq!(plain.shift, PressShift::NotHeld);
        assert!(!plain.is_override_press(&tracking));

        let right =
            HeldPress::at_press(PointerButton::Secondary, SHIFT, PressOrigin::Terminal(None));
        assert!(!right.is_override_press(&tracking));
    }

    #[test]
    fn a_press_belongs_to_another_pane_only_when_its_pane_is_known_and_differs() {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(1);
        let (a, b) = (ids.next_id(), ids.next_id());
        assert!(PressOrigin::Terminal(Some(a)).belongs_to_another_pane(b));
        assert!(!PressOrigin::Terminal(Some(a)).belongs_to_another_pane(a));
        assert!(!PressOrigin::Terminal(None).belongs_to_another_pane(a));
        assert!(!PressOrigin::Chrome.belongs_to_another_pane(a));
    }

    #[test]
    fn button_phase_follows_the_pressed_flag() {
        assert_eq!(ButtonPhase::from_pressed(true), ButtonPhase::Press);
        assert_eq!(ButtonPhase::from_pressed(false), ButtonPhase::Release);
    }
}
