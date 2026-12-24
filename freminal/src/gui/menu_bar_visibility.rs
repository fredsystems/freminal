// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Whether the menu bar is drawn, and the session-only override of that.
//!
//! `ui.hide_menu_bar` in the config is the persisted default. The bound
//! `ToggleMenuBar` key changes the bar for the running session only, and
//! the override lives here, in [`MenuBarSessionOverride`], deliberately
//! outside [`Config`](freminal_common::config::Config): the Settings modal
//! clones the live config into its draft when it opens and saves that draft
//! on Apply, so anything stored in the config would be written to
//! `config.toml` by an unrelated Apply, and would be reverted by a preview
//! of a draft that predates the toggle.
//!
//! Semantics:
//!
//! - [`MenuBarSessionOverride::FollowConfig`] (the initial state): the bar
//!   follows `ui.hide_menu_bar`.
//! - [`MenuBarSessionOverride::Set`]: the bar shows or hides as set, whatever
//!   the config says.
//! - The toggle flips the *effective* visibility and records it as `Set`.
//! - Any change to the configured `ui.hide_menu_bar` clears the override, so
//!   an explicit settings decision wins over an earlier key press. That covers
//!   a Settings preview that changes the "Hide Menu Bar" checkbox (which the
//!   later Apply commits, and which a Cancel reverts without restoring the
//!   override) and a reload from disk or an Apply that carries a different
//!   value. A preview, Apply or reload that leaves the value as it was keeps
//!   the override.

use freminal_common::config::UiConfig;

use super::FreminalGui;

/// Whether the menu bar is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuBarVisibility {
    /// The bar is drawn.
    Shown,
    /// The bar is not drawn.
    Hidden,
}

impl MenuBarVisibility {
    /// The visibility `ui.hide_menu_bar` asks for.
    pub(super) const fn of_config(ui: &UiConfig) -> Self {
        if ui.hide_menu_bar {
            Self::Hidden
        } else {
            Self::Shown
        }
    }

    /// The other visibility.
    pub(super) const fn toggled(self) -> Self {
        match self {
            Self::Shown => Self::Hidden,
            Self::Hidden => Self::Shown,
        }
    }
}

/// The session-only override of the configured menu bar visibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum MenuBarSessionOverride {
    /// No override: the bar follows `ui.hide_menu_bar`.
    #[default]
    FollowConfig,
    /// The bar has this visibility for the rest of the session, or until the
    /// configured `ui.hide_menu_bar` changes.
    Set(MenuBarVisibility),
}

impl MenuBarSessionOverride {
    /// The visibility to draw: the override when set, else the configured one.
    pub(super) const fn resolve(self, ui: &UiConfig) -> MenuBarVisibility {
        match self {
            Self::FollowConfig => MenuBarVisibility::of_config(ui),
            Self::Set(visibility) => visibility,
        }
    }

    /// The override after a `ToggleMenuBar` press: the opposite of what is
    /// drawn now.
    pub(super) const fn toggled(self, ui: &UiConfig) -> Self {
        Self::Set(self.resolve(ui).toggled())
    }
}

impl FreminalGui {
    /// Whether the menu bar is drawn this frame: the session override when
    /// one is set, else `ui.hide_menu_bar`.
    pub(super) const fn menu_bar_visibility(&self) -> MenuBarVisibility {
        self.menu_bar_override.resolve(&self.config.ui)
    }

    /// Apply a `ToggleMenuBar` key press: flip the visible state for this
    /// session. Neither the live config nor the Settings preview baseline is
    /// touched, so the toggle is never saved and a Settings draft that
    /// predates it does not undo it.
    pub(super) const fn toggle_menu_bar(&mut self) {
        self.menu_bar_override = self.menu_bar_override.toggled(&self.config.ui);
    }

    /// Write a changed *configured* menu bar visibility (a Settings preview)
    /// into the live config and drop the session override, so the user's
    /// explicit setting takes effect.
    pub(super) const fn set_configured_menu_bar(&mut self, visibility: MenuBarVisibility) {
        self.config.ui.hide_menu_bar = matches!(visibility, MenuBarVisibility::Hidden);
        self.menu_bar_override = MenuBarSessionOverride::FollowConfig;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::settings::SettingsModal;
    use crate::gui::test_support::gui_with_windows;
    use crate::gui::visual_preview::VisualPreview;
    use freminal_common::buffer_states::modes::theme::ColorScheme;
    use freminal_common::config::Config;

    fn config_hiding(visibility: MenuBarVisibility) -> Config {
        Config {
            ui: ui_hiding(visibility),
            ..Config::default()
        }
    }

    fn ui_hiding(visibility: MenuBarVisibility) -> UiConfig {
        UiConfig {
            hide_menu_bar: visibility == MenuBarVisibility::Hidden,
            ..UiConfig::default()
        }
    }

    #[test]
    fn follow_config_resolves_to_the_configured_visibility() {
        for visibility in [MenuBarVisibility::Shown, MenuBarVisibility::Hidden] {
            assert_eq!(
                MenuBarSessionOverride::FollowConfig.resolve(&ui_hiding(visibility)),
                visibility
            );
        }
    }

    #[test]
    fn a_set_override_wins_over_the_configured_visibility() {
        for configured in [MenuBarVisibility::Shown, MenuBarVisibility::Hidden] {
            for set in [MenuBarVisibility::Shown, MenuBarVisibility::Hidden] {
                assert_eq!(
                    MenuBarSessionOverride::Set(set).resolve(&ui_hiding(configured)),
                    set
                );
            }
        }
    }

    #[test]
    fn toggling_flips_the_effective_visibility() {
        let ui = ui_hiding(MenuBarVisibility::Shown);
        let once = MenuBarSessionOverride::FollowConfig.toggled(&ui);
        assert_eq!(once.resolve(&ui), MenuBarVisibility::Hidden);
        let twice = once.toggled(&ui);
        assert_eq!(twice.resolve(&ui), MenuBarVisibility::Shown);
    }

    #[test]
    fn the_render_path_reads_the_override_combined_with_the_config() {
        let (mut gui, _panes) = gui_with_windows(&config_hiding(MenuBarVisibility::Shown), &[1]);
        assert_eq!(gui.menu_bar_visibility(), MenuBarVisibility::Shown);

        gui.toggle_menu_bar();
        assert_eq!(gui.menu_bar_visibility(), MenuBarVisibility::Hidden);
        assert!(
            !gui.config.ui.hide_menu_bar,
            "the toggle leaves the live config alone"
        );

        gui.toggle_menu_bar();
        assert_eq!(gui.menu_bar_visibility(), MenuBarVisibility::Shown);
    }

    #[test]
    fn a_toggle_while_settings_is_open_is_not_reverted_by_a_later_preview() {
        let (mut gui, _panes) = gui_with_windows(&config_hiding(MenuBarVisibility::Shown), &[1]);
        let mut modal = SettingsModal::new(None);
        modal.open(&gui.config, Vec::new(), ColorScheme::Light);

        gui.toggle_menu_bar();

        // The draft predates the toggle; previewing it reports no menu bar
        // change, so nothing rewrites the toggled state.
        let diff = VisualPreview::from_config(modal.applied_config(), ColorScheme::Light)
            .diff_from(&gui.applied_preview);
        assert_eq!(diff.hide_menu_bar, None);
        assert_eq!(gui.menu_bar_visibility(), MenuBarVisibility::Hidden);
    }

    #[test]
    fn changing_the_configured_value_through_settings_clears_the_override() {
        let (mut gui, _panes) = gui_with_windows(&config_hiding(MenuBarVisibility::Shown), &[1]);
        gui.toggle_menu_bar();
        assert_eq!(gui.menu_bar_visibility(), MenuBarVisibility::Hidden);

        gui.set_configured_menu_bar(MenuBarVisibility::Hidden);

        assert!(gui.config.ui.hide_menu_bar);
        assert_eq!(gui.menu_bar_override, MenuBarSessionOverride::FollowConfig);

        // The user unticks the setting again: the bar follows it.
        gui.set_configured_menu_bar(MenuBarVisibility::Shown);
        assert_eq!(gui.menu_bar_visibility(), MenuBarVisibility::Shown);
    }
}
