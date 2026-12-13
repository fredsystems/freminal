// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Middle-click paste of the PRIMARY selection: the policy that gates it and
//! the request a pane's input raises.
//!
//! A middle press pastes PRIMARY only when the terminal keeps the press (see
//! [`MiddleClickPolicy::request_for`]). The input path
//! (`write_input_to_terminal`) raises a [`MiddleClickPasteRequest`]; the app,
//! which owns the window handle, focuses the pane and starts the read.

use egui::{Modifiers, PointerButton};
use freminal_common::buffer_states::modes::mouse::MouseTrack;
use freminal_common::selection_policy::MiddleClickPaste;

use super::primary_selection::PrimarySupport;
use super::shift_override::override_takes_press;

/// The two things that decide whether a middle press pastes PRIMARY: the
/// user's `[selection] middle_click_paste` choice and whether the clipboard
/// has a PRIMARY selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MiddleClickPolicy {
    /// The configured policy.
    pub paste: MiddleClickPaste,
    /// What the clipboard supports.
    pub support: PrimarySupport,
}

impl MiddleClickPolicy {
    /// A policy that never pastes, for tests that have no PRIMARY to read.
    #[cfg(test)]
    pub const DISABLED: Self = Self {
        paste: MiddleClickPaste::Disabled,
        support: PrimarySupport::Unavailable,
    };

    /// Whether a middle press asks for a paste, for a press made with
    /// `modifiers` while `tracking` is in force.
    ///
    /// The paste is the terminal's own press, so it needs the press to be one
    /// the terminal keeps: reporting is off (including a scrolled-back or held
    /// pane, which treat it as off), or Shift took the press from the
    /// application. A press that is reported to the application is the
    /// application's, and nothing is pasted. The policy must also be enabled
    /// and PRIMARY supported.
    pub(super) const fn request_for(
        self,
        modifiers: Modifiers,
        tracking: &MouseTrack,
    ) -> MiddleClickPasteRequest {
        let enabled = matches!(
            (self.paste, self.support),
            (MiddleClickPaste::Enabled, PrimarySupport::Available)
        );
        let kept_by_terminal = override_takes_press(PointerButton::Middle, modifiers, tracking)
            || matches!(tracking, MouseTrack::NoTracking | MouseTrack::Query(_));
        if enabled && kept_by_terminal {
            MiddleClickPasteRequest::Requested
        } else {
            MiddleClickPasteRequest::NotRequested
        }
    }
}

/// Whether a pane's input this frame asked for the PRIMARY selection to be
/// pasted into it (a middle press the terminal keeps).
///
/// The caller owns the window handle, so it focuses the pane and starts the
/// read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MiddleClickPasteRequest {
    /// No paste was asked for.
    #[default]
    NotRequested,
    /// A middle press asked for a paste.
    Requested,
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIFT: Modifiers = Modifiers {
        shift: true,
        ..Modifiers::NONE
    };

    const ENABLED: MiddleClickPolicy = MiddleClickPolicy {
        paste: MiddleClickPaste::Enabled,
        support: PrimarySupport::Available,
    };

    #[test]
    fn exactly_the_kept_presses_of_an_enabled_supported_policy_request_a_paste() {
        let policies = [
            ("enabled and available", ENABLED),
            (
                "enabled, unavailable",
                MiddleClickPolicy {
                    paste: MiddleClickPaste::Enabled,
                    support: PrimarySupport::Unavailable,
                },
            ),
            (
                "disabled, available",
                MiddleClickPolicy {
                    paste: MiddleClickPaste::Disabled,
                    support: PrimarySupport::Available,
                },
            ),
            ("disabled, unavailable", MiddleClickPolicy::DISABLED),
        ];
        let trackings = [
            ("none", MouseTrack::NoTracking),
            ("query", MouseTrack::Query(1000)),
            ("x10", MouseTrack::XtMsex10),
            ("x11", MouseTrack::XtMseX11),
            ("button", MouseTrack::XtMseBtn),
            ("any", MouseTrack::XtMseAny),
        ];
        let presses = [("plain", Modifiers::NONE), ("shift", SHIFT)];

        let mut requested = Vec::new();
        for (policy_name, policy) in policies {
            for (tracking_name, tracking) in &trackings {
                for (press_name, modifiers) in presses {
                    if policy.request_for(modifiers, tracking) == MiddleClickPasteRequest::Requested
                    {
                        requested.push((policy_name, *tracking_name, press_name));
                    }
                }
            }
        }

        assert_eq!(
            requested,
            [
                ("enabled and available", "none", "plain"),
                ("enabled and available", "none", "shift"),
                ("enabled and available", "query", "plain"),
                ("enabled and available", "query", "shift"),
                ("enabled and available", "x10", "shift"),
                ("enabled and available", "x11", "shift"),
                ("enabled and available", "button", "shift"),
                ("enabled and available", "any", "shift"),
            ]
        );
    }
}
