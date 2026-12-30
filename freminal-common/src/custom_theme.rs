// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Custom themes: colour themes written in the configuration file.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use serde::de::{Error as _, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

use crate::preset::{TableOnly, printable};
use crate::themes::{self, SharedTheme, ThemePalette};

/// How many ANSI colours a theme has: eight normal and eight bright.
const ANSI_COLORS: usize = 16;

/// Why a string is not a [`ThemeColor`]. No variant holds the string, which
/// comes from a file and is not to be repeated in a log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ThemeColorError {
    /// It does not start with `#`.
    #[error("expected a colour written as \"#rrggbb\", starting with '#'")]
    MissingHash,
    /// Something after the `#` is not a hex digit.
    #[error("expected a colour written as \"#rrggbb\", with only hex digits after the '#'")]
    NotHexDigit,
    /// There are not six hex digits.
    #[error("expected a colour written as \"#rrggbb\", with six hex digits after the '#'")]
    WrongDigitCount,
}

/// A colour of a custom theme, written `"#rrggbb"`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(with = "String"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeColor {
    red: u8,
    green: u8,
    blue: u8,
}

impl ThemeColor {
    /// A colour from its channels.
    #[must_use]
    pub const fn new(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue }
    }

    /// The channels, red first.
    #[must_use]
    pub const fn rgb(self) -> (u8, u8, u8) {
        (self.red, self.green, self.blue)
    }
}

impl FromStr for ThemeColor {
    type Err = ThemeColorError;

    /// Read `#rrggbb`, with digits of either case and nothing around it.
    fn from_str(text: &str) -> Result<Self, ThemeColorError> {
        let digits = text.strip_prefix('#').ok_or(ThemeColorError::MissingHash)?;
        // Checked first because `from_str_radix` also accepts a sign.
        if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ThemeColorError::NotHexDigit);
        }
        if digits.len() != 6 {
            return Err(ThemeColorError::WrongDigitCount);
        }
        let value = u32::from_str_radix(digits, 16).map_err(|_| ThemeColorError::NotHexDigit)?;
        let [_, red, green, blue] = value.to_be_bytes();
        Ok(Self::new(red, green, blue))
    }
}

/// `#rrggbb` in lower case.
impl fmt::Display for ThemeColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.red, self.green, self.blue)
    }
}

impl Serialize for ThemeColor {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

struct ThemeColorVisitor;

impl Visitor<'_> for ThemeColorVisitor {
    type Value = ThemeColor;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a colour written as \"#rrggbb\"")
    }

    fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<ThemeColor, E> {
        text.parse().map_err(E::custom)
    }
}

impl<'de> Deserialize<'de> for ThemeColor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(ThemeColorVisitor)
    }
}

/// Read exactly [`ANSI_COLORS`] colours. A fixed-size array would not do: it is
/// not sure to refuse the colours past its end.
fn ansi_colors<'de, D>(deserializer: D) -> Result<[ThemeColor; ANSI_COLORS], D::Error>
where
    D: Deserializer<'de>,
{
    Vec::<ThemeColor>::deserialize(deserializer)?
        .try_into()
        .map_err(|_| D::Error::custom(format_args!("expected exactly {ANSI_COLORS} colours")))
}

/// One custom theme. Every colour is written `"#rrggbb"`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomTheme {
    /// The text colour. Required.
    pub foreground: ThemeColor,
    /// The background colour. Required.
    pub background: ThemeColor,
    /// The 16 ANSI colours: black, red, green, yellow, blue, magenta, cyan and white, then the bright form of each in the same order. Required.
    #[serde(deserialize_with = "ansi_colors")]
    pub ansi: [ThemeColor; ANSI_COLORS],
    /// The colour of the cursor. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<ThemeColor>,
    /// The colour of the text under the cursor. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_text: Option<ThemeColor>,
    /// The background colour of selected text. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_bg: Option<ThemeColor>,
    /// The colour of selected text. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_fg: Option<ThemeColor>,
}

/// A [`CustomTheme`] that must be written as a table: a derived struct is also
/// read from an array, field by field.
struct CustomThemeTable(CustomTheme);

impl<'de> Deserialize<'de> for CustomThemeTable {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_any(TableOnly::new("a custom theme must be a table of colours"))
            .map(Self)
    }
}

/// Why the custom themes are not usable.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CustomThemeError {
    /// A name is empty or only whitespace.
    #[error("custom_themes: a theme's name must not be empty or only spaces")]
    BlankName,
    /// A name is that of a built-in theme.
    #[error("custom_themes.{name}: a built-in theme has this name; use a different one")]
    BuiltInName {
        /// The name of the custom theme.
        name: String,
    },
}

/// A custom theme and the palette made from it. The palette is built once, so
/// that every holder shares one and a lookup costs no more than its `Arc`.
#[derive(Debug, Clone)]
struct Entry {
    theme: CustomTheme,
    palette: Arc<ThemePalette>,
}

impl Entry {
    fn new(name: &str, theme: CustomTheme) -> Self {
        let palette = Arc::new(palette_of(name, &theme));
        Self { theme, palette }
    }
}

/// The palette is made from the theme and the name, which is the map's key.
impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.theme == other.theme
    }
}

impl Eq for Entry {}

impl Serialize for Entry {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.theme.serialize(serializer)
    }
}

/// The palette `theme`, called `name`, is shown as.
///
/// The colours of the interface are all left to be derived, with main text forced
/// to be readable, and so are the selection colours that are not given: a theme
/// that made the Settings window unusable could not be put right from inside it.
fn palette_of(name: &str, theme: &CustomTheme) -> ThemePalette {
    let foreground = theme.foreground.rgb();
    let background = theme.background.rgb();
    let mut palette = ThemePalette {
        name: Cow::Owned(name.to_owned()),
        slug: Cow::Owned(name.to_owned()),
        foreground,
        background,
        cursor: theme.cursor.map_or(foreground, ThemeColor::rgb),
        cursor_text: background,
        selection_bg: background,
        selection_fg: foreground,
        ansi: theme.ansi.map(ThemeColor::rgb),
        gutter_success: None,
        gutter_failure: None,
        gutter_running: None,
        chrome_surface: None,
        chrome_surface_variant: None,
        chrome_surface_hover: None,
        chrome_surface_active: None,
        chrome_border: None,
        chrome_text: None,
        chrome_text_muted: None,
        chrome_accent: None,
        chrome_on_accent: None,
    };
    palette.cursor_text = theme.cursor_text.map_or_else(
        // The background, unless it cannot be read on the cursor.
        || {
            if themes::contrast_ratio(background, palette.cursor) >= themes::WCAG_AA_TEXT {
                background
            } else {
                palette.chrome_text_on(palette.cursor)
            }
        },
        ThemeColor::rgb,
    );
    let selection_fg = theme.selection_fg.map(ThemeColor::rgb);
    palette.selection_bg = theme.selection_bg.map_or_else(
        || themes::derived_selection_bg(foreground, background, selection_fg),
        ThemeColor::rgb,
    );
    palette.selection_fg =
        selection_fg.unwrap_or_else(|| palette.chrome_text_on(palette.selection_bg));
    palette
}

/// The custom themes, by name.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(transparent))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct CustomThemesConfig {
    /// Theme name to theme.
    #[cfg_attr(feature = "schema", schemars(with = "BTreeMap<String, CustomTheme>"))]
    by_name: BTreeMap<String, Entry>,
}

impl<'de> Deserialize<'de> for CustomThemesConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let tables: BTreeMap<String, CustomThemeTable> = deserializer.deserialize_any(
            TableOnly::new("custom_themes must be a table of custom themes"),
        )?;
        let mut themes = Self::default();
        for (name, CustomThemeTable(theme)) in tables {
            themes.set(name, theme);
        }
        Ok(themes)
    }
}

impl CustomThemesConfig {
    /// Returns `true` if there are no custom themes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    /// The names of the custom themes, in order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.by_name.keys().map(String::as_str)
    }

    /// The theme called `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&CustomTheme> {
        self.by_name.get(name).map(|entry| &entry.theme)
    }

    /// Add the theme `theme` as `name`, or replace the one of that name.
    pub fn set(&mut self, name: String, theme: CustomTheme) {
        // An unchanged theme keeps its palette, and its holders theirs.
        if self.get(&name) != Some(&theme) {
            let entry = Entry::new(&name, theme);
            self.by_name.insert(name, entry);
        }
    }

    /// Take the theme called `name` out.
    pub fn remove(&mut self, name: &str) -> Option<CustomTheme> {
        self.by_name.remove(name).map(|entry| entry.theme)
    }

    /// The palette of the theme a config means by `name`: the custom theme of
    /// exactly that name, or else the built-in theme of that slug.
    #[must_use]
    pub fn resolve(&self, name: &str) -> Option<SharedTheme> {
        self.by_name
            .get(name)
            .map(|entry| SharedTheme::from(Arc::clone(&entry.palette)))
            .or_else(|| themes::by_slug(name).map(SharedTheme::from))
    }

    /// Check every theme's name. The colours are checked as they are read.
    ///
    /// A name that a built-in theme has is not refused here: a release may add
    /// a built-in theme with the name of a user's own.
    ///
    /// # Errors
    ///
    /// [`CustomThemeError::BlankName`].
    pub fn validate(&self) -> Result<(), CustomThemeError> {
        if self.names().any(|name| name.trim().is_empty()) {
            return Err(CustomThemeError::BlankName);
        }
        Ok(())
    }

    /// Say which custom themes have the name of a built-in theme, and what
    /// that means for each. Such a theme is accepted, unlike in an editor.
    pub(crate) fn warn_about_built_in_names(&self, warnings: &mut Vec<String>) {
        for name in self.names() {
            if check_name_is_not_built_in(name).is_ok() {
                continue;
            }
            let effect = if themes::by_slug(name).is_some() {
                "it is used in place of the built-in theme of this name"
            } else {
                "a built-in theme has the same name, and both can be chosen"
            };
            warnings.push(format!("custom_themes.{}: {effect}", printable(name)));
        }
    }
}

/// Refuse a name that is a built-in theme's slug or display name, whatever the
/// case.
///
/// # Errors
///
/// [`CustomThemeError::BuiltInName`].
pub fn check_name_is_not_built_in(name: &str) -> Result<(), CustomThemeError> {
    // Spaces around a name do not show in a list of themes.
    let shown = name.trim();
    let built_in = themes::all_themes().iter().any(|theme| {
        shown.eq_ignore_ascii_case(&theme.slug) || shown.eq_ignore_ascii_case(&theme.name)
    });
    if built_in {
        return Err(CustomThemeError::BuiltInName {
            name: name.to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, load_config_layers, save_config};
    use crate::themes::ChromeRole;

    const ANSI: &str = "\"#000000\", \"#010101\", \"#020202\", \"#030303\", \
                        \"#040404\", \"#050505\", \"#060606\", \"#070707\", \
                        \"#080808\", \"#090909\", \"#0a0a0a\", \"#0b0b0b\", \
                        \"#0c0c0c\", \"#0d0d0d\", \"#0e0e0e\", \"#0f0f0f\"";

    /// A theme table called `name` with the required keys only.
    fn table(name: &str) -> String {
        format!(
            "[custom_themes.{name}]\nforeground = \"#AbCdEf\"\nbackground = \"#102030\"\n\
             ansi = [{ANSI}]\n"
        )
    }

    fn load(toml: &str) -> Config {
        Config::from_toml_str(toml).expect("the config loads")
    }

    /// The error for `toml`, in every form it may be shown in.
    fn rejection(toml: &str) -> String {
        let error = Config::from_toml_str(toml).expect_err(toml);
        let shown = error.to_string();
        assert!(!format!("{error:?}").contains("SECRET"), "{error:?}");
        assert!(!shown.contains("SECRET"), "{shown}");
        shown
    }

    #[test]
    fn a_theme_with_every_key_loads() {
        let cfg = load(&format!(
            "{}cursor = \"#111111\"\ncursor_text = \"#222222\"\n\
             selection_bg = \"#333333\"\nselection_fg = \"#444444\"\n",
            table("mine")
        ));

        let theme = cfg.custom_themes.get("mine").expect("mine");
        assert_eq!(theme.foreground.rgb(), (0xab, 0xcd, 0xef));
        assert_eq!(theme.background.rgb(), (0x10, 0x20, 0x30));
        for (index, color) in (0_u8..).zip(theme.ansi) {
            assert_eq!(color, ThemeColor::new(index, index, index));
        }
        assert_eq!(theme.cursor, Some(ThemeColor::new(0x11, 0x11, 0x11)));
        assert_eq!(theme.cursor_text, Some(ThemeColor::new(0x22, 0x22, 0x22)));
        assert_eq!(theme.selection_bg, Some(ThemeColor::new(0x33, 0x33, 0x33)));
        assert_eq!(theme.selection_fg, Some(ThemeColor::new(0x44, 0x44, 0x44)));
    }

    #[test]
    fn a_save_writes_lower_case_and_leaves_out_what_was_left_out() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let cfg = load(&table("mine"));

        save_config(&cfg, Some(&path)).expect("save");

        let text = std::fs::read_to_string(&path).expect("read");
        assert!(text.contains("foreground = \"#abcdef\""), "{text}");
        for key in ["cursor_text", "selection_bg", "selection_fg"] {
            assert!(!text.contains(key), "{key}: {text}");
        }
        let (loaded, _warnings) = load_config_layers(&[path]).expect("load");
        assert_eq!(loaded.custom_themes, cfg.custom_themes);
        let theme = loaded.custom_themes.get("mine").expect("mine");
        assert_eq!(theme.cursor, None);
        assert_eq!(theme.cursor_text, None);
        assert_eq!(theme.selection_bg, None);
        assert_eq!(theme.selection_fg, None);
    }

    #[test]
    fn a_later_file_with_the_section_replaces_the_earlier_one_whole() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let system = dir.path().join("system.toml");
        let user = dir.path().join("user.toml");
        std::fs::write(&system, table("system")).expect("write");

        for (later, names) in [
            (table("user"), vec!["user"]),
            ("[custom_themes]\n".to_owned(), vec![]),
            ("[font]\nsize = 14.0\n".to_owned(), vec!["system"]),
        ] {
            std::fs::write(&user, &later).expect("write");

            let (cfg, _warnings) =
                load_config_layers(&[system.clone(), user.clone()]).expect("load");

            let loaded: Vec<&str> = cfg.custom_themes.names().collect();
            assert_eq!(loaded, names, "{later}");
        }
    }

    #[test]
    fn deleting_the_last_theme_does_not_bring_back_those_of_an_earlier_file() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let system = dir.path().join("system.toml");
        let user = dir.path().join("user.toml");
        std::fs::write(&system, table("system")).expect("write");
        let (mut cfg, _warnings) = load_config_layers(std::slice::from_ref(&system)).expect("load");

        cfg.custom_themes.remove("system").expect("system");
        save_config(&cfg, Some(&user)).expect("save");
        let (loaded, _warnings) = load_config_layers(&[system, user]).expect("load");

        assert!(
            loaded.custom_themes.is_empty(),
            "{:?}",
            loaded.custom_themes
        );
    }

    #[test]
    fn only_six_hex_digits_after_a_hash_are_a_colour() {
        for (text, error) in [
            ("", ThemeColorError::MissingHash),
            ("aabbcc", ThemeColorError::MissingHash),
            (" #aabbcc", ThemeColorError::MissingHash),
            ("#", ThemeColorError::WrongDigitCount),
            ("#fff", ThemeColorError::WrongDigitCount),
            ("#aabbccdd", ThemeColorError::WrongDigitCount),
            ("#gggggg", ThemeColorError::NotHexDigit),
            ("#+abbcc", ThemeColorError::NotHexDigit),
            ("#aabbcc ", ThemeColorError::NotHexDigit),
            // Six bytes, and six characters.
            ("#\u{e9}\u{e9}\u{e9}", ThemeColorError::NotHexDigit),
            (
                "#\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
                ThemeColorError::NotHexDigit,
            ),
        ] {
            assert_eq!(text.parse::<ThemeColor>(), Err(error), "{text:?}");
        }
    }

    #[test]
    fn a_colour_is_shown_with_two_digits_a_channel() {
        let color: ThemeColor = "#0A000F".parse().expect("a colour");

        assert_eq!(color.to_string(), "#0a000f");
    }

    #[test]
    fn a_bad_colour_names_the_theme_and_key_and_not_the_value() {
        for (line, shown) in [
            (
                "cursor = \"SECRET\"",
                "custom_themes.mine.cursor: expected a colour written as \"#rrggbb\", \
                 starting with '#'",
            ),
            (
                "cursor = \"#SECRET\"",
                "custom_themes.mine.cursor: expected a colour written as \"#rrggbb\", \
                 with only hex digits",
            ),
            (
                "cursor = 90210",
                "custom_themes.mine.cursor: invalid type: integer, expected a colour \
                 written as \"#rrggbb\"",
            ),
        ] {
            let message = rejection(&format!("{}{line}\n", table("mine")));

            assert!(message.contains(shown), "{line}: {message}");
            assert!(!message.contains("90210"), "{message}");
        }
        let message = rejection(&table("mine").replace("#050505", "SECRET"));
        assert!(
            message.contains("custom_themes.mine.ansi[5]: expected a colour"),
            "{message}"
        );
    }

    #[test]
    fn fifteen_or_seventeen_ansi_colours_are_refused() {
        for toml in [
            table("mine").replace(", \"#0f0f0f\"", ""),
            table("mine").replace("\"#0f0f0f\"", "\"#0f0f0f\", \"#101010\""),
        ] {
            let message = rejection(&toml);

            assert!(
                message.contains("custom_themes.mine.ansi: expected exactly 16 colours"),
                "{message}"
            );
        }
    }

    #[test]
    fn a_missing_required_key_is_named() {
        for key in ["foreground", "background", "ansi"] {
            let kept: Vec<String> = table("mine")
                .lines()
                .filter(|line| !line.starts_with(key))
                .map(str::to_owned)
                .collect();
            let toml = kept.join("\n");

            let message = rejection(&toml);

            assert!(
                message.contains(&format!("custom_themes.mine: missing field `{key}`")),
                "{key}: {message}"
            );
        }
    }

    #[test]
    fn a_value_where_a_table_belongs_is_rejected() {
        for (toml, shown) in [
            (
                "custom_themes = \"SECRET\"",
                "custom_themes must be a table of custom themes",
            ),
            (
                "custom_themes = 1979-05-27",
                "custom_themes must be a table of custom themes",
            ),
            (
                "[custom_themes]\nmine = \"SECRET\"",
                "custom_themes.mine: a custom theme must be a table of colours",
            ),
            (
                "[custom_themes]\nmine = [\"#000000\", \"#000000\"]",
                "custom_themes.mine: a custom theme must be a table of colours",
            ),
        ] {
            let message = rejection(toml);

            assert!(message.contains(shown), "{toml}: {message}");
        }
    }

    #[test]
    fn a_blank_name_is_rejected() {
        for name in ["\"\"", "\"  \\t\""] {
            assert_eq!(
                rejection(&table(name)),
                "Invalid configuration: custom_themes: a theme's name must not be empty or \
                 only spaces",
                "{name}"
            );
        }
    }

    #[test]
    fn the_name_of_a_built_in_theme_is_recognised_in_any_case() {
        for name in [
            "dracula",
            "DRACULA",
            "catppuccin-mocha",
            "Catppuccin Mocha",
            "catppuccin MOCHA",
            "Dracula ",
            " dracula",
        ] {
            assert_eq!(
                check_name_is_not_built_in(name),
                Err(CustomThemeError::BuiltInName {
                    name: name.to_owned()
                }),
            );
        }
        for name in ["Dracula 2", " mine ", "drac"] {
            assert_eq!(check_name_is_not_built_in(name), Ok(()), "{name:?}");
        }
    }

    #[test]
    fn the_warning_says_what_a_built_in_name_does_on_one_line() {
        let mut themes = CustomThemesConfig::default();
        for name in ["Dracula", "dracula\n", "nord", "mine"] {
            themes.set(name.to_owned(), colors(200, 20, 100));
        }
        let mut warnings = Vec::new();

        themes.warn_about_built_in_names(&mut warnings);

        assert_eq!(
            warnings,
            [
                "custom_themes.Dracula: a built-in theme has the same name, and both can be chosen",
                "custom_themes.dracula\\n: a built-in theme has the same name, and both can be chosen",
                "custom_themes.nord: it is used in place of the built-in theme of this name",
            ]
        );
    }

    #[test]
    fn a_theme_with_a_built_in_name_loads_with_one_warning_and_is_saved() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let system = dir.path().join("system.toml");
        let user = dir.path().join("user.toml");
        std::fs::write(&system, format!("{}{}", table("dracula"), table("mine"))).expect("write");
        std::fs::write(&user, "[font]\nsize = 14.0\n").expect("write");

        let (cfg, warnings) = load_config_layers(&[system, user.clone()]).expect("load");

        assert_eq!(
            warnings,
            ["custom_themes.dracula: it is used in place of the built-in theme of this name"]
        );
        assert_eq!(
            cfg.custom_themes.resolve("dracula").expect("dracula").name,
            "dracula"
        );
        save_config(&cfg, Some(&user)).expect("save");
        let (loaded, _warnings) = load_config_layers(&[user]).expect("load");
        assert_eq!(loaded.custom_themes, cfg.custom_themes);
    }

    #[test]
    fn the_theme_section_and_presets_name_custom_themes_exactly() {
        let toml = format!(
            "[theme]\ndark_name = \"Mine\"\nlight_name = \"Mine\"\n\
             [presets.work]\ndark_theme = \"Mine\"\nlight_theme = \"Mine\"\n{}",
            table("Mine")
        );
        let cfg = load(&toml);
        assert_eq!(cfg.theme.dark_name, "Mine");

        for (from, to, shown) in [
            (
                "dark_name = \"Mine\"",
                "dark_name = \"mine\"",
                "theme.dark_name (or legacy theme.name)=\"mine\" is not a recognized theme slug",
            ),
            (
                "light_name = \"Mine\"",
                "light_name = \"Mine \"",
                "theme.light_name=\"Mine \" is not a recognized theme slug",
            ),
            (
                "dark_theme = \"Mine\"",
                "dark_theme = \"mine\"",
                "presets.work.dark_theme=\"mine\" is not a recognized theme slug",
            ),
            (
                "light_theme = \"Mine\"",
                "light_theme = \"Theirs\"",
                "presets.work.light_theme=\"Theirs\" is not a recognized theme slug",
            ),
        ] {
            let message = rejection(&toml.replace(from, to));

            assert!(message.contains(shown), "{message}");
        }
    }

    fn colors(foreground: u8, background: u8, ansi: u8) -> CustomTheme {
        let grey = |level| ThemeColor::new(level, level, level);
        CustomTheme {
            foreground: grey(foreground),
            background: grey(background),
            ansi: [grey(ansi); 16],
            cursor: None,
            cursor_text: None,
            selection_bg: None,
            selection_fg: None,
        }
    }

    fn one_theme(name: &str, theme: CustomTheme) -> CustomThemesConfig {
        let mut themes = CustomThemesConfig::default();
        themes.set(name.to_owned(), theme);
        themes
    }

    fn palette(themes: &CustomThemesConfig, name: &str) -> Arc<ThemePalette> {
        match themes.resolve(name).expect("a theme") {
            SharedTheme::Owned(palette) => palette,
            SharedTheme::BuiltIn(_) => panic!("a custom theme"),
        }
    }

    #[test]
    fn lookups_of_one_theme_share_one_palette() {
        let mut themes = one_theme("mine", colors(200, 20, 100));
        // Held throughout, so that no other palette can take its address.
        let first = palette(&themes, "mine");

        assert!(Arc::ptr_eq(&first, &palette(&themes, "mine")));
        assert!(Arc::ptr_eq(&first, &palette(&themes.clone(), "mine")));
        themes.set("mine".to_owned(), colors(200, 20, 100));
        assert!(Arc::ptr_eq(&first, &palette(&themes, "mine")));

        themes.set("mine".to_owned(), colors(200, 20, 101));
        let changed = palette(&themes, "mine");
        assert_eq!(changed.ansi[0], (101, 101, 101));
        assert_ne!(changed, first);
    }

    #[test]
    fn a_custom_theme_is_looked_up_before_a_built_in_one() {
        let themes = one_theme("dracula", colors(200, 20, 100));

        assert_eq!(
            themes.resolve("dracula").expect("dracula").background,
            (20, 20, 20)
        );
        assert_eq!(themes.resolve("nord").expect("nord").name, "Nord");
        // A built-in theme is known by its slug alone.
        for name in ["Nord", "Dracula", "mine"] {
            assert!(themes.resolve(name).is_none(), "{name}");
        }
    }

    #[test]
    fn a_palette_takes_its_name_and_given_colours_from_the_theme() {
        let color = |level| Some(ThemeColor::new(level, 0, 0));
        let theme = CustomTheme {
            cursor: color(1),
            cursor_text: color(2),
            selection_bg: color(3),
            selection_fg: color(4),
            ..colors(200, 20, 100)
        };

        let palette = one_theme("My Own", theme).resolve("My Own").expect("mine");

        assert_eq!(palette.name, "My Own");
        assert_eq!(palette.slug, "My Own");
        assert_eq!(palette.foreground, (200, 200, 200));
        assert_eq!(palette.background, (20, 20, 20));
        assert_eq!(palette.ansi, [(100, 100, 100); 16]);
        assert_eq!(palette.cursor, (1, 0, 0));
        assert_eq!(palette.cursor_text, (2, 0, 0));
        assert_eq!(palette.selection_bg, (3, 0, 0));
        assert_eq!(palette.selection_fg, (4, 0, 0));
    }

    #[test]
    fn a_missing_cursor_colour_is_the_text_colour() {
        let palette = one_theme("mine", colors(200, 20, 100))
            .resolve("mine")
            .expect("mine");

        assert_eq!(palette.cursor, palette.foreground);
        assert_eq!(palette.cursor_text, palette.background);
    }

    #[test]
    fn derived_colours_are_readable_however_poor_the_theme() {
        use crate::themes::{
            ACTIVE_MIN_SEPARATION, BORDER_MIN_SEPARATION, MIN_CHROME_CONTRAST, WCAG_AA_TEXT,
            contrast_ratio,
        };

        let greys = [0, 40, 90, 117, 119, 127, 128, 150, 200, 255];
        for background in greys {
            for foreground in greys {
                for fixed in [None, Some(background), Some(foreground)] {
                    let fixed = fixed.map(|level| ThemeColor::new(level, level, level));
                    // The same colour everywhere, and a selection text colour
                    // that the theme gives.
                    for selection_fg in [None, fixed] {
                        let theme = CustomTheme {
                            selection_fg,
                            ..colors(foreground, background, foreground)
                        };
                        let palette = one_theme("mine", theme).resolve("mine").expect("mine");
                        let case = format!("fg {foreground} bg {background} {selection_fg:?}");
                        let role = |role| palette.chrome_role(role);
                        let surface = role(ChromeRole::Surface);

                        for fill in [
                            ChromeRole::Surface,
                            ChromeRole::SurfaceVariant,
                            ChromeRole::SurfaceHover,
                            ChromeRole::SurfaceActive,
                        ] {
                            let fill = role(fill);
                            let text = palette.chrome_text_on(fill);
                            assert!(contrast_ratio(text, fill) >= WCAG_AA_TEXT, "{case}");
                        }
                        let accent = role(ChromeRole::Accent);
                        assert!(
                            contrast_ratio(role(ChromeRole::OnAccent), accent) >= WCAG_AA_TEXT,
                            "{case}"
                        );
                        for (chrome, floor) in [
                            (ChromeRole::Accent, ACTIVE_MIN_SEPARATION),
                            (ChromeRole::SurfaceActive, ACTIVE_MIN_SEPARATION),
                            (ChromeRole::Border, BORDER_MIN_SEPARATION),
                            (ChromeRole::TextMuted, MIN_CHROME_CONTRAST),
                        ] {
                            assert!(contrast_ratio(role(chrome), surface) >= floor, "{case}");
                        }
                        assert!(
                            contrast_ratio(palette.selection_fg, palette.selection_bg)
                                >= WCAG_AA_TEXT,
                            "{case}: selected text"
                        );
                        assert!(
                            contrast_ratio(palette.cursor_text, palette.cursor) >= WCAG_AA_TEXT,
                            "{case}: text under the cursor"
                        );
                        if selection_fg.is_none() {
                            assert!(
                                contrast_ratio(palette.selection_bg, palette.background)
                                    >= ACTIVE_MIN_SEPARATION,
                                "{case}: the selection shows"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn an_unknown_key_in_a_theme_is_ignored() {
        let cfg = load(&format!("{}sparkle = \"yes\"\n", table("mine")));

        assert!(cfg.custom_themes.get("mine").is_some());
    }
}
