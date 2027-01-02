// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `config.json`: the configuration reference.
//!
//! Built from the JSON Schema of [`freminal_common::config::Config`], which
//! `freminal-common` derives from the types themselves (its `schema` feature),
//! so the reference lists every option the program reads and says what its doc
//! comment says. The defaults come from the serialised `Config::default()`,
//! the same values the program starts with.
//!
//! # What is exported
//!
//! A section is a property of `Config` that is a table: `[font]`, `[cursor]`
//! and so on, in the order `Config` declares them. An option is a property of
//! a section, in the order the section declares them; an option inside a
//! nested table is exported with a dotted key (`a.b`). A section that is a
//! free-form map, like `[keybindings]` or `[presets]`, has no options of its
//! own; [`SECTION_POINTERS`] says what follows its description.
//!
//! Top-level values that are not tables are not sections, and
//! [`NOT_SECTIONS`] says why each is left out. A top-level value that is
//! neither a section nor listed there is an error, so a new one is never
//! dropped without a word.
//!
//! The order of `properties` in the schema is declaration order only when
//! `serde_json` keeps insertion order, which is why xtask enables its
//! `preserve_order` feature.
//!
//! # Where each published fact comes from
//!
//! - `description`, `type`, `default` and `values`: the schema and
//!   `Config::default()`, as above.
//! - `settings` and `since` of an option: its row in
//!   [`freminal_common::config_reference::OPTION_REFERENCES`], looked up by
//!   `section.key`. The tab and heading are the labels the Settings window
//!   shows. An option without a row, or a row without an option, is an error.
//! - `home_manager` of a section or option: the Home Manager module
//!   (`nix/home-manager-module.nix`), read by [`super::home_manager`]. A
//!   section or key the module sets that the configuration does not have is an
//!   error.

use std::collections::BTreeSet;

use color_eyre::{
    eyre::{bail, eyre},
    Result,
};
use freminal_common::config::Config;
use freminal_common::config_reference::{OptionReference, OPTION_REFERENCES};
use regex::Regex;
use serde_json::Value;

use super::{
    home_manager::{self, HomeManagerModule, PassedThrough},
    output,
};

/// The option reference rows and Home Manager data options are described
/// from, and which rows have been used so far.
struct Reference<'a> {
    /// One row per configuration option.
    rows: &'a [OptionReference],
    /// What the Home Manager module passes through.
    module: &'a HomeManagerModule,
    /// The keys of the rows that an exported option has used.
    used: BTreeSet<&'static str>,
}

/// The facts about one option that come from the reference rows and the Home
/// Manager module, not from the schema.
struct Located {
    /// The places the option is set in the Settings window.
    settings: Vec<output::ConfigSettingsLocation>,
    /// The Home Manager option, if the module sets it.
    home_manager: Option<String>,
    /// The release that introduced the option.
    since: String,
}

impl<'a> Reference<'a> {
    const fn new(rows: &'a [OptionReference], module: &'a HomeManagerModule) -> Self {
        Self {
            rows,
            module,
            used: BTreeSet::new(),
        }
    }

    /// The reference facts for option `path` of `section`, marking its row
    /// as used.
    fn locate(&mut self, section: &str, path: &str) -> Result<Located> {
        let key = format!("{section}.{path}");
        let Some(row) = self.rows.iter().find(|row| row.key == key) else {
            bail!(
                "`{key}` has no row in the option reference; add a row to \
                 `freminal_common::config_reference::OPTION_REFERENCES`"
            );
        };
        self.used.insert(row.key);
        Ok(Located {
            settings: row
                .settings
                .locations()
                .iter()
                .map(|location| output::ConfigSettingsLocation {
                    tab: location.tab().label().to_owned(),
                    group: location.group().map(|group| group.label().to_owned()),
                })
                .collect(),
            home_manager: self.module.key_option(section, path),
            since: row.since.to_string(),
        })
    }

    /// An error naming the first row no exported option used.
    fn check_every_row_used(&self) -> Result<()> {
        if let Some(stale) = self.rows.iter().find(|row| !self.used.contains(row.key)) {
            bail!(
                "the option reference has a row for `{}`, but no such option is exported; remove \
                 it from `freminal_common::config_reference::OPTION_REFERENCES`",
                stale.key
            );
        }
        Ok(())
    }
}

/// The release `workspace_version` is heading for: the version without its
/// pre-release suffix.
pub(super) fn release_core(workspace_version: &str) -> Result<semver::Version> {
    let version = semver::Version::parse(workspace_version).map_err(|error| {
        eyre!("the workspace version `{workspace_version}` is not semver: {error}")
    })?;
    Ok(semver::Version::new(
        version.major,
        version.minor,
        version.patch,
    ))
}

/// An error naming the first option whose `since` is later than the release
/// `workspace_version` is heading for.
pub(super) fn check_since_not_later(
    file: &output::ConfigFile,
    workspace_version: &str,
) -> Result<()> {
    let core = release_core(workspace_version)?;
    for section in &file.sections {
        for option in &section.options {
            let since = semver::Version::parse(&option.since).map_err(|error| {
                eyre!(
                    "`{}.{}` has a `since` that is not a version: {error}",
                    section.key,
                    option.key
                )
            })?;
            if since > core {
                bail!(
                    "`{}.{}` says it was introduced in {since}, which is later than the release \
                     the workspace is heading for ({core})",
                    section.key,
                    option.key
                );
            }
        }
    }
    Ok(())
}

/// An error when the Home Manager module passes through a section or key that
/// `sections` does not have.
fn check_module_matches(
    sections: &[output::ConfigSection],
    module: &HomeManagerModule,
) -> Result<()> {
    for (name, passed) in module.sections() {
        let Some(section) = sections.iter().find(|section| section.key == name) else {
            bail!(
                "the Home Manager module sets section `{name}`, which the configuration does not \
                 have"
            );
        };
        if let PassedThrough::Keys(keys) = passed {
            for key in keys {
                if !section.options.iter().any(|option| option.key == *key) {
                    bail!(
                        "the Home Manager module sets `{name}.{key}`, which the configuration \
                         does not have"
                    );
                }
            }
        }
    }
    Ok(())
}

/// The top-level properties of `Config` that are not sections, and why none
/// of them is published.
const NOT_SECTIONS: [(&str, &str); 2] = [
    // A file-format marker the program maintains; there is nothing to choose.
    ("version", "a file-format marker, not a setting"),
    // Set by the home-manager module, not by users, so it has no place in a
    // reference for people writing a configuration file.
    ("managed_by", "set by the home-manager module, not by users"),
];

/// The sections that are free-form maps and so have no options of their own,
/// each with what follows its doc comment to say where their contents are
/// described.
const SECTION_POINTERS: [(&str, &str); 3] = [
    // A map from action names to key combinations.
    (
        "keybindings",
        " See the [keybindings reference](/docs/keybindings/) for every action and its default shortcut.",
    ),
    // A map from preset names to presets.
    (
        "presets",
        " Each preset may set `dark_theme`, `light_theme`, `bell`, `ligatures`, `shell`, `command` and `env`. See [Presets](/docs/configuration/#presets).",
    ),
    // A map from theme names to themes. Its doc comment names the keys.
    (
        "custom_themes",
        " See [Custom themes](/docs/configuration/#custom-themes).",
    ),
];

/// The text that follows the doc comment of section `name`, empty for a
/// section that needs none.
fn section_pointer(name: &str) -> &'static str {
    SECTION_POINTERS
        .iter()
        .find(|(section, _)| *section == name)
        .map_or("", |(_, pointer)| pointer)
}

/// The configuration reference for [`Config`].
pub(super) fn config() -> Result<output::ConfigFile> {
    let schema = schemars::schema_for!(Config).to_value();
    let defaults = toml::Value::try_from(Config::default())
        .map_err(|error| eyre!("Config::default() does not serialise to TOML: {error}"))?;
    let module = home_manager::real_module()?;
    sections(
        &schema,
        &defaults,
        &mut Reference::new(OPTION_REFERENCES, &module),
    )
}

/// The sections of the configuration described by `schema`, with defaults
/// read from `defaults` and the facts about each option from `reference`.
fn sections(
    schema: &Value,
    defaults: &toml::Value,
    reference: &mut Reference<'_>,
) -> Result<output::ConfigFile> {
    let properties =
        object(schema, "properties").ok_or_else(|| eyre!("the Config schema has no properties"))?;
    let mut sections = Vec::new();
    for (name, property) in properties {
        let Some(definition) = resolve(schema, property) else {
            bail!("the schema of `{name}` cannot be resolved");
        };
        if definition.get("type").and_then(Value::as_str) != Some("object") {
            if NOT_SECTIONS.iter().any(|(listed, _)| listed == name) {
                continue;
            }
            bail!(
                "`{name}` is a top-level setting but not a table; make it a section, or add it \
                 to NOT_SECTIONS with the reason it is not published"
            );
        }
        sections.push(output::ConfigSection {
            key: name.clone(),
            description: format!("{}{}", description(property), section_pointer(name)),
            options: options(
                schema,
                definition,
                defaults.get(name.as_str()),
                &mut Vec::new(),
                name,
                reference,
            )?,
            home_manager: reference.module.section_option(name),
        });
    }
    check_module_matches(&sections, reference.module)?;
    reference.check_every_row_used()?;
    Ok(output::ConfigFile { sections })
}

/// The options of the table `definition`, with the defaults found in
/// `defaults`. `prefix` is the dotted path of the table inside its section; an
/// option in a nested table is listed under its full dotted path. `section`
/// is the table the options belong to.
fn options(
    schema: &Value,
    definition: &Value,
    defaults: Option<&toml::Value>,
    prefix: &mut Vec<String>,
    section: &str,
    reference: &mut Reference<'_>,
) -> Result<Vec<output::ConfigOption>> {
    let mut options = Vec::new();
    let Some(properties) = object(definition, "properties") else {
        return Ok(options);
    };
    for (name, property) in properties {
        let resolved = resolve(schema, property)
            .ok_or_else(|| eyre!("the schema of `{name}` cannot be resolved"))?;
        let default = defaults.and_then(|table| table.get(name.as_str()));
        prefix.push(name.clone());
        if resolved.get("properties").is_some() {
            options.extend(self::options(
                schema, resolved, default, prefix, section, reference,
            )?);
        } else {
            let path = prefix.join(".");
            let located = reference.locate(section, &path)?;
            options.push(option(schema, &path, property, resolved, default, located)?);
        }
        prefix.pop();
    }
    Ok(options)
}

/// One option: `property` is its entry in the table's `properties`, and
/// `resolved` what it points at.
fn option(
    schema: &Value,
    path: &str,
    property: &Value,
    resolved: &Value,
    default: Option<&toml::Value>,
    located: Located,
) -> Result<output::ConfigOption> {
    let description = description(property);
    Ok(output::ConfigOption {
        settings: located.settings,
        home_manager: located.home_manager,
        since: located.since,
        key: path.to_owned(),
        kind: type_name(schema, resolved)
            .ok_or_else(|| eyre!("`{path}` has a type this export cannot name: {resolved}"))?,
        default: default.map(|value| literal(value, resolved)),
        deprecated: is_deprecated(&description),
        description,
        values: enum_values(resolved),
    })
}

/// The published text of a schema node's doc comment.
fn description(node: &Value) -> String {
    let text = node
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default();
    plain_description(text)
}

/// Whether a description opens by saying the option is deprecated.
fn is_deprecated(description: &str) -> bool {
    let text = description.trim();
    text.starts_with("**Deprecated") || text.starts_with("Deprecated")
}

/// The members of the object stored under `key` in `node`.
fn object<'a>(node: &'a Value, key: &str) -> Option<&'a serde_json::Map<String, Value>> {
    node.get(key).and_then(Value::as_object)
}

/// What `node` stands for: the definition it points at when it is a `$ref`,
/// the single non-null, non-deprecated alternative of an `anyOf` (an optional
/// value), or itself.
///
/// A deprecated alternative is still accepted by the config loader (a legacy
/// spelling of the value) but is not the option's type, so it is ignored here.
fn resolve<'a>(schema: &'a Value, node: &'a Value) -> Option<&'a Value> {
    if let Some(reference) = node.get("$ref").and_then(Value::as_str) {
        let name = reference.strip_prefix("#/$defs/")?;
        return resolve(schema, schema.get("$defs")?.get(name)?);
    }
    if let Some(alternatives) = node.get("anyOf").and_then(Value::as_array) {
        let mut present = alternatives.iter().filter(|alternative| {
            alternative.get("type").and_then(Value::as_str) != Some("null")
                && alternative.get("deprecated") != Some(&Value::Bool(true))
        });
        let only = present.next()?;
        return if present.next().is_some() {
            None
        } else {
            resolve(schema, only)
        };
    }
    Some(node)
}

/// A readable name for the type of `node`: `boolean`, `integer`, `number`,
/// `string`, `array of <type>`, `table of <type>`. An enum is a `string`, and
/// an optional value has the type of the value it holds.
fn type_name(schema: &Value, node: &Value) -> Option<String> {
    if enum_alternatives(node).is_some() {
        return Some("string".to_owned());
    }
    let kind = match node.get("type")? {
        Value::String(kind) => kind.as_str(),
        Value::Array(kinds) => {
            let mut present = kinds
                .iter()
                .filter_map(Value::as_str)
                .filter(|k| *k != "null");
            let only = present.next()?;
            if present.next().is_some() {
                return None;
            }
            only
        }
        _ => return None,
    };
    match kind {
        "boolean" | "integer" | "number" | "string" => Some(kind.to_owned()),
        "array" => {
            let items = resolve(schema, node.get("items")?)?;
            Some(format!("array of {}", type_name(schema, items)?))
        }
        "object" => {
            let values = resolve(schema, node.get("additionalProperties")?)?;
            Some(format!("table of {}", type_name(schema, values)?))
        }
        _ => None,
    }
}

/// The alternatives of an enum of strings: the `oneOf` entries that each have a
/// `const`.
fn enum_alternatives(node: &Value) -> Option<&Vec<Value>> {
    node.get("oneOf")
        .and_then(Value::as_array)
        .filter(|alternatives| alternatives.iter().all(|alt| alt.get("const").is_some()))
}

/// The values of an enum option with their descriptions, in declaration order,
/// or none for any other option.
fn enum_values(node: &Value) -> Vec<output::ConfigValue> {
    enum_alternatives(node)
        .into_iter()
        .flatten()
        .filter_map(|alternative| {
            Some(output::ConfigValue {
                value: alternative.get("const")?.as_str()?.to_owned(),
                description: description(alternative),
            })
        })
        .collect()
}

/// `value` as the TOML literal a configuration file would hold. A number the
/// schema calls a single-precision float is written with the digits of that
/// float (`1.05`, not the double it widens to).
fn literal(value: &toml::Value, node: &Value) -> String {
    match value {
        toml::Value::Float(number) => {
            let precision = if node.get("format").and_then(Value::as_str) == Some("float") {
                FloatPrecision::Single
            } else {
                FloatPrecision::Double
            };
            float_literal(*number, precision)
        }
        other => other.to_string(),
    }
}

/// How many digits a float's text needs: those of the type the option holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FloatPrecision {
    /// A single-precision (`f32`) option, whose default widens to a double: the
    /// text is the shortest one that reads back as the same single.
    Single,
    /// A double-precision (`f64`) option: the text is the shortest one that
    /// reads back as the same double.
    Double,
}

/// A float as a TOML literal that keeps its fractional part (`12.0`).
fn float_literal(number: f64, precision: FloatPrecision) -> String {
    let shortest = match precision {
        // The shortest text that reads back as the same single-precision value.
        FloatPrecision::Single => number
            .to_string()
            .parse::<f32>()
            .map_or_else(|_| number.to_string(), |float| float.to_string()),
        FloatPrecision::Double => number.to_string(),
    };
    if shortest.contains(['.', 'e', 'E']) || !number.is_finite() {
        shortest
    } else {
        format!("{shortest}.0")
    }
}

/// `text`, a doc comment, without the Rustdoc syntax a reader of the site
/// cannot follow: a link whose target is not an absolute URL (`http://`,
/// `https://`) or a path on the site (`/`) becomes its text, and a bare
/// `` [`Item`] `` becomes `` `Item` ``.
///
/// A link's target runs to the parenthesis that closes the one opening it, so
/// `[the mode](Self::mode())` is one link. A link whose target is never closed
/// is left as written.
pub(super) fn plain_description(text: &str) -> String {
    // The pattern is a constant, so a failure to compile is a programming
    // error that the tests catch on their first run.
    let Ok(bare) = Regex::new(r"\[(`[^`\]]+`)\]") else {
        return text.to_owned();
    };
    let linked = strip_links(text);
    let mut plain = String::with_capacity(linked.len());
    let mut last = 0;
    for found in bare.find_iter(&linked) {
        plain.push_str(&linked[last..found.start()]);
        let code = &linked[found.start() + 1..found.end() - 1];
        let followed_by_link = linked[found.end()..].starts_with(['(', '[']);
        if followed_by_link {
            plain.push_str(found.as_str());
        } else {
            plain.push_str(code);
        }
        last = found.end();
    }
    plain.push_str(&linked[last..]);
    plain
}

/// `text` with each `[label](target)` whose target is not a web URL or a site
/// path replaced by its label.
fn strip_links(text: &str) -> String {
    let mut stripped = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        stripped.push_str(&rest[..open]);
        let from_bracket = &rest[open..];
        if let Some(link) = link_at(from_bracket) {
            let target = link.target;
            if target.starts_with("http://")
                || target.starts_with("https://")
                || target.starts_with('/')
            {
                stripped.push_str(&from_bracket[..link.length]);
            } else {
                stripped.push_str(link.label);
            }
            rest = &from_bracket[link.length..];
        } else {
            stripped.push('[');
            rest = &from_bracket[1..];
        }
    }
    stripped.push_str(rest);
    stripped
}

/// A `[label](target)` link found at the start of a text.
struct Link<'a> {
    /// The text between the brackets.
    label: &'a str,
    /// The text between the parentheses.
    target: &'a str,
    /// How many bytes the whole link takes, brackets and parentheses included.
    length: usize,
}

/// The link `text` starts with, which starts with `[`, if it holds one: a
/// non-empty label, then a target that runs to the parenthesis closing the one
/// that opens it.
fn link_at(text: &str) -> Option<Link<'_>> {
    let after_bracket = text.strip_prefix('[')?;
    let label_end = after_bracket.find(']')?;
    let label = &after_bracket[..label_end];
    if label.is_empty() {
        return None;
    }
    let target_start = 1 + label_end + 1;
    let after_label = text[target_start..].strip_prefix('(')?;
    let mut depth = 1_usize;
    for (offset, character) in after_label.char_indices() {
        match character {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(Link {
                        label,
                        target: &after_label[..offset],
                        length: target_start + 1 + offset + 1,
                    });
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use freminal_common::config_reference::{
        ReleaseVersion, SettingsControl, SettingsGroup, SettingsTab,
    };
    use serde_json::json;

    use super::*;

    fn real() -> output::ConfigFile {
        config().unwrap()
    }

    fn option_of<'a>(file: &'a output::ConfigFile, path: &str) -> &'a output::ConfigOption {
        let (section, key) = path.split_once('.').unwrap();
        file.sections
            .iter()
            .find(|candidate| candidate.key == section)
            .unwrap()
            .options
            .iter()
            .find(|option| option.key == key)
            .unwrap()
    }

    #[test]
    fn resolve_skips_a_deprecated_alternative_but_not_two_live_ones() {
        let schema = json!({});
        let with_legacy = json!({"anyOf": [
            {"type": "string"},
            {"type": "boolean", "deprecated": true}
        ]});
        assert_eq!(
            resolve(&schema, &with_legacy),
            Some(&json!({"type": "string"}))
        );
        let two = json!({"anyOf": [{"type": "string"}, {"type": "boolean"}]});
        assert_eq!(resolve(&schema, &two), None);
    }

    /// Whether `instance` satisfies `node`, for the parts of JSON Schema this
    /// crate's schemas use: `$ref` into `$defs`, `anyOf`, `oneOf`, `const` and
    /// `type`. A node using anything else accepts nothing, so a new keyword
    /// fails the test instead of being waved through.
    fn accepts(
        root: &serde_json::Value,
        node: &serde_json::Value,
        instance: &serde_json::Value,
    ) -> bool {
        use serde_json::Value;
        if let Some(reference) = node.get("$ref").and_then(Value::as_str) {
            let Some(target) = reference
                .strip_prefix("#/$defs/")
                .and_then(|name| root.get("$defs")?.get(name))
            else {
                return false;
            };
            return accepts(root, target, instance);
        }
        let matches = |alternatives: &[Value]| {
            alternatives
                .iter()
                .filter(|alternative| accepts(root, alternative, instance))
                .count()
        };
        // `anyOf` needs at least one alternative to match, `oneOf` exactly one:
        // a schema whose alternatives overlap rejects what they both accept.
        if let Some(alternatives) = node.get("anyOf").and_then(Value::as_array) {
            return matches(alternatives) >= 1;
        }
        if let Some(alternatives) = node.get("oneOf").and_then(Value::as_array) {
            return matches(alternatives) == 1;
        }
        if let Some(constant) = node.get("const") {
            return constant == instance;
        }
        match node.get("type").and_then(Value::as_str) {
            Some("string") => instance.is_string(),
            Some("boolean") => instance.is_boolean(),
            Some("integer") => instance.is_i64() || instance.is_u64(),
            _ => false,
        }
    }

    #[test]
    fn one_of_accepts_exactly_one_matching_alternative_and_any_of_at_least_one() {
        let root = serde_json::json!({});
        let overlapping = serde_json::json!([
            {"const": "ask"},
            {"type": "string"}
        ]);
        let ask = serde_json::json!("ask");
        let deny = serde_json::json!("deny");
        let one_of = serde_json::json!({ "oneOf": overlapping });
        let any_of = serde_json::json!({ "anyOf": overlapping });
        // "ask" matches both alternatives: `oneOf` rejects it, `anyOf` does not.
        assert!(!accepts(&root, &one_of, &ask));
        assert!(accepts(&root, &any_of, &ask));
        // "deny" matches only the string alternative.
        assert!(accepts(&root, &one_of, &deny));
        assert!(accepts(&root, &any_of, &deny));
        // Nothing matching is rejected by both.
        assert!(!accepts(&root, &one_of, &serde_json::json!(1)));
        assert!(!accepts(&root, &any_of, &serde_json::json!(1)));
    }

    /// The schema node of `[security] allow_kitty_file_transfer`, with the root
    /// it points into.
    fn kitty_file_transfer_node() -> (serde_json::Value, serde_json::Value) {
        let root = schemars::schema_for!(Config).to_value();
        let security = root["properties"]["security"].clone();
        let name = security["$ref"]
            .as_str()
            .and_then(|reference| reference.strip_prefix("#/$defs/"))
            .unwrap_or_else(|| panic!("security is not a $ref: {security}"))
            .to_owned();
        let node = root["$defs"][name.as_str()]["properties"]["allow_kitty_file_transfer"].clone();
        (root, node)
    }

    #[test]
    fn the_file_transfer_schema_accepts_the_legacy_booleans_and_the_three_strings() {
        let (root, node) = kitty_file_transfer_node();
        for accepted in [
            serde_json::json!(true),
            serde_json::json!(false),
            serde_json::json!("allow"),
            serde_json::json!("ask"),
            serde_json::json!("deny"),
        ] {
            assert!(accepts(&root, &node, &accepted), "{accepted} in {node}");
        }
        for rejected in [
            serde_json::json!("maybe"),
            serde_json::json!(1),
            serde_json::json!("Allow"),
            serde_json::json!(null),
        ] {
            assert!(!accepts(&root, &node, &rejected), "{rejected} in {node}");
        }
    }

    #[test]
    fn the_file_transfer_schema_keeps_its_description_and_default_and_marks_the_boolean() {
        let (_, node) = kitty_file_transfer_node();
        let description = node["description"].as_str().unwrap_or_default();
        assert!(description.contains("image files"), "{node}");
        assert_eq!(node["default"], serde_json::json!("ask"), "{node}");
        let deprecated: Vec<_> = node["anyOf"]
            .as_array()
            .map(|alternatives| {
                alternatives
                    .iter()
                    .filter(|alternative| alternative["deprecated"] == true)
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(deprecated.len(), 1, "{node}");
        assert_eq!(deprecated[0]["type"], "boolean");
    }

    #[test]
    fn sections_follow_the_order_config_declares_them() {
        let file = real();

        let keys: Vec<&str> = file.sections.iter().map(|s| s.key.as_str()).collect();

        // Not alphabetical: that would mean the schema lost its order.
        assert_eq!(keys[..4], ["font", "cursor", "theme", "shell"]);
        let position = |key: &str| keys.iter().position(|candidate| *candidate == key).unwrap();
        assert!(position("keyboard") < position("selection"));
        assert!(position("selection") < position("keybindings"));
        assert!(keys.contains(&"startup") && keys.contains(&"onboarding"));
    }

    #[test]
    fn options_follow_the_order_their_section_declares_them() {
        let file = real();

        let font: Vec<&str> = file
            .sections
            .iter()
            .find(|s| s.key == "font")
            .unwrap()
            .options
            .iter()
            .map(|o| o.key.as_str())
            .collect();

        assert_eq!(font, ["family", "size", "ligatures", "line_height"]);
    }

    /// The node a schema property stands for: what its `$ref` points at, or
    /// the property itself. Written here on its own, so the inventory below
    /// does not share the exporter's reading of the schema.
    fn target<'a>(schema: &'a Value, property: &'a Value) -> &'a Value {
        property
            .get("$ref")
            .and_then(Value::as_str)
            .map_or(property, |reference| {
                &schema["$defs"][reference.strip_prefix("#/$defs/").unwrap()]
            })
    }

    /// Every `section.key` path of the settings in `Config`'s schema: the leaves
    /// of each table, nested tables joined with dots, unset optional fields
    /// included. Also returns the top-level properties that are not tables.
    fn schema_inventory(schema: &Value) -> (BTreeSet<String>, BTreeSet<String>) {
        fn leaves(schema: &Value, table: &Value, prefix: &str, found: &mut BTreeSet<String>) {
            let Some(properties) = table.get("properties").and_then(Value::as_object) else {
                return;
            };
            for (name, property) in properties {
                let path = format!("{prefix}.{name}");
                let node = target(schema, property);
                if node.get("properties").is_some() {
                    leaves(schema, node, &path, found);
                } else {
                    found.insert(path);
                }
            }
        }

        let mut paths = BTreeSet::new();
        let mut not_tables = BTreeSet::new();
        for (name, property) in schema["properties"].as_object().unwrap() {
            let node = target(schema, property);
            if node.get("type").and_then(Value::as_str) == Some("object") {
                leaves(schema, node, name, &mut paths);
            } else {
                not_tables.insert(name.clone());
            }
        }
        (paths, not_tables)
    }

    /// Whether `path` (`section.key`, nested keys dotted) is in `defaults`.
    fn has_default(defaults: &toml::Value, path: &str) -> bool {
        path.split('.')
            .try_fold(defaults, |value, key| value.get(key))
            .is_some()
    }

    #[test]
    fn every_leaf_field_appears_exactly_once() {
        let file = real();
        let schema = schemars::schema_for!(Config).to_value();
        let defaults = toml::Value::try_from(Config::default()).unwrap();
        let (inventory, not_tables) = schema_inventory(&schema);

        let mut exported: Vec<String> = file
            .sections
            .iter()
            .flat_map(|section| {
                section
                    .options
                    .iter()
                    .map(move |option| format!("{}.{}", section.key, option.key))
            })
            .collect();
        exported.sort();

        // Each setting in the schema is exported once, and nothing else is.
        let missing: Vec<&String> = inventory
            .iter()
            .filter(|path| !exported.contains(path))
            .collect();
        let unknown: Vec<&String> = exported
            .iter()
            .filter(|path| !inventory.contains(*path))
            .collect();
        let mut repeated: Vec<&String> = exported
            .windows(2)
            .filter(|pair| pair[0] == pair[1])
            .map(|pair| &pair[0])
            .collect();
        repeated.dedup();
        assert_eq!(
            missing,
            Vec::<&String>::new(),
            "settings in the schema that are not exported"
        );
        assert_eq!(
            unknown,
            Vec::<&String>::new(),
            "exported options that are not in the schema"
        );
        assert_eq!(
            repeated,
            Vec::<&String>::new(),
            "options exported more than once"
        );
        assert!(exported.len() > 70, "{}", exported.len());
        // The settings that are not tables are the ones the exporter lists.
        let listed: BTreeSet<String> = NOT_SECTIONS
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect();
        assert_eq!(not_tables, listed);
        // An option has a default exactly when `Config::default()` holds its key.
        for path in &exported {
            assert_eq!(
                option_of(&file, path).default.is_some(),
                has_default(&defaults, path),
                "{path}"
            );
        }
    }

    #[test]
    fn font_size_is_a_number_defaulting_to_12_point_0() {
        let file = real();

        let size = option_of(&file, "font.size");

        assert_eq!(size.kind, "number");
        assert_eq!(size.default.as_deref(), Some("12.0"));
        assert!(!size.deprecated);
        assert!(size.values.is_empty());
        // A single-precision default is written as typed, not as the double.
        assert_eq!(
            option_of(&file, "font.line_height").default.as_deref(),
            Some("1.05")
        );
    }

    #[test]
    fn an_enum_option_lists_every_value_with_its_description() {
        let file = real();

        let shape = option_of(&file, "cursor.shape");

        assert_eq!(shape.kind, "string");
        assert_eq!(shape.default.as_deref(), Some("\"block\""));
        let values: Vec<&str> = shape.values.iter().map(|v| v.value.as_str()).collect();
        assert_eq!(values, ["block", "underline", "bar"]);
        assert!(shape.values.iter().all(|v| !v.description.is_empty()));
    }

    #[test]
    fn types_defaults_and_unset_options_are_exported() {
        let file = real();

        assert_eq!(option_of(&file, "font.ligatures").kind, "boolean");
        assert_eq!(
            option_of(&file, "font.ligatures").default.as_deref(),
            Some("true")
        );
        assert_eq!(option_of(&file, "scrollback.limit").kind, "integer");
        assert_eq!(
            option_of(&file, "scrollback.limit").default.as_deref(),
            Some("10000")
        );
        assert_eq!(
            option_of(&file, "theme.dark_name").default.as_deref(),
            Some("\"catppuccin-mocha\"")
        );
        assert_eq!(
            option_of(&file, "notifications.osc99_filters").kind,
            "array of string"
        );
        assert_eq!(
            option_of(&file, "notifications.osc99_filters")
                .default
                .as_deref(),
            Some("[]")
        );
        // An optional value has the type it holds, and no default when unset.
        let family = option_of(&file, "font.family");
        assert_eq!(family.kind, "string");
        assert_eq!(family.default, None);
    }

    #[test]
    fn a_deprecated_option_is_marked() {
        let file = real();

        assert!(option_of(&file, "logging.write_to_file").deprecated);
        assert!(option_of(&file, "theme.name").deprecated);
        assert!(!option_of(&file, "font.size").deprecated);
        assert!(!option_of(&file, "logging.level").deprecated);
    }

    #[test]
    fn no_section_or_option_is_without_a_description() {
        let file = real();

        for section in &file.sections {
            assert_ne!(section.description.trim().len(), 0, "[{}]", section.key);
            for option in &section.options {
                assert_ne!(
                    option.description.trim().len(),
                    0,
                    "{}.{}",
                    section.key,
                    option.key
                );
                for value in &option.values {
                    assert_ne!(
                        value.description.trim().len(),
                        0,
                        "{}.{}",
                        section.key,
                        option.key
                    );
                }
            }
        }
    }

    #[test]
    fn the_keybindings_section_has_no_options_and_points_at_its_page() {
        let file = real();

        let section = file
            .sections
            .iter()
            .find(|section| section.key == "keybindings")
            .unwrap();

        assert_eq!(section.options.len(), 0);
        assert!(section.description.contains("(/docs/keybindings/)"));
        assert!(section
            .description
            .starts_with("Keyboard shortcut overrides."));
    }

    #[test]
    fn the_presets_section_has_no_options_and_points_at_its_docs() {
        let file = real();

        let section = file
            .sections
            .iter()
            .find(|section| section.key == "presets")
            .unwrap();

        assert_eq!(section.options.len(), 0);
        assert!(section.description.starts_with("Presets: "));
        assert!(section.description.ends_with(section_pointer("presets")));
        assert!(section
            .description
            .ends_with("See [Presets](/docs/configuration/#presets)."));
        for key in [
            "dark_theme",
            "light_theme",
            "bell",
            "shell",
            "command",
            "env",
        ] {
            assert!(section.description.contains(&format!("`{key}`")), "{key}");
        }
        assert_eq!(
            section.home_manager.as_deref(),
            Some("programs.freminal.settings.presets")
        );
    }

    #[test]
    fn custom_themes_name_their_home_manager_option_and_theme_names_are_open() {
        let file = real();

        let section = file
            .sections
            .iter()
            .find(|section| section.key == "custom_themes")
            .unwrap();
        assert_eq!(section.options.len(), 0);
        assert_eq!(
            section.home_manager.as_deref(),
            Some("programs.freminal.settings.custom_themes")
        );
        assert!(section
            .description
            .ends_with("See [Custom themes](/docs/configuration/#custom-themes)."));
        // A custom theme can be named too, so no list of values is published.
        for path in ["theme.dark_name", "theme.light_name"] {
            let option = option_of(&file, path);
            assert_eq!(option.kind, "string", "{path}");
            assert!(option.values.is_empty(), "{path}");
        }
    }

    #[test]
    fn the_home_manager_module_lists_exactly_the_built_in_themes() {
        let module = include_str!("../../../nix/home-manager-module.nix").replace("\r\n", "\n");
        let list = module
            .split_once("themeSlugs = [\n")
            .and_then(|(_, rest)| rest.split_once("];"))
            .expect("the module has a themeSlugs list")
            .0;
        let listed: Vec<&str> = list
            .lines()
            .map(|line| line.trim().trim_matches('"'))
            .filter(|slug| !slug.is_empty())
            .collect();

        let mut built_in: Vec<&str> = freminal_common::themes::all_themes()
            .iter()
            .map(|theme| theme.slug.as_ref())
            .collect();
        built_in.sort_unstable();

        assert_eq!(listed, built_in);
    }

    #[test]
    fn the_presets_pointer_names_exactly_the_keys_a_preset_has() {
        let schema = schemars::schema_for!(freminal_common::preset::Preset).to_value();
        let keys: BTreeSet<&str> = object(&schema, "properties")
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();

        // Every other piece between backticks is one that they enclose.
        let named: BTreeSet<&str> = section_pointer("presets")
            .split('`')
            .skip(1)
            .step_by(2)
            .collect();

        assert_eq!(named, keys);
    }

    #[test]
    fn only_the_listed_top_level_settings_are_left_out_of_the_sections() {
        let schema = schemars::schema_for!(Config).to_value();
        let file = real();

        let properties = object(&schema, "properties").unwrap();
        let left_out: BTreeSet<&str> = properties
            .keys()
            .map(String::as_str)
            .filter(|name| !file.sections.iter().any(|section| section.key == *name))
            .collect();

        let listed: BTreeSet<&str> = NOT_SECTIONS.iter().map(|(name, _)| *name).collect();
        assert_eq!(left_out, listed);
    }

    #[test]
    fn an_unlisted_top_level_setting_that_is_not_a_table_is_an_error() {
        let schema = json!({
            "properties": {
                "version": { "type": "integer" },
                "surprise": { "type": "boolean", "description": "New." },
            }
        });

        let error = synthetic(&schema, &empty_defaults(), &[]).unwrap_err();

        let message = error.to_string();
        assert!(
            message.contains("`surprise`") && message.contains("NOT_SECTIONS"),
            "{message}"
        );
    }

    #[test]
    fn a_nested_table_is_exported_with_dotted_keys() {
        let schema = json!({
            "$defs": {
                "Outer": {
                    "type": "object",
                    "properties": {
                        "inner": { "$ref": "#/$defs/Inner", "description": "The inner table." },
                        "flat": { "type": "boolean", "description": "Flat." }
                    }
                },
                "Inner": {
                    "type": "object",
                    "properties": {
                        "leaf": { "type": "integer", "description": "A leaf." }
                    }
                }
            },
            "properties": {
                "outer": { "$ref": "#/$defs/Outer", "description": "The outer section." }
            }
        });
        let defaults: toml::Value =
            toml::from_str("[outer]\nflat = true\n[outer.inner]\nleaf = 7\n").unwrap();

        let file = synthetic(&schema, &defaults, &["outer.inner.leaf", "outer.flat"]).unwrap();

        let options = &file.sections[0].options;
        let keys: Vec<&str> = options.iter().map(|o| o.key.as_str()).collect();
        assert_eq!(keys, ["inner.leaf", "flat"]);
        assert_eq!(options[0].default.as_deref(), Some("7"));
        assert_eq!(options[0].kind, "integer");
    }

    #[test]
    fn a_map_is_a_table_of_its_value_type_and_an_optional_enum_lists_its_values() {
        let schema = json!({
            "$defs": {
                "Mode": {
                    "oneOf": [
                        { "const": "a", "type": "string", "description": "First." },
                        { "const": "b", "type": "string", "description": "Second." }
                    ]
                },
                "S": {
                    "type": "object",
                    "properties": {
                        "map": {
                            "type": "object",
                            "additionalProperties": { "type": "string" },
                            "description": "A map."
                        },
                        "mode": {
                            "anyOf": [{ "$ref": "#/$defs/Mode" }, { "type": "null" }],
                            "description": "An optional enum."
                        }
                    }
                }
            },
            "properties": { "s": { "$ref": "#/$defs/S", "description": "Section." } }
        });

        let file = synthetic(&schema, &empty_defaults(), &["s.map", "s.mode"]).unwrap();

        let options = &file.sections[0].options;
        assert_eq!(options[0].kind, "table of string");
        assert_eq!(options[1].kind, "string");
        assert_eq!(options[1].default, None);
        let values: Vec<&str> = options[1].values.iter().map(|v| v.value.as_str()).collect();
        assert_eq!(values, ["a", "b"]);
    }

    #[test]
    fn a_type_the_export_cannot_name_is_an_error_naming_the_option() {
        let schema = json!({
            "$defs": {
                "S": {
                    "type": "object",
                    "properties": { "odd": { "type": ["string", "integer"], "description": "x" } }
                }
            },
            "properties": { "s": { "$ref": "#/$defs/S", "description": "Section." } }
        });

        let error = synthetic(&schema, &empty_defaults(), &["s.odd"]).unwrap_err();

        assert!(error.to_string().contains("`odd`"), "{error}");
    }

    /// A schema with section `t` holding boolean option `a`.
    fn one_option_schema() -> Value {
        json!({
            "$defs": {
                "T": {
                    "type": "object",
                    "properties": { "a": { "type": "boolean", "description": "A." } }
                }
            },
            "properties": { "t": { "$ref": "#/$defs/T", "description": "Section." } }
        })
    }

    #[test]
    fn an_option_without_a_reference_row_is_an_error_naming_the_key() {
        let error = synthetic(&one_option_schema(), &empty_defaults(), &[]).unwrap_err();

        let message = error.to_string();
        assert!(message.contains("`t.a`"), "{message}");
        assert!(message.contains("OPTION_REFERENCES"), "{message}");
    }

    #[test]
    fn a_reference_row_without_an_option_is_an_error_naming_the_row() {
        let error =
            synthetic(&one_option_schema(), &empty_defaults(), &["t.a", "t.ghost"]).unwrap_err();

        let message = error.to_string();
        assert!(message.contains("`t.ghost`"), "{message}");
        assert!(message.contains("OPTION_REFERENCES"), "{message}");
    }

    #[test]
    fn the_module_filling_in_synthetic_options_sets_their_home_manager_paths() {
        let module = home_manager::parse(
            "cfg = config.programs.freminal;\ns = cfg.settings;\nx = { inherit (s.t) a; };\nresult = { t = x; };\n",
        )
        .unwrap();
        let rows = rows_for(&["t.a"]);

        let file = sections(
            &one_option_schema(),
            &empty_defaults(),
            &mut Reference::new(&rows, &module),
        )
        .unwrap();

        assert_eq!(
            file.sections[0].home_manager.as_deref(),
            Some("programs.freminal.settings.t")
        );
        assert_eq!(
            file.sections[0].options[0].home_manager.as_deref(),
            Some("programs.freminal.settings.t.a")
        );
    }

    #[test]
    fn a_module_key_the_configuration_does_not_have_is_an_error() {
        let module = home_manager::parse(
            "cfg = config.programs.freminal;\ns = cfg.settings;\nx = { inherit (s.t) a nope; };\nresult = { t = x; };\n",
        )
        .unwrap();
        let rows = rows_for(&["t.a"]);

        let error = sections(
            &one_option_schema(),
            &empty_defaults(),
            &mut Reference::new(&rows, &module),
        )
        .unwrap_err();

        assert!(error.to_string().contains("`t.nope`"), "{error}");
    }

    #[test]
    fn a_module_section_the_configuration_does_not_have_is_an_error() {
        let module = home_manager::parse(
            "cfg = config.programs.freminal;\ns = cfg.settings;\nx = { inherit (s.gone) a; };\nresult = { gone = x; };\n",
        )
        .unwrap();
        let rows = rows_for(&["t.a"]);

        let error = sections(
            &one_option_schema(),
            &empty_defaults(),
            &mut Reference::new(&rows, &module),
        )
        .unwrap_err();

        assert!(error.to_string().contains("`gone`"), "{error}");
    }

    /// Every real option has a row and every row has an option.
    #[test]
    fn the_exported_options_are_exactly_the_reference_rows() {
        let file = real();

        let mut exported: Vec<String> = file
            .sections
            .iter()
            .flat_map(|section| {
                section
                    .options
                    .iter()
                    .map(move |option| format!("{}.{}", section.key, option.key))
            })
            .collect();
        exported.sort();
        let mut rows: Vec<String> = OPTION_REFERENCES
            .iter()
            .map(|row| row.key.to_owned())
            .collect();
        rows.sort();

        assert_eq!(exported.len(), OPTION_REFERENCES.len());
        assert_eq!(exported, rows);
    }

    #[test]
    fn every_live_option_has_its_home_manager_path_and_keybindings_is_one_option() {
        let file = real();

        for section in &file.sections {
            for option in &section.options {
                if option.deprecated {
                    continue;
                }
                assert_eq!(
                    option.home_manager.as_deref(),
                    Some(
                        format!("programs.freminal.settings.{}.{}", section.key, option.key)
                            .as_str()
                    ),
                    "{}.{}",
                    section.key,
                    option.key
                );
            }
        }
        let keybindings = file
            .sections
            .iter()
            .find(|section| section.key == "keybindings")
            .unwrap();
        assert_eq!(
            keybindings.home_manager.as_deref(),
            Some("programs.freminal.settings.keybindings")
        );
    }

    /// The versions of the changelog, and the workspace version without its
    /// pre-release suffix.
    fn release_versions() -> (BTreeSet<semver::Version>, semver::Version) {
        let root = super::super::workspace_root().unwrap();
        let released = crate::changelog::load_data(root)
            .unwrap()
            .versions
            .iter()
            .map(|released| semver::Version::parse(&released.version).unwrap())
            .collect();
        let core = release_core(&super::super::workspace_version(root).unwrap()).unwrap();
        (released, core)
    }

    #[test]
    fn every_since_is_a_released_version_or_the_upcoming_one_and_none_is_later() {
        let (released, core) = release_versions();
        let file = real();

        for section in &file.sections {
            for option in &section.options {
                let since = semver::Version::parse(&option.since).unwrap();
                let name = format!("{}.{}", section.key, option.key);
                assert!(
                    released.contains(&since) || since == core,
                    "{name}: since {since} is neither released nor {core}"
                );
                assert!(since <= core, "{name}: since {since} is after {core}");
            }
        }
    }

    #[test]
    fn sample_options_carry_their_reference_facts() {
        let file = real();

        let paste = option_of(&file, "paste_guard.enabled");
        assert_eq!(paste.settings.len(), 1);
        assert_eq!(paste.settings[0].tab, "Security");
        assert_eq!(paste.settings[0].group.as_deref(), Some("Paste Guard"));
        assert_eq!(
            paste.home_manager.as_deref(),
            Some("programs.freminal.settings.paste_guard.enabled")
        );
        assert_eq!(paste.since, "0.9.0");

        assert_eq!(
            option_of(&file, "bell.on_command_finished").settings.len(),
            2
        );
        assert!(option_of(&file, "theme.name").settings.is_empty());
    }

    #[test]
    fn the_published_json_leaks_no_rust_names_or_source_paths() {
        let text = String::from_utf8(super::super::json_bytes(&real()).unwrap()).unwrap();

        for forbidden in [
            "freminal_common::",
            "freminal-common/",
            "/nix/store",
            "/build/",
            "/home/",
            "/Users/",
            "SettingsGroup",
            "SettingsTab",
            "NotShown",
            "OptionReference",
        ] {
            assert!(
                !text.contains(forbidden),
                "config.json contains `{forbidden}`"
            );
        }
        // A word ending in `.rs` is taken for a source path. A legitimate one in
        // a description fails here, loudly, so it can be reworded or this
        // pattern narrowed on purpose.
        let source_path = Regex::new(r"[\w/-]+\.rs\b").unwrap();
        if let Some(found) = source_path.find(&text) {
            panic!(
                "config.json contains a Rust source path: `{}`",
                found.as_str()
            );
        }
    }

    /// How many rows of the option reference name each release as the one that
    /// introduced the option, for every release already published. A row for
    /// a release that is not published yet is not counted, so cutting a
    /// release adds its entry here.
    /// The counts are pinned so that copying a neighbour's old `since` onto a
    /// new option, which the changelog cannot catch, fails this test.
    const ROWS_PER_RELEASE: [(&str, usize); 18] = [
        ("0.1.0", 10),
        ("0.1.1", 1),
        ("0.2.0", 1),
        ("0.3.0", 6),
        ("0.4.0", 4),
        ("0.5.0", 5),
        ("0.7.0", 2),
        ("0.8.0", 2),
        ("0.9.0", 26),
        ("0.10.0", 1),
        ("0.11.2", 1),
        ("0.12.0", 11),
        ("0.13.0", 7),
        ("0.13.1", 1),
        ("0.13.2", 3),
        ("0.13.3", 3),
        ("0.13.4", 10),
        ("0.14.0", 1),
    ];

    #[test]
    fn the_number_of_options_introduced_in_each_release_is_pinned() {
        let (released, core) = release_versions();
        let mut counted: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        for row in OPTION_REFERENCES {
            let since = row.since.to_string();
            let is_released = semver::Version::parse(&since)
                .map(|version| released.contains(&version))
                .unwrap();
            if is_released {
                *counted.entry(since).or_default() += 1;
            }
        }
        let pinned: std::collections::BTreeMap<String, usize> = ROWS_PER_RELEASE
            .iter()
            .map(|(release, count)| ((*release).to_owned(), *count))
            .collect();

        assert_eq!(
            counted, pinned,
            "the options introduced in each released version changed. A new option declares the \
             upcoming release ({core}, the workspace version without its pre-release suffix) as \
             its `since`, not an older one copied from a neighbour; only a correction of a wrong \
             `since` should change these counts. When a release is cut, add its count to \
             ROWS_PER_RELEASE"
        );
    }

    #[test]
    fn the_published_config_has_the_shapes_the_website_expects() {
        let json = serde_json::to_value(real()).unwrap();
        let tabs: BTreeSet<&str> = SettingsTab::ALL.iter().map(|tab| tab.label()).collect();
        let home_manager = Regex::new(r"^programs\.freminal\.settings(\.[a-z0-9_]+)+$").unwrap();
        let since = Regex::new(r"^\d+\.\d+\.\d+$").unwrap();

        let mut locations = 0;
        for section in json["sections"].as_array().unwrap() {
            if let Some(path) = section["home_manager"].as_str() {
                assert!(home_manager.is_match(path), "{path}");
            }
            for option in section["options"].as_array().unwrap() {
                let name = format!("{}.{}", section["key"], option["key"]);
                if let Some(path) = option["home_manager"].as_str() {
                    assert!(home_manager.is_match(path), "{name}: {path}");
                }
                assert!(
                    since.is_match(option["since"].as_str().unwrap()),
                    "{name}: {}",
                    option["since"]
                );
                for location in option["settings"].as_array().unwrap() {
                    locations += 1;
                    let tab = location["tab"].as_str().unwrap();
                    assert!(tabs.contains(tab), "{name}: unknown tab {tab}");
                    if let Some(heading) = location["group"].as_str() {
                        let group = SettingsGroup::ALL
                            .iter()
                            .find(|group| group.label() == heading && group.tab().label() == tab);
                        assert!(
                            group.is_some(),
                            "{name}: `{heading}` is not a heading of the {tab} tab"
                        );
                    }
                }
            }
        }
        assert!(locations > 50, "{locations}");
    }

    #[test]
    fn a_since_later_than_the_workspace_release_is_an_error_naming_the_option() {
        let file = real();

        assert!(check_since_not_later(&file, "0.14.0-beta.1").is_ok());
        assert!(check_since_not_later(&file, "9.0.0").is_ok());
        let error = check_since_not_later(&file, "0.1.0-beta.2").unwrap_err();
        let message = error.to_string();
        assert!(message.contains("later than the release"), "{message}");
        assert!(message.contains("0.1.0"), "{message}");
        assert!(check_since_not_later(&file, "not-a-version").is_err());
    }

    /// An empty set of defaults.
    fn empty_defaults() -> toml::Value {
        toml::Value::Table(toml::Table::new())
    }

    /// One reference row per key, none shown in the Settings window.
    fn rows_for(keys: &[&'static str]) -> Vec<OptionReference> {
        keys.iter()
            .map(|key| OptionReference {
                key,
                settings: SettingsControl::NotShown,
                since: ReleaseVersion::new(0, 1, 0),
            })
            .collect()
    }

    /// `schema` exported against reference rows for `keys` and a Home Manager
    /// module that sets nothing.
    fn synthetic(
        schema: &Value,
        defaults: &toml::Value,
        keys: &[&'static str],
    ) -> Result<output::ConfigFile> {
        let rows = rows_for(keys);
        let module = HomeManagerModule::default();
        sections(schema, defaults, &mut Reference::new(&rows, &module))
    }

    #[test]
    fn floats_keep_their_fractional_part_and_single_precision_digits() {
        assert_eq!(float_literal(12.0, FloatPrecision::Single), "12.0");
        assert_eq!(float_literal(0.5, FloatPrecision::Double), "0.5");
        assert_eq!(
            float_literal(f64::from(1.05_f32), FloatPrecision::Single),
            "1.05"
        );
        assert_eq!(float_literal(10.0, FloatPrecision::Double), "10.0");
    }

    #[test]
    fn rustdoc_links_become_plain_text_and_real_links_stay() {
        for (input, expected) in [
            ("See [`KeyAction`] for more.", "See `KeyAction` for more."),
            (
                "Use [`BindingMap::default()`].",
                "Use `BindingMap::default()`.",
            ),
            (
                "[Self::enabled](Self::enabled) is on.",
                "Self::enabled is on.",
            ),
            (
                "[`Item`](crate::module::Item) is a type.",
                "`Item` is a type.",
            ),
            (
                "Read [the docs](https://example.com/x) first.",
                "Read [the docs](https://example.com/x) first.",
            ),
            (
                "See [keybindings](/docs/keybindings/).",
                "See [keybindings](/docs/keybindings/).",
            ),
            (
                "A [`x`][ref] reference link stays.",
                "A [`x`][ref] reference link stays.",
            ),
            ("Nothing to change `here`.", "Nothing to change `here`."),
            (
                "An array [1, 2] is not a link.",
                "An array [1, 2] is not a link.",
            ),
        ] {
            assert_eq!(plain_description(input), expected, "{input}");
        }
    }

    #[test]
    fn a_rustdoc_link_destination_may_hold_balanced_parentheses() {
        for (input, expected) in [
            ("See [the mode](Self::mode()).", "See the mode."),
            ("See [`f`](crate::f(a, (b))) now.", "See `f` now."),
            ("[a](x()) and [b](y(())) end", "a and b end"),
        ] {
            assert_eq!(plain_description(input), expected, "{input}");
        }
    }

    #[test]
    fn a_web_link_keeps_balanced_parentheses_in_its_url() {
        for input in [
            "Read [the page](https://en.wikipedia.org/wiki/Foo_(bar)) first.",
            "See [it](/docs/a_(b)/) here.",
            "Two [a](https://x.example/(1)) and [b](http://y.example/(2)(3)).",
        ] {
            assert_eq!(plain_description(input), input, "{input}");
        }
    }

    #[test]
    fn an_unterminated_link_destination_is_left_as_it_is() {
        for input in [
            "See [the mode](Self::mode( for more.",
            "See [x](target",
            "See [x](https://e.example/(a) end",
            "A dangling [bracket and (paren.",
        ] {
            assert_eq!(plain_description(input), input, "{input}");
        }
    }

    #[test]
    fn no_published_description_has_rustdoc_link_syntax_left() {
        let file = real();

        for section in &file.sections {
            let texts = std::iter::once(&section.description).chain(
                section.options.iter().flat_map(|option| {
                    std::iter::once(&option.description)
                        .chain(option.values.iter().map(|v| &v.description))
                }),
            );
            for text in texts {
                assert!(!text.contains("[`"), "[{}]: {text}", section.key);
                assert!(!text.contains("](crate::"), "[{}]: {text}", section.key);
            }
        }
    }
}
