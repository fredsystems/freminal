// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The ligature mode the user chose for one pane by hand, over what the pane
//! is configured to show.
//!
//! The toggle lives as long as its pane does and is never written anywhere:
//! not to the config, a layout or a saved session. What a pane is configured
//! to show is not held or looked up here; every method is handed it.

use super::ligature_shaping::LigatureShaping;

/// The manual override of one pane's ligature mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum LigatureToggle {
    /// The pane shows what it is configured to show.
    #[default]
    FollowConfig,
    /// The pane shows this, whatever it is configured to show.
    Set(LigatureShaping),
}

impl LigatureToggle {
    /// The mode the pane shows where it is configured to show `configured`.
    pub(super) const fn shown(self, configured: LigatureShaping) -> LigatureShaping {
        match self {
            Self::FollowConfig => configured,
            Self::Set(mode) => mode,
        }
    }

    /// Show the opposite of what the pane shows now, where it is configured to
    /// show `configured`. Arriving at the configured mode leaves nothing
    /// overridden, so the pane follows later changes again.
    pub(super) fn toggle(&mut self, configured: LigatureShaping) {
        let opposite = match self.shown(configured) {
            LigatureShaping::Enabled => LigatureShaping::Disabled,
            LigatureShaping::Disabled => LigatureShaping::Enabled,
        };
        *self = if opposite == configured {
            Self::FollowConfig
        } else {
            Self::Set(opposite)
        };
    }

    /// The pane's configured mode was committed as `after` where it was
    /// `before`. A different one replaces the user's choice.
    pub(super) fn configured_changed(&mut self, before: LigatureShaping, after: LigatureShaping) {
        if before != after {
            *self = Self::FollowConfig;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LigatureShaping, LigatureToggle};

    const ON: LigatureShaping = LigatureShaping::Enabled;
    const OFF: LigatureShaping = LigatureShaping::Disabled;
    const MODES: [LigatureShaping; 2] = [ON, OFF];
    const TOGGLES: [LigatureToggle; 3] = [
        LigatureToggle::FollowConfig,
        LigatureToggle::Set(ON),
        LigatureToggle::Set(OFF),
    ];

    #[test]
    fn a_new_toggle_shows_the_configured_mode() {
        for configured in MODES {
            assert_eq!(LigatureToggle::default().shown(configured), configured);
        }
    }

    #[test]
    fn a_set_toggle_shows_its_own_mode() {
        for configured in MODES {
            for mode in MODES {
                assert_eq!(LigatureToggle::Set(mode).shown(configured), mode);
            }
        }
    }

    // Covers the states a preview leaves behind, where the configured mode
    // has moved to what the toggle already shows.
    #[test]
    fn toggling_always_changes_what_is_shown_and_overrides_only_when_needed() {
        for configured in MODES {
            for before in TOGGLES {
                let mut toggle = before;
                toggle.toggle(configured);
                let shown = toggle.shown(configured);
                assert_ne!(shown, before.shown(configured), "{before:?} {configured:?}");
                assert_eq!(
                    toggle == LigatureToggle::FollowConfig,
                    shown == configured,
                    "{before:?} {configured:?}: {toggle:?}"
                );
            }
        }
    }

    #[test]
    fn toggling_twice_returns_to_following_the_config() {
        for configured in MODES {
            let mut toggle = LigatureToggle::FollowConfig;
            toggle.toggle(configured);
            assert_ne!(toggle, LigatureToggle::FollowConfig, "{configured:?}");
            toggle.toggle(configured);
            assert_eq!(toggle, LigatureToggle::FollowConfig, "{configured:?}");
        }
    }

    #[test]
    fn only_a_changed_configured_mode_drops_the_choice() {
        for before in MODES {
            for after in MODES {
                for set in TOGGLES {
                    let mut toggle = set;
                    toggle.configured_changed(before, after);
                    let expected = if before == after {
                        set
                    } else {
                        LigatureToggle::FollowConfig
                    };
                    assert_eq!(toggle, expected, "{set:?}: {before:?} to {after:?}");
                }
            }
        }
    }
}
