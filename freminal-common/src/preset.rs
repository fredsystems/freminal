// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Presets: named bundles of settings a pane can be opened with.

use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;

use serde::de::value::{MapAccessDeserializer, StringDeserializer};
use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Unexpected, Visitor};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::BellMode;
use crate::custom_theme::CustomThemesConfig;

/// One preset. Every key is optional: one that is left out keeps the global setting.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    /// The colour theme used when the dark theme applies: the name of a built-in theme or of one of `[custom_themes]`, as for `[theme] dark_name`. When left out, the global setting applies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dark_theme: Option<String>,
    /// The colour theme used when the light theme applies: the name of a built-in theme or of one of `[custom_themes]`, as for `[theme] light_name`. When left out, the global setting applies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_theme: Option<String>,
    /// What happens when a program rings the terminal bell: `"visual"`, `"none"`, `"audio"` or `"both"`. When left out, the global setting applies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bell: Option<BellMode>,
    /// Whether font ligatures are drawn (multi-character symbols such as `->` and `!=`): `true` or `false`, as for `[font] ligatures`. When left out, the global setting applies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ligatures: Option<bool>,
    /// The path of the shell program to start. When left out, the global setting applies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    /// A command that is typed into the shell once it has started. When left out, nothing is typed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Extra environment variables for the pane, as a table of names to strings. The values are stored as plain text, so when any preset sets one, freminal saves the configuration file readable by you alone (Linux, BSD and macOS), unless its path is a symbolic link. When left out, no variables are added.
    #[serde(skip_serializing_if = "PresetEnv::is_empty")]
    pub env: PresetEnv,
}

impl Preset {
    /// Check the values of this preset, which is called `name`.
    ///
    /// # Errors
    ///
    /// Returns [`PresetError`] if `name` is blank, or if a theme is neither a
    /// built-in one nor one of `custom_themes`.
    pub fn validate(
        &self,
        name: &str,
        custom_themes: &CustomThemesConfig,
    ) -> Result<(), PresetError> {
        if name.trim().is_empty() {
            return Err(PresetError::BlankName);
        }
        let themes = [
            ("dark_theme", &self.dark_theme),
            ("light_theme", &self.light_theme),
        ];
        for (key, slug) in themes {
            if let Some(slug) = slug
                && custom_themes.resolve(slug).is_none()
            {
                return Err(PresetError::UnknownTheme {
                    name: name.to_owned(),
                    key,
                    slug: slug.clone(),
                });
            }
        }
        Ok(())
    }
}

impl fmt::Debug for Preset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Taken apart in full, so that a new field cannot be left out.
        let Self {
            dark_theme,
            light_theme,
            bell,
            ligatures,
            shell,
            command,
            env,
        } = self;
        f.debug_struct("Preset")
            .field("dark_theme", dark_theme)
            .field("light_theme", light_theme)
            .field("bell", bell)
            .field("ligatures", ligatures)
            .field("shell", shell)
            .field("command", &HiddenValue(command.as_deref()))
            .field("env", env)
            .finish()
    }
}

/// Stands for an optional value that may hold a secret, in `Debug` output: it
/// says whether the value is set, and never what it is.
#[derive(Clone, Copy)]
pub struct HiddenValue<'a>(pub Option<&'a str>);

impl fmt::Debug for HiddenValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "Some(<hidden>)"
        } else {
            "None"
        })
    }
}

/// Why an environment variable cannot be given to a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvFault {
    /// The name is empty.
    EmptyName,
    /// The name holds `=` or a NUL character.
    ForbiddenInName,
    /// The value holds a NUL character.
    NulInValue,
}

impl EnvFault {
    /// What is wrong with `name` as a variable's name, if anything.
    #[must_use]
    pub fn in_name(name: &str) -> Option<Self> {
        if name.is_empty() {
            Some(Self::EmptyName)
        } else {
            name.contains(['=', '\0']).then_some(Self::ForbiddenInName)
        }
    }

    /// What is wrong with `value` as a variable's value, if anything.
    #[must_use]
    pub fn in_value(value: &str) -> Option<Self> {
        value.contains('\0').then_some(Self::NulInValue)
    }
}

/// The longest part of a preset, theme or variable name that a warning repeats, in
/// characters. A name comes from a file, so its length is not bounded.
const NAME_IN_WARNING_CHARS: usize = 128;

/// `name` with everything unprintable escaped, and cut short.
pub(crate) fn printable(name: &str) -> String {
    name.chars()
        .take(NAME_IN_WARNING_CHARS)
        .flat_map(char::escape_debug)
        .collect()
}

/// A variable's name as a warning shows it. What follows an `=` is left out:
/// a whole `NAME=value` assignment written as the name would otherwise put
/// the value in the log.
fn printable_variable(name: &str) -> String {
    name.split_once('=').map_or_else(
        || printable(name),
        |(before, _)| format!("{}=\u{2026}", printable(before)),
    )
}

/// Why a preset is not usable.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PresetError {
    /// The name is empty or only whitespace.
    #[error("presets: a preset's name must not be empty or only spaces")]
    BlankName,
    /// A theme key names no theme, built-in or custom.
    #[error("presets.{name}.{key}=\"{slug}\" is not a recognized theme slug")]
    UnknownTheme {
        /// The preset's name.
        name: String,
        /// The key holding the theme.
        key: &'static str,
        /// The value that is not a theme.
        slug: String,
    },
}

/// Environment variables, names to values.
///
/// A value may be a token or a password, so the `Debug` output shows the names
/// only and there is no `Display` implementation. A value of the wrong type
/// needs no handling here: no parse error quotes a value.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(transparent))]
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PresetEnv(#[serde(deserialize_with = "string_table")] BTreeMap<String, String>);

impl PresetEnv {
    /// Wrap a map of variable names to values.
    #[must_use]
    pub const fn new(vars: BTreeMap<String, String>) -> Self {
        Self(vars)
    }

    /// Returns `true` if no variables are set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The variables. For setting up a program's environment only: never log
    /// a value, print it or put it in an error.
    #[must_use]
    pub const fn vars(&self) -> &BTreeMap<String, String> {
        &self.0
    }
}

impl fmt::Debug for PresetEnv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PresetEnv(names: ")?;
        f.debug_set().entries(self.0.keys()).finish()?;
        f.write_str(")")
    }
}

/// `toml` hands `serde` a date or time as a table holding this one key, so a
/// reader of tables takes `env = 1979-05-27` for a table unless it looks for
/// it. The crate has no public constant for the name.
const TOML_DATETIME_KEY: &str = "$__toml_private_datetime";

/// How a date or time written where a table belongs is refused.
#[derive(Debug, Clone, Copy)]
enum NotATable {
    /// With this message.
    Message(&'static str),
    /// As any other value of the wrong type is.
    WrongType,
}

impl NotATable {
    fn error<E: serde::de::Error>(self) -> E {
        match self {
            Self::Message(message) => E::custom(message),
            Self::WrongType => E::invalid_type(Unexpected::Other("datetime"), &"a map"),
        }
    }
}

/// Wraps the reading of a table, or of one of its keys, to refuse a date or
/// time that `toml` presents as one.
struct RefuseDatetime<T> {
    inner: T,
    refusal: NotATable,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for RefuseDatetime<A> {
    type Error = A::Error;

    fn next_key_seed<K>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error>
    where
        K: DeserializeSeed<'de>,
    {
        self.inner.next_key_seed(RefuseDatetime {
            inner: seed,
            refusal: self.refusal,
        })
    }

    fn next_value_seed<V>(&mut self, seed: V) -> Result<V::Value, A::Error>
    where
        V: DeserializeSeed<'de>,
    {
        self.inner.next_value_seed(seed)
    }

    fn size_hint(&self) -> Option<usize> {
        self.inner.size_hint()
    }
}

impl<'de, K: DeserializeSeed<'de>> DeserializeSeed<'de> for RefuseDatetime<K> {
    type Value = K::Value;

    fn deserialize<D>(self, deserializer: D) -> Result<K::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let key = String::deserialize(deserializer)?;
        if key == TOML_DATETIME_KEY {
            return Err(self.refusal.error());
        }
        self.inner
            .deserialize(StringDeserializer::<D::Error>::new(key))
    }
}

/// Reads a table of names to values, `M`.
struct StringTable<M>(PhantomData<M>);

impl<'de, M: Deserialize<'de>> Visitor<'de> for StringTable<M> {
    type Value = M;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a map")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<M, A::Error> {
        M::deserialize(MapAccessDeserializer::new(RefuseDatetime {
            inner: map,
            refusal: NotATable::WrongType,
        }))
    }
}

/// Deserialize a table of names to values, refusing a date or time where the
/// table belongs.
pub(crate) fn string_table<'de, D, M>(deserializer: D) -> Result<M, D::Error>
where
    D: serde::Deserializer<'de>,
    M: Deserialize<'de>,
{
    deserializer.deserialize_map(StringTable(PhantomData))
}

/// Reads `T` from a table, and fails with `message` for any other value.
///
/// Used for the `[presets]` and `[custom_themes]` sections and their entries.
/// The check is needed because a derived struct is also read from an array,
/// field by field, so a list would load as an entry. For presets this is a
/// matter of safety, which `ParseDetail` does not cover: under `[presets]`,
/// `env = ["SECRET"]` (an `env` written one level too high, as a list) would
/// load as a preset named `env` whose first field, a theme name, is `SECRET`.
/// That is no parse error, so `ParseDetail` never sees it, and
/// [`Preset::validate`] then quotes the name it refuses, as it should for a
/// theme name. Errors from inside the table are `T`'s own.
pub(crate) struct TableOnly<T> {
    message: &'static str,
    target: PhantomData<T>,
}

impl<T> TableOnly<T> {
    pub(crate) const fn new(message: &'static str) -> Self {
        Self {
            message,
            target: PhantomData,
        }
    }

    fn reject<E: serde::de::Error>(&self) -> Result<T, E> {
        Err(E::custom(self.message))
    }
}

impl<'de, T: Deserialize<'de>> Visitor<'de> for TableOnly<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a table")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
        T::deserialize(MapAccessDeserializer::new(RefuseDatetime {
            inner: map,
            refusal: NotATable::Message(self.message),
        }))
    }

    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<T, E> {
        self.reject()
    }

    fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<T, E> {
        self.reject()
    }

    fn visit_i128<E: serde::de::Error>(self, _: i128) -> Result<T, E> {
        self.reject()
    }

    fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<T, E> {
        self.reject()
    }

    fn visit_u128<E: serde::de::Error>(self, _: u128) -> Result<T, E> {
        self.reject()
    }

    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<T, E> {
        self.reject()
    }

    fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<T, E> {
        self.reject()
    }

    fn visit_seq<A: SeqAccess<'de>>(self, _: A) -> Result<T, A::Error> {
        self.reject()
    }
}

/// A [`Preset`] that must be written as a table, for the safety reason given
/// on [`TableOnly`].
struct PresetTable(Preset);

impl<'de> Deserialize<'de> for PresetTable {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer
            .deserialize_any(TableOnly::new("a preset must be a table of settings"))
            .map(Self)
    }
}

/// The presets, by name.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(transparent))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PresetsConfig {
    /// Preset name to preset. Ordered by name, because the order of the tables
    /// in the file is not kept by the parser.
    pub by_name: BTreeMap<String, Preset>,
}

impl<'de> Deserialize<'de> for PresetsConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let tables: BTreeMap<String, PresetTable> =
            deserializer.deserialize_any(TableOnly::new("presets must be a table of presets"))?;
        Ok(Self {
            by_name: tables
                .into_iter()
                .map(|(name, PresetTable(preset))| (name, preset))
                .collect(),
        })
    }
}

impl PresetsConfig {
    /// Returns `true` if there are no presets.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    /// The preset called `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Preset> {
        self.by_name.get(name)
    }

    /// Every preset with its name, in name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Preset)> {
        self.by_name
            .iter()
            .map(|(name, preset)| (name.as_str(), preset))
    }

    /// Returns `true` if any preset sets an environment variable.
    #[must_use]
    pub fn any_sets_env(&self) -> bool {
        self.by_name.values().any(|preset| !preset.env.is_empty())
    }

    /// Push a warning for each environment variable that cannot be given to a
    /// program. It names the preset and the variable, never the value.
    pub(crate) fn warn_about_unusable_env(&self, warnings: &mut Vec<String>) {
        for (preset, settings) in self.iter() {
            let preset = printable(preset);
            for (name, value) in settings.env.vars() {
                let shown = printable_variable(name);
                if let Some(fault) = EnvFault::in_name(name).or_else(|| EnvFault::in_value(value)) {
                    warnings.push(match fault {
                        EnvFault::EmptyName => format!(
                            "presets.{preset}.env: a variable with an empty name cannot be set"
                        ),
                        EnvFault::ForbiddenInName => format!(
                            "presets.{preset}.env: the name \"{shown}\" holds '=' or a NUL \
                             character, so the variable cannot be set as written"
                        ),
                        EnvFault::NulInValue => format!(
                            "presets.{preset}.env: the value of \"{shown}\" holds a NUL \
                             character, so the variable cannot be set as written"
                        ),
                    });
                }
            }
        }
    }

    /// Check every preset.
    ///
    /// # Errors
    ///
    /// The first [`PresetError`], in name order.
    pub fn validate(&self, custom_themes: &CustomThemesConfig) -> Result<(), PresetError> {
        self.iter()
            .try_for_each(|(name, preset)| preset.validate(name, custom_themes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, ConfigError, load_config_layers, save_config};

    fn full_preset() -> Preset {
        Preset {
            dark_theme: Some("dracula".to_owned()),
            light_theme: Some("catppuccin-latte".to_owned()),
            bell: Some(BellMode::None),
            ligatures: Some(false),
            shell: Some("/bin/zsh".to_owned()),
            command: Some("ssh build-host".to_owned()),
            env: PresetEnv::new(BTreeMap::from([(
                "AWS_PROFILE".to_owned(),
                "work".to_owned(),
            )])),
        }
    }

    fn load(toml: &str) -> Config {
        Config::from_toml_str(toml).expect("the config loads")
    }

    fn rejection(toml: &str) -> String {
        match Config::from_toml_str(toml) {
            Err(ConfigError::Validation(message)) => message,
            other => panic!("expected a validation error, got {other:?}"),
        }
    }

    #[test]
    fn the_documented_keys_load() {
        let cfg = load(concat!(
            "[presets.work]\n",
            "shell = \"/bin/zsh\"\n",
            "command = \"ssh build-host\"\n",
            "env = { AWS_PROFILE = \"work\" }\n",
            "bell = \"none\"\n",
            "ligatures = false\n",
            "dark_theme = \"dracula\"\n",
            "light_theme = \"catppuccin-latte\"\n",
        ));

        assert_eq!(cfg.presets.get("work"), Some(&full_preset()));
        assert_eq!(cfg.presets.get("home"), None);
    }

    #[test]
    fn presets_are_listed_by_name_whatever_the_file_order() {
        let cfg = load("[presets.zulu]\n[presets.alpha]\n[presets.mike]\n");

        let names: Vec<&str> = cfg.presets.iter().map(|(name, _)| name).collect();

        assert_eq!(names, ["alpha", "mike", "zulu"]);
    }

    #[test]
    fn presets_survive_a_save_and_reload() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let mut cfg = Config::default();
        cfg.presets.by_name.insert("work".to_owned(), full_preset());
        cfg.presets
            .by_name
            .insert("bare".to_owned(), Preset::default());

        save_config(&cfg, Some(&path)).expect("save");
        let (loaded, _warnings) = load_config_layers(&[path]).expect("load");

        assert_eq!(loaded.presets, cfg.presets);
    }

    #[test]
    fn on_off_and_unset_ligatures_stay_distinct_through_a_save_and_reload() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let cases = [("on", Some(true)), ("off", Some(false)), ("unset", None)];
        let mut cfg = Config::default();
        for (name, ligatures) in cases {
            cfg.presets.by_name.insert(
                name.to_owned(),
                Preset {
                    ligatures,
                    ..Preset::default()
                },
            );
        }

        save_config(&cfg, Some(&path)).expect("save");
        let saved: toml::Table =
            toml::from_str(&std::fs::read_to_string(&path).expect("read")).expect("parse");
        let (loaded, _warnings) = load_config_layers(&[path]).expect("load");

        for (name, ligatures) in cases {
            assert_eq!(
                loaded.presets.get(name).expect(name).ligatures,
                ligatures,
                "{name}"
            );
            // `[font]` has a key of the same name, so look under the preset only.
            assert_eq!(
                saved["presets"][name]
                    .get("ligatures")
                    .and_then(toml::Value::as_bool),
                ligatures,
                "{name}"
            );
        }
    }

    #[test]
    fn ligatures_of_the_wrong_type_are_rejected_without_quoting_them() {
        let error = Config::from_toml_str("[presets.work]\nligatures = \"SECRET\"\n")
            .expect_err("a string is not a toggle");

        let shown = error.to_string();
        assert!(
            shown.contains("presets.work.ligatures: invalid type: string, expected a boolean"),
            "{shown}"
        );
        assert!(!shown.contains("SECRET"), "{shown}");
        assert!(!format!("{error:?}").contains("SECRET"));
    }

    #[test]
    fn a_later_file_with_presets_hides_the_earlier_ones_entirely() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let system = dir.path().join("system.toml");
        let user = dir.path().join("user.toml");
        std::fs::write(
            &system,
            "[presets.shared]\nshell = \"/bin/sh\"\n[presets.system_only]\n",
        )
        .expect("write");
        std::fs::write(&user, "[presets.shared]\ncommand = \"top\"\n").expect("write");

        let (cfg, _warnings) = load_config_layers(&[system, user]).expect("load");

        let names: Vec<&str> = cfg.presets.iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["shared"]);
        let shared = cfg.presets.get("shared").expect("shared");
        assert_eq!(shared.command.as_deref(), Some("top"));
        assert_eq!(shared.shell, None, "presets are not merged key by key");
    }

    #[test]
    fn a_later_file_without_presets_keeps_the_earlier_ones() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let system = dir.path().join("system.toml");
        let user = dir.path().join("user.toml");
        std::fs::write(&system, "[presets.work]\nshell = \"/bin/sh\"\n").expect("write");
        std::fs::write(&user, "[font]\nsize = 14.0\n").expect("write");

        let (cfg, _warnings) = load_config_layers(&[system, user]).expect("load");

        assert!(cfg.presets.get("work").is_some());
    }

    #[test]
    fn deleting_the_last_preset_does_not_bring_back_those_of_an_earlier_file() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let system = dir.path().join("system.toml");
        let user = dir.path().join("user.toml");
        std::fs::write(&system, "[presets.work]\n").expect("write");
        let (mut cfg, _warnings) = load_config_layers(std::slice::from_ref(&system)).expect("load");
        assert!(!cfg.presets.is_empty());

        cfg.presets.by_name.clear();
        save_config(&cfg, Some(&user)).expect("save");
        let (loaded, _warnings) = load_config_layers(&[system, user]).expect("load");

        assert!(loaded.presets.is_empty(), "{:?}", loaded.presets);
    }

    #[test]
    fn an_unknown_dark_theme_is_rejected() {
        let message = rejection("[presets.work]\ndark_theme = \"no-such-theme\"\n");

        assert_eq!(
            message,
            "presets.work.dark_theme=\"no-such-theme\" is not a recognized theme slug"
        );
    }

    #[test]
    fn an_unknown_light_theme_is_rejected() {
        let message = rejection("[presets.work]\nlight_theme = \"no-such-theme\"\n");

        assert_eq!(
            message,
            "presets.work.light_theme=\"no-such-theme\" is not a recognized theme slug"
        );
    }

    #[test]
    fn a_blank_name_is_rejected() {
        for toml in ["[presets.\"\"]\n", "[presets.\"  \\t\"]\n"] {
            assert_eq!(
                rejection(toml),
                "presets: a preset's name must not be empty or only spaces",
                "{toml:?}"
            );
        }
    }

    #[test]
    fn an_unusable_preset_is_not_saved() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let mut cfg = Config::default();
        cfg.presets
            .by_name
            .insert(" ".to_owned(), Preset::default());

        assert!(save_config(&cfg, Some(&path)).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn an_unknown_key_in_a_preset_is_ignored() {
        let cfg = load("[presets.work]\ncolour_of_the_day = \"mauve\"\nshell = \"/bin/sh\"\n");

        let work = cfg.presets.get("work").expect("work");
        assert_eq!(work.shell.as_deref(), Some("/bin/sh"));
    }

    #[test]
    fn debug_output_shows_env_names_and_no_values() {
        let cfg = load("[presets.work]\nenv = { API_TOKEN = \"SECRET-ENV\" }\n");

        for shown in [format!("{cfg:?}"), format!("{cfg:#?}")] {
            assert!(shown.contains("API_TOKEN"), "{shown}");
            assert!(!shown.contains("SECRET-ENV"), "{shown}");
        }
    }

    #[test]
    fn debug_output_shows_that_a_command_is_set_and_not_the_command() {
        let cfg = load("[presets.work]\nshell = \"/bin/zsh\"\ncommand = \"login SECRET\"\n");

        for shown in [format!("{cfg:?}"), format!("{cfg:#?}")] {
            assert!(!shown.contains("SECRET"), "{shown}");
            assert!(shown.contains("/bin/zsh"), "{shown}");
        }
        let preset = format!("{:?}", cfg.presets.get("work"));
        assert!(preset.contains("command: Some(<hidden>)"), "{preset}");
        let unset = format!("{:?}", Preset::default());
        assert!(unset.contains("command: None"), "{unset}");
    }

    fn warnings_of(toml: &str) -> Vec<String> {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, toml).expect("write");
        let (cfg, warnings) = load_config_layers(&[path]).expect("the config still loads");
        assert!(cfg.presets.get("work").is_some(), "setup");
        warnings
    }

    #[test]
    fn a_malformed_variable_is_warned_about_by_name_and_never_by_value() {
        for (line, expected) in [
            (
                "\"\" = \"SECRET\"",
                "presets.work.env: a variable with an empty name",
            ),
            (
                "\"A=SECRET\" = \"SECRET\"",
                "presets.work.env: the name \"A=\u{2026}\"",
            ),
            (
                "\"B\\u0000C\" = \"SECRET\"",
                "presets.work.env: the name \"B\\0C\"",
            ),
            (
                "TOKEN = \"SECRET\\u0000\"",
                "presets.work.env: the value of \"TOKEN\"",
            ),
            (
                "\"C\\u001b\" = \"SECRET\\u0000\"",
                "presets.work.env: the value of \"C\\u{1b}\"",
            ),
        ] {
            let warnings = warnings_of(&format!("[presets.work.env]\n{line}\n"));

            assert_eq!(warnings.len(), 1, "{line}: {warnings:?}");
            assert!(warnings[0].starts_with(expected), "{line}: {warnings:?}");
            assert!(!warnings[0].contains("SECRET"), "{warnings:?}");
        }
    }

    #[test]
    fn usable_variables_are_loaded_without_a_warning() {
        let warnings = warnings_of("[presets.work]\nenv = { A = \"\", b_2 = \"x = y\" }\n");

        assert!(warnings.is_empty(), "{warnings:?}");
    }

    fn assert_rejected_without_quoting(toml: &str, message: &str) {
        let error = Config::from_toml_str(toml).expect_err("the value is not a table");

        let shown = error.to_string();
        assert!(shown.contains(message), "{toml:?}: {shown}");
        assert!(!shown.contains("SECRET-ENV"), "{shown}");
        assert!(!shown.contains("90210"), "{shown}");
        let debugged = format!("{error:?}");
        assert!(!debugged.contains("SECRET-ENV"), "{debugged}");
        assert!(!debugged.contains("90210"), "{debugged}");
    }

    #[test]
    fn a_value_where_a_preset_table_belongs_is_rejected_without_quoting_it() {
        for toml in [
            "[presets]\nenv = \"TOKEN=SECRET-ENV\"\n",
            "[presets]\nenv = 90210\n",
            "[presets]\nenv = 90210.5\n",
            "[presets]\nenv = [\"TOKEN=SECRET-ENV\"]\n",
        ] {
            assert_rejected_without_quoting(toml, "a preset must be a table of settings");
        }
    }

    /// Read as a preset, this would be no parse error: `env` would be a preset
    /// named `env` whose theme is `SECRET`, and validation would quote it.
    #[test]
    fn a_list_written_as_a_preset_is_not_loaded_and_quoted_as_a_theme_name() {
        let error = Config::from_toml_str("[presets]\nenv = [\"SECRET\"]\n")
            .expect_err("a list is not a preset");

        let shown = error.to_string();
        assert!(
            shown.contains("a preset must be a table of settings"),
            "{shown}"
        );
        assert!(!shown.contains("SECRET"), "{shown}");
        assert!(!format!("{error:?}").contains("SECRET"));
    }

    #[test]
    fn a_value_where_the_presets_section_belongs_is_rejected_without_quoting_it() {
        for toml in [
            "presets = \"TOKEN=SECRET-ENV\"\n",
            "presets = 90210\n",
            "presets = [\"TOKEN=SECRET-ENV\"]\n",
        ] {
            assert_rejected_without_quoting(toml, "presets must be a table of presets");
        }
    }

    #[test]
    fn a_bad_value_inside_a_preset_keeps_its_own_message_and_position() {
        let error = Config::from_toml_str("[presets.work]\nshell = \"/bin/sh\"\nbell = \"loud\"\n")
            .expect_err("there is no such bell");

        assert_eq!(
            error.to_string(),
            "TOML parse error: line 3, column 8: presets.work.bell: unknown variant, \
             expected one of `visual`, `none`, `audio`, `both`"
        );
    }

    #[test]
    fn an_env_of_the_wrong_type_is_rejected_without_quoting_it() {
        let cases = [
            (
                "[presets.x]\nenv = \"TOKEN=SECRET-ENV\"\n",
                "SECRET-ENV",
                "presets.x.env: invalid type: string, expected a map",
            ),
            (
                "[presets.x]\nenv = { TOKEN = 90210 }\n",
                "90210",
                "presets.x.env.TOKEN: invalid type: integer, expected a string",
            ),
            (
                "[presets.x.env]\nTOKEN = 90210\n",
                "90210",
                "presets.x.env.TOKEN: invalid type: integer, expected a string",
            ),
            (
                "[presets.x.env]\nTOKEN = [\"SECRET-ENV\"]\n",
                "SECRET-ENV",
                "presets.x.env.TOKEN: invalid type: sequence, expected a string",
            ),
        ];

        for (toml, secret, message) in cases {
            let error = Config::from_toml_str(toml).expect_err("the env has the wrong type");

            let shown = error.to_string();
            assert!(shown.contains(message), "{shown}");
            assert!(!shown.contains(secret), "{shown}");
            let debugged = format!("{error:?}");
            assert!(!debugged.contains(secret), "{debugged}");
        }
    }

    /// Each form of date and time TOML has.
    const DATES: [&str; 4] = [
        "1979-05-27T07:32:00Z",
        "1979-05-27T07:32:00",
        "1979-05-27",
        "07:32:00",
    ];

    /// `toml` hands `serde` a date as a table with a private key, which must
    /// not be read as a table the user wrote, nor be shown.
    #[test]
    fn a_date_or_time_where_a_table_belongs_is_rejected() {
        for date in DATES {
            for (toml, message) in [
                (
                    format!("presets = {date}\n"),
                    "line 1, column 11: presets: presets must be a table of presets",
                ),
                (
                    format!("[presets]\nenv = {date}\n"),
                    "line 2, column 7: presets.env: a preset must be a table of settings",
                ),
                (
                    format!("[presets.x]\nenv = {date}\n"),
                    "line 2, column 7: presets.x.env: invalid type: datetime, expected a map",
                ),
                (
                    format!("keybindings = {date}\n"),
                    "line 1, column 15: keybindings: invalid type: datetime, expected a map",
                ),
            ] {
                let error = Config::from_toml_str(&toml).expect_err(&toml);
                assert_eq!(
                    error.to_string(),
                    format!("TOML parse error: {message}"),
                    "{toml:?}"
                );
            }
        }
    }

    /// The key `toml` uses for a date is not part of its public API, so a new
    /// version may rename it without notice. This test is here so that such an
    /// upgrade fails loudly: with the old name kept, a date would load as a
    /// table again.
    #[test]
    fn toml_hands_over_a_date_under_the_key_that_is_refused() {
        #[derive(Deserialize)]
        struct One {
            v: BTreeMap<String, String>,
        }

        for date in DATES {
            let one: One = toml::from_str(&format!("v = {date}")).expect(date);

            let keys: Vec<&str> = one.v.keys().map(String::as_str).collect();
            assert_eq!(keys, [TOML_DATETIME_KEY], "{date}");
        }
    }

    #[test]
    fn names_that_look_like_dates_are_kept() {
        let cfg = load(concat!(
            "[presets.1979-05-27]\n",
            "env = { datetime = \"a\", \"$__toml\" = \"1979-05-27\" }\n",
            "[presets.datetime]\n",
        ));

        let env = cfg.presets.get("1979-05-27").expect("kept").env.vars();
        assert_eq!(env.len(), 2);
        assert!(cfg.presets.get("datetime").is_some());
    }
}
