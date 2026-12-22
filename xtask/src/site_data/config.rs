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
//! free-form map, like `[keybindings]`, has no options of its own.
//!
//! Top-level values that are not tables are not sections, and
//! [`NOT_SECTIONS`] says why each is left out. A top-level value that is
//! neither a section nor listed there is an error, so a new one is never
//! dropped without a word.
//!
//! The order of `properties` in the schema is declaration order only when
//! `serde_json` keeps insertion order, which is why xtask enables its
//! `preserve_order` feature.

use color_eyre::{
    eyre::{bail, eyre},
    Result,
};
use freminal_common::config::Config;
use regex::Regex;
use serde_json::Value;

use super::output;

/// The top-level properties of `Config` that are not sections, and why none
/// of them is published.
const NOT_SECTIONS: [(&str, &str); 2] = [
    // A file-format marker the program maintains; there is nothing to choose.
    ("version", "a file-format marker, not a setting"),
    // Set by the home-manager module, not by users, so it has no place in a
    // reference for people writing a configuration file.
    ("managed_by", "set by the home-manager module, not by users"),
];

/// The section whose value is a free-form map from action names to key
/// combinations: it has no options, and points at the keybindings page.
const KEYBINDINGS_SECTION: &str = "keybindings";

/// What follows the doc comment of the keybindings section.
const KEYBINDINGS_POINTER: &str = " See the [keybindings reference](/docs/keybindings/) for every action and its default shortcut.";

/// The configuration reference for [`Config`].
pub(super) fn config() -> Result<output::ConfigFile> {
    let schema = schemars::schema_for!(Config).to_value();
    let defaults = toml::Value::try_from(Config::default())
        .map_err(|error| eyre!("Config::default() does not serialise to TOML: {error}"))?;
    sections(&schema, &defaults)
}

/// The sections of the configuration described by `schema`, with defaults
/// read from `defaults`.
fn sections(schema: &Value, defaults: &toml::Value) -> Result<output::ConfigFile> {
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
        let description = description(property);
        sections.push(output::ConfigSection {
            key: name.clone(),
            description: if name == KEYBINDINGS_SECTION {
                format!("{description}{KEYBINDINGS_POINTER}")
            } else {
                description
            },
            options: options(
                schema,
                definition,
                defaults.get(name.as_str()),
                &mut Vec::new(),
            )?,
        });
    }
    Ok(output::ConfigFile { sections })
}

/// The options of the table `definition`, with the defaults found in
/// `defaults`. `prefix` is the dotted path of the table inside its section; an
/// option in a nested table is listed under its full dotted path.
fn options(
    schema: &Value,
    definition: &Value,
    defaults: Option<&toml::Value>,
    prefix: &mut Vec<String>,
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
            options.extend(self::options(schema, resolved, default, prefix)?);
        } else {
            let path = prefix.join(".");
            options.push(option(schema, &path, property, resolved, default)?);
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
) -> Result<output::ConfigOption> {
    let description = description(property);
    Ok(output::ConfigOption {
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
        for keyword in ["anyOf", "oneOf"] {
            if let Some(alternatives) = node.get(keyword).and_then(Value::as_array) {
                return alternatives
                    .iter()
                    .any(|alternative| accepts(root, alternative, instance));
            }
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

        let error = sections(&schema, &toml::Value::Table(toml::Table::new())).unwrap_err();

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

        let file = sections(&schema, &defaults).unwrap();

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

        let file = sections(&schema, &toml::Value::Table(toml::Table::new())).unwrap();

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

        let error = sections(&schema, &toml::Value::Table(toml::Table::new())).unwrap_err();

        assert!(error.to_string().contains("`odd`"), "{error}");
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
