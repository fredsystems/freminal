// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The value of one action under `[keybindings]`: a key combination, or a list
//! of them.

use std::fmt;
use std::str::FromStr;

use serde::de::{SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::keybindings::{KeyBindingError, KeyCombo};

/// What a value of the wrong type is told was wanted.
const EXPECTED: &str = "a key combination or a list of them";

/// The shortcuts configured for one action, as written.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ShortcutSetting {
    /// One key combination, or `"none"` or `""` for no shortcut.
    One(String),
    /// Every key combination of the action. An empty list means no shortcut.
    Several(Vec<String>),
}

impl ShortcutSetting {
    /// The setting that gives an action exactly `combos`.
    #[must_use]
    pub fn from_combos(combos: &[KeyCombo]) -> Self {
        match combos {
            [] => Self::One("none".to_owned()),
            [combo] => Self::One(combo.to_string()),
            several => Self::Several(several.iter().map(ToString::to_string).collect()),
        }
    }

    /// The key combinations the setting names, in the order written, each
    /// once.
    ///
    /// # Errors
    ///
    /// Returns the error of the first entry that is not a key combination.
    /// Inside a list that includes `"none"` and `""`.
    pub fn combos(&self) -> Result<Vec<KeyCombo>, KeyBindingError> {
        self.parse().map_err(|(_, error)| error)
    }

    /// [`Self::combos`], with the entry that failed beside its error.
    pub(crate) fn parse(&self) -> Result<Vec<KeyCombo>, (&str, KeyBindingError)> {
        match self {
            Self::One(text) if means_none(text) => Ok(Vec::new()),
            Self::One(text) => KeyCombo::from_str(text)
                .map(|combo| vec![combo])
                .map_err(|error| (text.as_str(), error)),
            Self::Several(entries) => {
                let mut combos = Vec::new();
                for entry in entries {
                    if means_none(entry) {
                        return Err((entry, KeyBindingError::NoneInList));
                    }
                    let combo = KeyCombo::from_str(entry).map_err(|error| (&**entry, error))?;
                    if !combos.contains(&combo) {
                        combos.push(combo);
                    }
                }
                Ok(combos)
            }
        }
    }
}

/// Whether `text` asks for no shortcut.
fn means_none(text: &str) -> bool {
    let text = text.trim();
    text.is_empty() || text.eq_ignore_ascii_case("none")
}

// Read by hand: an untagged derive would say only that no variant matched, and
// not where.
impl<'de> Deserialize<'de> for ShortcutSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(SettingVisitor)
    }
}

struct SettingVisitor;

impl<'de> Visitor<'de> for SettingVisitor {
    type Value = ShortcutSetting;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(EXPECTED)
    }

    fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> {
        Ok(ShortcutSetting::One(text.to_owned()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<Self::Value, A::Error> {
        let mut entries = Vec::new();
        while let Some(Entry(entry)) = list.next_element()? {
            entries.push(entry);
        }
        Ok(ShortcutSetting::Several(entries))
    }
}

/// One entry of a list: a string, refused in the same words as the value.
struct Entry(String);

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(EntryVisitor)
    }
}

struct EntryVisitor;

impl Visitor<'_> for EntryVisitor {
    type Value = Entry;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(EXPECTED)
    }

    fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> {
        Ok(Entry(text.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn several(entries: &[&str]) -> ShortcutSetting {
        ShortcutSetting::Several(entries.iter().map(|e| (*e).to_owned()).collect())
    }

    fn combo(text: &str) -> KeyCombo {
        text.parse().unwrap()
    }

    fn load_error(value: &str) -> String {
        let text = format!("[keybindings]\ncopy = {value}\n");
        Config::from_toml_str(&text).expect_err(&text).to_string()
    }

    #[test]
    fn a_value_of_the_wrong_type_is_told_what_was_wanted_and_where() {
        for (value, found, position) in [
            ("5", "integer", "column 8: keybindings.copy"),
            (
                r#"["Ctrl+C", 5]"#,
                "integer",
                "column 19: keybindings.copy[1]",
            ),
            ("{ a = 1 }", "map", "column 8: keybindings.copy"),
            ("1979-05-27", "map", "column 8: keybindings.copy"),
            (
                r#"["Ctrl+C", 1979-05-27]"#,
                "map",
                "column 19: keybindings.copy[1]",
            ),
        ] {
            let shown = load_error(value);
            let wanted = format!(
                "line 2, {position}: invalid type: {found}, expected a key combination or a \
                 list of them"
            );
            assert!(shown.ends_with(&wanted), "{value}: {shown}");
        }
    }

    #[test]
    fn none_inside_a_list_is_an_error_that_says_what_to_write() {
        for entry in ["none", "NONE", "", "  "] {
            let shown = load_error(&format!(r#"["Ctrl+C", "{entry}"]"#));
            let wanted = format!(
                "keybindings.copy: invalid combo \"{entry}\" in its list: a list holds only \
                 key combinations; for no shortcut write [] or \"none\""
            );
            assert!(shown.ends_with(&wanted), "{shown}");
        }
    }

    #[test]
    fn a_bad_entry_of_a_list_is_named() {
        let shown = load_error(r#"["Ctrl+C", "Ctrl+???"]"#);
        assert!(
            shown.ends_with(
                "keybindings.copy: invalid combo \"Ctrl+???\" in its list: unknown key: \"???\""
            ),
            "{shown}"
        );
    }

    #[test]
    fn a_string_of_none_or_blank_and_an_empty_list_name_no_combo() {
        for setting in [
            ShortcutSetting::One("None".to_owned()),
            ShortcutSetting::One("  ".to_owned()),
            several(&[]),
        ] {
            assert_eq!(setting.combos(), Ok(Vec::new()), "{setting:?}");
        }
    }

    #[test]
    fn combos_keep_the_order_written_and_drop_duplicates() {
        let setting = several(&["Ctrl+Insert", "Ctrl+Shift+C", "control+insert"]);
        assert_eq!(
            setting.combos(),
            Ok(vec![combo("Ctrl+Insert"), combo("Ctrl+Shift+C")])
        );
    }

    #[test]
    fn the_setting_for_some_combos_is_the_shortest_form() {
        let first = combo("Ctrl+Insert");
        let second = combo("Ctrl+Shift+C");
        assert_eq!(
            ShortcutSetting::from_combos(&[]),
            ShortcutSetting::One("none".to_owned())
        );
        assert_eq!(
            ShortcutSetting::from_combos(&[first]),
            ShortcutSetting::One(first.to_string())
        );
        assert_eq!(
            ShortcutSetting::from_combos(&[first, second]),
            ShortcutSetting::Several(vec![first.to_string(), second.to_string()])
        );
    }
}
