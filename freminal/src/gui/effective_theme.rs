// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The theme a window actually shows: the palette and colour scheme that
//! `[theme]` resolves to under the window's operating-system preference.

use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::config::ThemeConfig;
use freminal_common::themes::{self, ThemePalette};

/// The operating system's colour-scheme preference from the GUI's stored
/// `os_dark_mode` flag (what egui reports). The one place that flag becomes
/// a [`ColorScheme`].
pub(super) const fn os_color_scheme(os_dark_mode: bool) -> ColorScheme {
    if os_dark_mode {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    }
}

/// The palette and colour scheme a window shows.
///
/// With `[theme] mode = "dark"` or `"light"` that mode decides both; with
/// `"auto"` the operating system's preference does.
#[derive(Debug, Clone, Copy)]
pub(super) struct EffectiveTheme {
    /// The active palette (`dark_name` or `light_name`).
    pub(super) palette: &'static ThemePalette,
    /// The effective colour scheme (`CSI ? 996 n`, `?2031`).
    pub(super) color_scheme: ColorScheme,
}

impl EffectiveTheme {
    /// Resolve `theme` under the operating system's `os_preference`.
    pub(super) fn resolve(theme: &ThemeConfig, os_preference: ColorScheme) -> Self {
        let os_is_dark = os_preference == ColorScheme::Dark;
        Self {
            palette: themes::by_slug(theme.active_slug(os_is_dark))
                .unwrap_or(&themes::CATPPUCCIN_MOCHA),
            color_scheme: theme.mode.color_scheme(os_preference),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::EffectiveTheme;
    use freminal_common::buffer_states::modes::theme::ColorScheme;
    use freminal_common::config::{ThemeConfig, ThemeMode};

    #[test]
    fn auto_follows_the_os_and_the_fixed_modes_do_not() {
        let cases = [
            (
                ThemeMode::Auto,
                ColorScheme::Dark,
                "Catppuccin Mocha",
                ColorScheme::Dark,
            ),
            (
                ThemeMode::Auto,
                ColorScheme::Light,
                "Catppuccin Latte",
                ColorScheme::Light,
            ),
            (
                ThemeMode::Dark,
                ColorScheme::Light,
                "Catppuccin Mocha",
                ColorScheme::Dark,
            ),
            (
                ThemeMode::Light,
                ColorScheme::Dark,
                "Catppuccin Latte",
                ColorScheme::Light,
            ),
        ];
        for (mode, os, palette, scheme) in cases {
            let theme = ThemeConfig {
                mode,
                ..ThemeConfig::default()
            };
            let resolved = EffectiveTheme::resolve(&theme, os);
            assert_eq!(resolved.palette.name, palette, "{mode:?}/{os:?}");
            assert_eq!(resolved.color_scheme, scheme, "{mode:?}/{os:?}");
        }
    }
}
