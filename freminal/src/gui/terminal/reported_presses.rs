// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which button presses this pane reported to its child.
//!
//! A release is reported only for a press the pane reported. Every pane
//! receives the same pointer events, so without the record a release would
//! reach the child with no press before it whenever the press began somewhere
//! else: on chrome over the terminal (a toast, the menu bar), during a
//! suppressed frame, in another pane, while scrolled back, before reporting was
//! turned on, or as the Shift+right-click escape hatch (only its press is
//! withheld).
//!
//! The record also says which releases the child is owed when the pane has to
//! forget a press it reported: the paired release is sent at that moment (see
//! `pty_mouse_report::release_forgotten_presses`), so the program never sees a
//! button left down.

use egui::PointerButton;

/// Whether one button's press was reported to the child.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::gui) enum PressReport {
    /// The press was encoded and sent; its release is owed.
    Reported,
    /// The press was reported and the button has since been released out of
    /// frame; the frame still owes the child that release. The gesture is
    /// over, so a drag is no longer reported for it, which keeps a motion
    /// between a release and a quick re-press of the same button from being
    /// sent ahead of the new press's report.
    ReleasePending,
    /// The press was not reported, or none was seen; its release is not owed.
    #[default]
    NotReported,
}

/// The presses this pane has reported and not yet seen released, one slot per
/// button that can be reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::gui) struct ReportedPresses {
    primary: PressReport,
    secondary: PressReport,
    middle: PressReport,
    extra1: PressReport,
    extra2: PressReport,
}

impl ReportedPresses {
    const fn slot(&mut self, button: PointerButton) -> &mut PressReport {
        match button {
            PointerButton::Primary => &mut self.primary,
            PointerButton::Secondary => &mut self.secondary,
            PointerButton::Middle => &mut self.middle,
            PointerButton::Extra1 => &mut self.extra1,
            PointerButton::Extra2 => &mut self.extra2,
        }
    }

    /// Record the outcome of a press of `button`. An unreported press also
    /// replaces a stale record whose release never arrived.
    pub(in crate::gui) const fn note_press(&mut self, button: PointerButton, report: PressReport) {
        *self.slot(button) = report;
    }

    /// Whether the press of `button` was reported to the child and is still
    /// down, without changing the record.
    pub(in crate::gui) const fn press_of(self, button: PointerButton) -> PressReport {
        match button {
            PointerButton::Primary => self.primary,
            PointerButton::Secondary => self.secondary,
            PointerButton::Middle => self.middle,
            PointerButton::Extra1 => self.extra1,
            PointerButton::Extra2 => self.extra2,
        }
    }

    /// Whether no press is recorded as reported.
    pub(in crate::gui) fn is_empty(self) -> bool {
        self == Self::default()
    }

    /// Whether the release of `button` is owed to the child (a pending release
    /// counts, and is returned as [`PressReport::Reported`]). Clears the
    /// record: the gesture is over either way.
    #[must_use]
    pub(in crate::gui) const fn take_release(&mut self, button: PointerButton) -> PressReport {
        let slot = self.slot(button);
        let report = match *slot {
            PressReport::Reported | PressReport::ReleasePending => PressReport::Reported,
            PressReport::NotReported => PressReport::NotReported,
        };
        *slot = PressReport::NotReported;
        report
    }

    /// Note that `button` was released out of frame: a reported press becomes
    /// [`PressReport::ReleasePending`] (the release stays owed, the drag stops).
    /// Any other record is left as it is.
    pub(in crate::gui) const fn note_release_pending(&mut self, button: PointerButton) {
        let slot = self.slot(button);
        if matches!(*slot, PressReport::Reported) {
            *slot = PressReport::ReleasePending;
        }
    }

    /// Forget every record, for a gesture whose release can no longer be
    /// paired: the pane was suppressed for a frame, or the window lost focus.
    pub(in crate::gui) const fn clear(&mut self) {
        *self = Self {
            primary: PressReport::NotReported,
            secondary: PressReport::NotReported,
            middle: PressReport::NotReported,
            extra1: PressReport::NotReported,
            extra2: PressReport::NotReported,
        };
    }

    /// Forget every record and return the buttons whose release the child was
    /// still owed (a pending release counts), in the fixed order primary,
    /// secondary, middle, extra 1, extra 2. The caller owes the child each
    /// release now, because the real one can no longer be paired.
    #[must_use]
    pub(in crate::gui) const fn take_owed(&mut self) -> OwedReleases {
        let owed = [
            owes_release(self.primary, PointerButton::Primary),
            owes_release(self.secondary, PointerButton::Secondary),
            owes_release(self.middle, PointerButton::Middle),
            owes_release(self.extra1, PointerButton::Extra1),
            owes_release(self.extra2, PointerButton::Extra2),
        ];
        self.clear();
        OwedReleases(owed)
    }
}

/// `button` when `report` leaves its release owed to the child.
const fn owes_release(report: PressReport, button: PointerButton) -> Option<PointerButton> {
    match report {
        PressReport::Reported | PressReport::ReleasePending => Some(button),
        PressReport::NotReported => None,
    }
}

/// The buttons whose release a pane that forgot its records still owes the
/// child, in a fixed order. See [`ReportedPresses::take_owed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) struct OwedReleases([Option<PointerButton>; 5]);

impl IntoIterator for OwedReleases {
    type Item = PointerButton;
    type IntoIter = std::iter::Flatten<std::array::IntoIter<Option<PointerButton>, 5>>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [PointerButton; 5] = [
        PointerButton::Primary,
        PointerButton::Secondary,
        PointerButton::Middle,
        PointerButton::Extra1,
        PointerButton::Extra2,
    ];

    #[test]
    fn a_release_with_no_press_is_not_owed() {
        let mut held = ReportedPresses::default();
        for button in ALL {
            assert_eq!(held.take_release(button), PressReport::NotReported);
        }
    }

    #[test]
    fn a_reported_press_owes_one_release() {
        for button in ALL {
            let mut held = ReportedPresses::default();
            held.note_press(button, PressReport::Reported);
            assert_eq!(
                held.take_release(button),
                PressReport::Reported,
                "{button:?}"
            );
            assert_eq!(
                held.take_release(button),
                PressReport::NotReported,
                "{button:?} is owed once"
            );
        }
    }

    #[test]
    fn buttons_are_independent() {
        let mut held = ReportedPresses::default();
        held.note_press(PointerButton::Primary, PressReport::Reported);
        held.note_press(PointerButton::Middle, PressReport::Reported);
        assert_eq!(
            held.take_release(PointerButton::Secondary),
            PressReport::NotReported
        );
        assert_eq!(
            held.take_release(PointerButton::Middle),
            PressReport::Reported
        );
        assert_eq!(
            held.take_release(PointerButton::Primary),
            PressReport::Reported
        );
    }

    #[test]
    fn an_unreported_press_drops_a_stale_record() {
        let mut held = ReportedPresses::default();
        held.note_press(PointerButton::Primary, PressReport::Reported);
        held.note_press(PointerButton::Primary, PressReport::NotReported);
        assert_eq!(
            held.take_release(PointerButton::Primary),
            PressReport::NotReported
        );
    }

    #[test]
    fn press_of_reads_without_clearing() {
        let mut held = ReportedPresses::default();
        for button in ALL {
            assert_eq!(held.press_of(button), PressReport::NotReported);
            held.note_press(button, PressReport::Reported);
            assert_eq!(held.press_of(button), PressReport::Reported);
            assert_eq!(held.press_of(button), PressReport::Reported, "{button:?}");
        }
    }

    #[test]
    fn take_owed_returns_reported_and_pending_buttons_in_a_fixed_order_and_clears() {
        let mut held = ReportedPresses::default();
        held.note_press(PointerButton::Extra2, PressReport::Reported);
        held.note_press(PointerButton::Middle, PressReport::Reported);
        held.note_release_pending(PointerButton::Middle);
        held.note_press(PointerButton::Primary, PressReport::Reported);
        held.note_press(PointerButton::Secondary, PressReport::NotReported);
        let owed: Vec<PointerButton> = held.take_owed().into_iter().collect();
        assert_eq!(
            owed,
            vec![
                PointerButton::Primary,
                PointerButton::Middle,
                PointerButton::Extra2
            ]
        );
        assert!(held.is_empty());
        assert_eq!(held.take_owed().into_iter().count(), 0);
    }

    #[test]
    fn is_empty_tracks_any_reported_press() {
        let mut held = ReportedPresses::default();
        assert!(held.is_empty());
        held.note_press(PointerButton::Extra2, PressReport::Reported);
        assert!(!held.is_empty());
        held.clear();
        assert!(held.is_empty());
    }

    #[test]
    fn a_pending_release_is_still_owed_once() {
        for button in ALL {
            let mut held = ReportedPresses::default();
            held.note_press(button, PressReport::Reported);
            held.note_release_pending(button);
            assert_eq!(held.press_of(button), PressReport::ReleasePending);
            assert_eq!(
                held.take_release(button),
                PressReport::Reported,
                "{button:?}"
            );
            assert_eq!(held.take_release(button), PressReport::NotReported);
        }
    }

    #[test]
    fn note_release_pending_only_moves_a_reported_press() {
        let mut held = ReportedPresses::default();
        held.note_release_pending(PointerButton::Primary);
        assert!(held.is_empty(), "no record stays no record");
        held.note_press(PointerButton::Middle, PressReport::Reported);
        held.note_release_pending(PointerButton::Primary);
        assert_eq!(
            held.press_of(PointerButton::Middle),
            PressReport::Reported,
            "another button is untouched"
        );
    }

    #[test]
    fn a_new_press_overwrites_a_pending_release() {
        let mut held = ReportedPresses::default();
        held.note_press(PointerButton::Primary, PressReport::Reported);
        held.note_release_pending(PointerButton::Primary);
        held.note_press(PointerButton::Primary, PressReport::NotReported);
        assert_eq!(
            held.take_release(PointerButton::Primary),
            PressReport::NotReported
        );
        held.note_press(PointerButton::Primary, PressReport::Reported);
        held.note_release_pending(PointerButton::Primary);
        held.note_press(PointerButton::Primary, PressReport::Reported);
        assert_eq!(held.press_of(PointerButton::Primary), PressReport::Reported);
    }

    #[test]
    fn clear_and_is_empty_cover_a_pending_release() {
        let mut held = ReportedPresses::default();
        held.note_press(PointerButton::Primary, PressReport::Reported);
        held.note_release_pending(PointerButton::Primary);
        assert!(!held.is_empty());

        held.note_press(PointerButton::Primary, PressReport::Reported);
        held.note_release_pending(PointerButton::Primary);
        held.clear();
        assert!(held.is_empty());
    }

    #[test]
    fn clear_forgets_every_press() {
        let mut held = ReportedPresses::default();
        for button in ALL {
            held.note_press(button, PressReport::Reported);
        }
        held.clear();
        assert_eq!(held, ReportedPresses::default());
    }
}
