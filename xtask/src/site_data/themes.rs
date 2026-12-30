// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `themes.json`: the built-in colour themes.
//!
//! Read from [`freminal_common::themes`], the same table the application
//! loads its themes from, so the site's swatches are the colours freminal
//! draws.

use freminal_common::themes::{all_themes, ThemePalette, DEFAULT_THEME};

use super::output;

/// Every built-in theme in the order `all_themes()` lists them (alphabetical
/// by display name).
pub(super) fn themes() -> Vec<output::Theme> {
    all_themes().iter().map(|palette| theme(palette)).collect()
}

/// One palette as its published shape.
fn theme(palette: &ThemePalette) -> output::Theme {
    output::Theme {
        slug: palette.slug.to_string(),
        name: palette.name.to_string(),
        default: palette.slug == DEFAULT_THEME.slug,
        foreground: hex(palette.foreground),
        background: hex(palette.background),
        cursor: hex(palette.cursor),
        cursor_text: hex(palette.cursor_text),
        selection_bg: hex(palette.selection_bg),
        selection_fg: hex(palette.selection_fg),
        ansi: palette.ansi.iter().copied().map(hex).collect(),
    }
}

/// A colour as lowercase `#rrggbb`.
fn hex((red, green, blue): (u8, u8, u8)) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_hex_colour(text: &str) -> bool {
        text.len() == 7
            && text.starts_with('#')
            && text[1..]
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    }

    #[test]
    fn exports_every_theme_with_sixteen_ansi_colours() {
        let themes = themes();

        assert_eq!(themes.len(), 27);
        for theme in &themes {
            assert_eq!(theme.ansi.len(), 16, "{} ANSI colours", theme.slug);
        }
    }

    #[test]
    fn follows_the_order_of_the_theme_table() {
        let exported: Vec<String> = themes().into_iter().map(|theme| theme.slug).collect();
        let table: Vec<&str> = all_themes().iter().map(|palette| &*palette.slug).collect();

        assert_eq!(exported, table);
    }

    #[test]
    fn every_colour_is_lowercase_rrggbb() {
        for theme in themes() {
            let colours = [
                &theme.foreground,
                &theme.background,
                &theme.cursor,
                &theme.cursor_text,
                &theme.selection_bg,
                &theme.selection_fg,
            ]
            .into_iter()
            .chain(&theme.ansi);
            for colour in colours {
                assert!(is_hex_colour(colour), "{}: {colour:?}", theme.slug);
            }
        }
    }

    #[test]
    fn exactly_the_default_theme_is_marked_default() {
        let themes = themes();

        let defaults: Vec<&str> = themes
            .iter()
            .filter(|theme| theme.default)
            .map(|theme| theme.slug.as_str())
            .collect();

        assert_eq!(defaults, std::slice::from_ref(&DEFAULT_THEME.slug));
    }

    #[test]
    fn slugs_and_names_are_unique() {
        let themes = themes();
        let mut slugs: Vec<&str> = themes.iter().map(|theme| theme.slug.as_str()).collect();
        let mut names: Vec<&str> = themes.iter().map(|theme| theme.name.as_str()).collect();
        slugs.sort_unstable();
        slugs.dedup();
        names.sort_unstable();
        names.dedup();

        assert_eq!(slugs.len(), themes.len());
        assert_eq!(names.len(), themes.len());
    }

    #[test]
    fn colours_are_the_palette_values() {
        let themes = themes();
        let mocha = themes
            .iter()
            .find(|theme| theme.slug == "catppuccin-mocha")
            .unwrap();

        assert_eq!(mocha.name, "Catppuccin Mocha");
        assert_eq!(mocha.foreground, "#cdd6f4");
        let palette = freminal_common::themes::by_slug("catppuccin-mocha").unwrap();
        assert_eq!(mocha.ansi[1], hex(palette.ansi[1]));
        assert_eq!(hex((0x01, 0xab, 0xff)), "#01abff");
    }
}
