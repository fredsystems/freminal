// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The theme a window actually shows: the palette and colour scheme that
//! `[theme]` resolves to under the window's operating-system preference.
//! `[theme]` may name a built-in theme or a custom one.

use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::config::Config;
use freminal_common::themes::{self, SharedTheme};

/// The palette and colour scheme a window shows.
///
/// With `[theme] mode = "dark"` or `"light"` that mode decides both; with
/// `"auto"` the operating system's preference does.
#[derive(Debug, Clone)]
pub(super) struct EffectiveTheme {
    /// The active palette (`dark_name` or `light_name`).
    pub(super) palette: SharedTheme,
    /// The effective colour scheme (`CSI ? 996 n`, `?2031`).
    pub(super) color_scheme: ColorScheme,
}

impl EffectiveTheme {
    /// Resolve `config`'s theme under the operating system's `os_preference`.
    pub(super) fn resolve(config: &Config, os_preference: ColorScheme) -> Self {
        let theme = &config.theme;
        Self {
            palette: config
                .custom_themes
                .resolve(theme.active_slug(os_preference))
                .unwrap_or_else(|| (&themes::CATPPUCCIN_MOCHA).into()),
            color_scheme: theme.mode.color_scheme(os_preference),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::EffectiveTheme;
    use freminal_common::buffer_states::modes::theme::ColorScheme;
    use freminal_common::config::{Config, ThemeConfig, ThemeMode};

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
            let config = Config {
                theme: ThemeConfig {
                    mode,
                    ..ThemeConfig::default()
                },
                ..Config::default()
            };
            let resolved = EffectiveTheme::resolve(&config, os);
            assert_eq!(resolved.palette.name, palette, "{mode:?}/{os:?}");
            assert_eq!(resolved.color_scheme, scheme, "{mode:?}/{os:?}");
        }
    }
}
