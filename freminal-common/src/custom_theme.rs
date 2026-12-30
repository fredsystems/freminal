// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Custom themes: colour themes written in the configuration file.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::de::{Error as _, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

use crate::preset::TableOnly;
use crate::themes;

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

/// The custom themes, by name.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(transparent))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct CustomThemesConfig {
    /// Theme name to theme.
    pub by_name: BTreeMap<String, CustomTheme>,
}

impl<'de> Deserialize<'de> for CustomThemesConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let tables: BTreeMap<String, CustomThemeTable> = deserializer.deserialize_any(
            TableOnly::new("custom_themes must be a table of custom themes"),
        )?;
        Ok(Self {
            by_name: tables
                .into_iter()
                .map(|(name, CustomThemeTable(theme))| (name, theme))
                .collect(),
        })
    }
}

impl CustomThemesConfig {
    /// Returns `true` if there are no custom themes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    /// The theme called `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&CustomTheme> {
        self.by_name.get(name)
    }

    /// Check every theme's name. The colours are checked as they are read.
    ///
    /// # Errors
    ///
    /// The first [`CustomThemeError`], in name order.
    pub fn validate(&self) -> Result<(), CustomThemeError> {
        self.by_name.keys().try_for_each(|name| {
            if name.trim().is_empty() {
                return Err(CustomThemeError::BlankName);
            }
            // Spaces around a name do not show in a list of themes.
            let shown = name.trim();
            let built_in = themes::all_themes().iter().any(|theme| {
                shown.eq_ignore_ascii_case(&theme.slug) || shown.eq_ignore_ascii_case(&theme.name)
            });
            if built_in {
                return Err(CustomThemeError::BuiltInName { name: name.clone() });
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, load_config_layers, save_config};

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

            let loaded: Vec<&str> = cfg
                .custom_themes
                .by_name
                .keys()
                .map(String::as_str)
                .collect();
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

        cfg.custom_themes.by_name.clear();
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
    fn the_name_of_a_built_in_theme_is_rejected_in_any_case() {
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
                rejection(&table(&format!("\"{name}\""))),
                format!(
                    "Invalid configuration: custom_themes.{name}: a built-in theme has this \
                     name; use a different one"
                ),
            );
        }
        for name in ["Dracula 2", " mine "] {
            let cfg = load(&table(&format!("\"{name}\"")));
            assert!(cfg.custom_themes.get(name).is_some(), "{name:?}");
        }
    }

    #[test]
    fn a_theme_with_a_built_in_name_is_not_saved() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let mut cfg = load(&table("mine"));
        let theme = cfg.custom_themes.by_name.remove("mine").expect("mine");
        cfg.custom_themes
            .by_name
            .insert("Dracula".to_owned(), theme);

        assert!(save_config(&cfg, Some(&path)).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn an_unknown_key_in_a_theme_is_ignored() {
        let cfg = load(&format!("{}sparkle = \"yes\"\n", table("mine")));

        assert!(cfg.custom_themes.get("mine").is_some());
    }
}
