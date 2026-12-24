// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The X11/Wayland PRIMARY selection policies, as named states.
//!
//! The `[selection]` config section stores them as TOML booleans, which is the
//! file format. Everything that carries the value past the config -- the GUI
//! widget and any signature it reaches -- uses these enums instead, so a call
//! site reads `PrimaryOnSelect::Enabled` rather than a bare `true`.

use crate::config::SelectionConfig;

/// Whether finishing a text selection also publishes it as the PRIMARY
/// selection (select-to-copy).
///
/// PRIMARY exists on X11 and Wayland only; on macOS and Windows the policy is
/// accepted and ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrimaryOnSelect {
    /// A finished selection is also published as PRIMARY.
    #[default]
    Enabled,
    /// A finished selection leaves PRIMARY alone.
    Disabled,
}

impl PrimaryOnSelect {
    /// The policy named by the `[selection] primary_on_select` key.
    #[must_use]
    pub const fn from_config(selection: &SelectionConfig) -> Self {
        if selection.primary_on_select {
            Self::Enabled
        } else {
            Self::Disabled
        }
    }
}

/// Whether a middle-click pastes the PRIMARY selection into the terminal.
///
/// PRIMARY exists on X11 and Wayland only; on macOS and Windows the policy is
/// accepted and ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MiddleClickPaste {
    /// A middle-click pastes the PRIMARY selection.
    #[default]
    Enabled,
    /// A middle-click is not treated as a paste.
    Disabled,
}

impl MiddleClickPaste {
    /// The policy named by the `[selection] middle_click_paste` key.
    #[must_use]
    pub const fn from_config(selection: &SelectionConfig) -> Self {
        if selection.middle_click_paste {
            Self::Enabled
        } else {
            Self::Disabled
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_enabled() {
        assert_eq!(PrimaryOnSelect::default(), PrimaryOnSelect::Enabled);
        assert_eq!(MiddleClickPaste::default(), MiddleClickPaste::Enabled);
    }

    #[test]
    fn primary_on_select_follows_its_own_key_only() {
        let on = SelectionConfig {
            primary_on_select: true,
            middle_click_paste: false,
            ..SelectionConfig::default()
        };
        let off = SelectionConfig {
            primary_on_select: false,
            middle_click_paste: true,
            ..SelectionConfig::default()
        };
        assert_eq!(PrimaryOnSelect::from_config(&on), PrimaryOnSelect::Enabled);
        assert_eq!(
            PrimaryOnSelect::from_config(&off),
            PrimaryOnSelect::Disabled
        );
    }

    #[test]
    fn middle_click_paste_follows_its_own_key_only() {
        let on = SelectionConfig {
            primary_on_select: false,
            middle_click_paste: true,
            ..SelectionConfig::default()
        };
        let off = SelectionConfig {
            primary_on_select: true,
            middle_click_paste: false,
            ..SelectionConfig::default()
        };
        assert_eq!(
            MiddleClickPaste::from_config(&on),
            MiddleClickPaste::Enabled
        );
        assert_eq!(
            MiddleClickPaste::from_config(&off),
            MiddleClickPaste::Disabled
        );
    }

    #[test]
    fn default_config_maps_to_enabled_policies() {
        let selection = SelectionConfig::default();
        assert_eq!(
            PrimaryOnSelect::from_config(&selection),
            PrimaryOnSelect::Enabled
        );
        assert_eq!(
            MiddleClickPaste::from_config(&selection),
            MiddleClickPaste::Enabled
        );
    }
}
