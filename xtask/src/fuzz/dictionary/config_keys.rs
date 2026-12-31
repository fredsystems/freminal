// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The keys of the configuration file, as the `config_toml` dictionary and
//! `config_example.toml` name them.
//!
//! The truth is the schema of [`Config`], derived from the types the loader
//! reads, so prose in a comment can never be taken for a key. Sections, keys
//! and keybinding actions are all derived; nothing here lists them by hand.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use freminal_common::config::{Config, ConfigError};
use freminal_common::custom_theme::CustomTheme;
use freminal_common::keybindings::KeyAction;
use freminal_common::preset::Preset;
use serde_json::Value;

/// The keys of every table of the configuration file, by table name. The top
/// level is the empty name. A map (`[keybindings]`, `[presets]`,
/// `[custom_themes]`) has no keys of its own, and the tables of the last two
/// are listed as `presets.*` and `custom_themes.*`.
fn schema_tables() -> BTreeMap<String, BTreeSet<String>> {
    let schema = schemars::schema_for!(Config).to_value();
    let mut tables = BTreeMap::new();
    collect(&schema, &schema, "", &mut tables);
    for (name, entry) in [
        ("presets.*", schemars::schema_for!(Preset).to_value()),
        (
            "custom_themes.*",
            schemars::schema_for!(CustomTheme).to_value(),
        ),
    ] {
        collect(&entry, &entry, name, &mut tables);
    }
    tables
}

/// Add the keys of the table `node`, and of the tables inside it, under `name`.
fn collect(
    root: &Value,
    node: &Value,
    name: &str,
    tables: &mut BTreeMap<String, BTreeSet<String>>,
) {
    let mut keys = BTreeSet::new();
    if let Some(properties) = node.get("properties").and_then(Value::as_object) {
        for (key, property) in properties {
            let target = resolve(root, property);
            if target.get("type").and_then(Value::as_str) == Some("object") {
                // A section, or a table inside one.
                let inner = if name.is_empty() {
                    key.clone()
                } else {
                    format!("{name}.{key}")
                };
                // A map inside a section is one key of it.
                if !name.is_empty() {
                    keys.insert(key.clone());
                }
                if name.is_empty() || target.get("properties").is_some() {
                    collect(root, target, &inner, tables);
                }
            } else {
                keys.insert(key.clone());
            }
        }
    }
    tables.insert(name.to_owned(), keys);
}

/// The definition `node` refers to, or `node` itself.
fn resolve<'a>(root: &'a Value, node: &'a Value) -> &'a Value {
    node.get("$ref")
        .and_then(Value::as_str)
        .and_then(|reference| reference.strip_prefix("#/$defs/"))
        .and_then(|name| root.get("$defs")?.get(name))
        .map_or(node, |target| resolve(root, target))
}

/// The bytes of every entry of a libFuzzer dictionary, as text.
///
/// An entry is `"token"` or `name="token"`; the token may hold `\\`, `\"` and
/// `\xNN`. Entry names are not looked at.
fn dictionary_tokens(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (_, quoted) = line.split_once('"').expect("a quoted entry");
            let quoted = quoted.strip_suffix('"').expect("a closing quote");
            unescape(quoted)
        })
        .collect()
}

/// A dictionary token with its escapes read.
fn unescape(token: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = token.bytes();
    while let Some(byte) = rest.next() {
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        match rest.next().expect("an escaped byte") {
            b'x' => {
                let digits = [rest.next(), rest.next()].map(|digit| digit.expect("a hex digit"));
                let digits = std::str::from_utf8(&digits).expect("ASCII digits");
                bytes.push(u8::from_str_radix(digits, 16).expect("a hex byte"));
            }
            escaped => bytes.push(escaped),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The names a set of configuration text uses.
#[derive(Debug, Default)]
struct Named {
    /// Table headers, by the section each opens or sits in.
    sections: BTreeSet<String>,
    /// Keys of settings.
    keys: BTreeSet<String>,
    /// Keys written as `section.key`.
    dotted: BTreeSet<String>,
    /// Keybinding actions.
    actions: BTreeSet<String>,
}

fn is_identifier(text: &str) -> bool {
    text.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The table name of a `[...]` header, if `line` is one.
fn header(line: &str) -> Option<&str> {
    let name = line.strip_prefix('[')?.strip_suffix(']')?;
    name.split('.').all(is_identifier).then_some(name)
}

/// What the tokens of the dictionary name.
///
/// The dictionary writes a setting as `key = ` and a keybinding action as
/// `action = "`. A bare word is taken for a key unless TOML itself gives it a
/// meaning, so that a key cannot escape the comparison by losing its `=`.
fn named_by_dictionary(tokens: &[String]) -> Named {
    let mut named = Named::default();
    for token in tokens {
        let token = token.trim_end_matches('\n');
        if let Some(table) = header(token) {
            let section = table.split('.').next().unwrap_or(table);
            named.sections.insert(section.to_owned());
        } else if let Some(action) = token.strip_suffix(" = \"").filter(|a| is_identifier(a)) {
            named.actions.insert(action.to_owned());
        } else if let Some(key) = token.strip_suffix(" = ") {
            if is_identifier(key) {
                named.keys.insert(key.to_owned());
            } else if key.split('.').all(is_identifier) {
                named.dotted.insert(key.to_owned());
            }
        } else if is_identifier(token) && !["true", "false", "inf", "nan"].contains(&token) {
            named.keys.insert(token.to_owned());
        }
    }
    named
}

/// The settings `config_example.toml` shows, commented out or not, as
/// `(table, key)` pairs, and the keybinding actions among them.
///
/// A setting is a line `key = value` or `# key = value` that parses as TOML,
/// possibly over several lines. Indented comment text is prose. A banner line
/// ends the table above it.
fn example_settings(text: &str) -> (BTreeSet<(String, String)>, BTreeSet<String>) {
    fn uncommented(line: &str) -> &str {
        line.strip_prefix("# ")
            .or_else(|| line.strip_prefix('#'))
            .unwrap_or(line)
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut table = String::new();
    let mut settings = BTreeSet::new();
    let mut actions = BTreeSet::new();
    for (index, line) in lines.iter().enumerate() {
        if line.starts_with("##") {
            table.clear();
            continue;
        }
        let body = uncommented(line);
        if let Some(name) = header(body) {
            table = match name.split_once('.') {
                Some((map @ ("presets" | "custom_themes"), _)) => format!("{map}.*"),
                _ => name.to_owned(),
            };
            continue;
        }
        let Some((key, _)) = body.split_once('=') else {
            continue;
        };
        let key = key.trim_end();
        if !is_identifier(key) {
            continue;
        }
        let mut entry = String::new();
        let parses = lines[index..]
            .iter()
            .take_while(|next| !next.starts_with("##"))
            .take(30)
            .any(|next| {
                entry.push_str(uncommented(next));
                entry.push('\n');
                toml::from_str::<toml::Table>(&entry).is_ok()
            });
        if !parses {
            continue;
        }
        if table == "keybindings" {
            actions.insert(key.to_owned());
        } else {
            settings.insert((table.clone(), key.to_owned()));
        }
    }
    (settings, actions)
}

/// The sections of the configuration: its top-level tables.
fn schema_sections(tables: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<String> {
    tables
        .keys()
        .filter(|name| !name.is_empty() && !name.contains('.'))
        .cloned()
        .collect()
}

/// `[table] key` for every setting of the configuration.
fn schema_settings(tables: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<(String, String)> {
    tables
        .iter()
        .flat_map(|(table, keys)| keys.iter().map(move |key| (table.clone(), key.clone())))
        .collect()
}

/// The settings whose doc comment opens by saying they are deprecated.
fn deprecated_settings() -> BTreeSet<(String, String)> {
    let schema = schemars::schema_for!(Config).to_value();
    let mut deprecated = BTreeSet::new();
    for (table, section) in schema["properties"].as_object().into_iter().flatten() {
        let properties = resolve(&schema, section)
            .get("properties")
            .and_then(Value::as_object);
        for (key, property) in properties.into_iter().flatten() {
            let description = property.get("description").and_then(Value::as_str);
            if description.is_some_and(|text| text.starts_with("**Deprecated")) {
                deprecated.insert((table.clone(), key.clone()));
            }
        }
    }
    deprecated
}

fn action_names() -> BTreeSet<String> {
    KeyAction::ALL
        .iter()
        .map(|action| action.name().to_owned())
        .collect()
}

/// Record the difference of `found` from `wanted`, in both directions.
fn differences(
    problems: &mut Vec<String>,
    what: &str,
    wanted: &BTreeSet<String>,
    found: &BTreeSet<String>,
) {
    for name in wanted.difference(found) {
        problems.push(format!("missing {what}: {name}"));
    }
    for name in found.difference(wanted) {
        problems.push(format!("extra {what}: {name}"));
    }
}

#[test]
fn the_dictionary_holds_the_sections_keys_and_actions_of_the_configuration() {
    let tables = schema_tables();
    let tokens = dictionary_tokens(include_str!("../../../../fuzz/dict/config_toml.dict"));
    let named = named_by_dictionary(&tokens);
    let mut problems = Vec::new();

    differences(
        &mut problems,
        "section",
        &schema_sections(&tables),
        &named.sections,
    );
    let settings = schema_settings(&tables);
    for (table, key) in &settings {
        if !named.keys.contains(key) {
            problems.push(format!("missing key: [{table}] {key}"));
        }
    }
    for key in &named.keys {
        if !settings.iter().any(|(_, wanted)| wanted == key) {
            problems.push(format!("extra key, in no section: {key}"));
        }
    }
    for dotted in &named.dotted {
        let known = dotted
            .split_once('.')
            .is_some_and(|(table, key)| settings.contains(&(table.to_owned(), key.to_owned())));
        if !known {
            problems.push(format!("extra dotted key: {dotted}"));
        }
    }
    differences(
        &mut problems,
        "[keybindings] action",
        &action_names(),
        &named.actions,
    );

    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn config_example_holds_the_sections_and_keys_of_the_configuration() {
    let tables = schema_tables();
    let text = include_str!("../../../../config_example.toml");
    let (settings, actions) = example_settings(text);
    let sections: BTreeSet<String> = text
        .lines()
        .filter_map(|line| header(line.strip_prefix("# ").unwrap_or(line)))
        .map(|name| name.split('.').next().unwrap_or(name).to_owned())
        .collect();
    let mut problems = Vec::new();

    differences(
        &mut problems,
        "section",
        &schema_sections(&tables),
        &sections,
    );
    let written = |pairs: &BTreeSet<(String, String)>| -> BTreeSet<String> {
        pairs
            .iter()
            .map(|(table, key)| format!("[{table}] {key}"))
            .collect()
    };
    // The example need not show a deprecated setting, though it may.
    let mut wanted = written(&schema_settings(&tables));
    for deprecated in written(&deprecated_settings()) {
        if !settings
            .iter()
            .any(|(table, key)| format!("[{table}] {key}") == deprecated)
        {
            wanted.remove(&deprecated);
        }
    }
    differences(&mut problems, "key", &wanted, &written(&settings));
    for action in actions.difference(&action_names()) {
        problems.push(format!("extra [keybindings] action: {action}"));
    }
    assert!(!actions.is_empty(), "the example binds no action");

    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn a_dictionary_token_is_unescaped_and_read_by_its_shape() {
    let tokens = dictionary_tokens(concat!(
        "# [comment] = \n",
        "a=\"[font]\\x0a\"\n",
        "\"size = \"\n",
        "b=\"copy = \\\"\"\n",
        "c=\"ansi\"\n",
        "d=\"font.size = \"\n",
        "e=\"true\"\n",
        "f=\"[1, 2]\"\n",
    ));

    let named = named_by_dictionary(&tokens);

    let set = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
    assert_eq!(named.sections, set(&["font"]));
    assert_eq!(named.keys, set(&["ansi", "size"]));
    assert_eq!(named.actions, set(&["copy"]));
    assert_eq!(named.dotted, set(&["font.size"]));
}

#[test]
fn the_example_reader_takes_settings_and_leaves_prose() {
    let (settings, actions) = example_settings(concat!(
        "version = 1\n",
        "[font]\n",
        "# size = 12.0\n",
        "#     indented = \"prose\"\n",
        "# Default = the one above.\n",
        "# [custom_themes.mine]\n",
        "# ansi = [\n",
        "#   \"#000000\",\n",
        "# ]\n",
        "## ####\n",
        "# managed_by = \"x\"\n",
        "# [keybindings]\n",
        "# copy = \"Ctrl+C\"\n",
    ));

    let wanted = [
        ("", "version"),
        ("font", "size"),
        ("custom_themes.*", "ansi"),
        ("", "managed_by"),
    ];
    assert_eq!(
        settings,
        wanted
            .iter()
            .map(|(table, key)| ((*table).to_owned(), (*key).to_owned()))
            .collect()
    );
    assert_eq!(actions, BTreeSet::from(["copy".to_owned()]));
}

/// The two names no table of the configuration is meant to read.
const UNREAD: [&str; 2] = ["enable", "command_finished"];

/// One value of each TOML type a key could hold, so that a key with any type
/// refuses at least one of them.
const PROBES: [&str; 5] = ["12345", "\"x\"", "true", "[1]", "{ a = 1 }"];

/// The keys of a theme that must be present for the theme to load at all.
const THEME_REQUIRED: [(&str, &str); 3] = [
    ("foreground", "\"#000000\""),
    ("background", "\"#ffffff\""),
    (
        "ansi",
        "[\"#000000\",\"#000000\",\"#000000\",\"#000000\",\"#000000\",\"#000000\",\
         \"#000000\",\"#000000\",\"#000000\",\"#000000\",\"#000000\",\"#000000\",\
         \"#000000\",\"#000000\",\"#000000\",\"#000000\"]",
    ),
];

/// A document that sets `key` to `value` in the table `table`.
fn document(table: &str, key: &str, value: &str) -> String {
    let header = table.replace('*', "probe");
    let mut text = if header.is_empty() {
        String::new()
    } else {
        format!("[{header}]\n")
    };
    if table == "custom_themes.*" {
        for (required, colour) in THEME_REQUIRED {
            if required != key {
                let _ = writeln!(text, "{required} = {colour}");
            }
        }
    }
    let _ = writeln!(text, "{key} = {value}");
    text
}

/// Whether the loader refuses `text` while parsing it.
fn refused_by_parsing(text: &str) -> bool {
    matches!(
        Config::from_toml_str(text),
        Err(ConfigError::ParseStr { .. })
    )
}

#[test]
fn no_table_reads_enable_or_command_finished() {
    let mut problems = Vec::new();
    for (table, keys) in schema_tables() {
        // `[keybindings]` and `[presets]` take any name; see the map test.
        if keys.is_empty() {
            continue;
        }
        for name in UNREAD {
            for value in PROBES {
                let text = document(&table, name, value);
                if let Err(error) = Config::from_toml_str(&text) {
                    problems.push(format!("[{table}] {name} = {value} is read: {error}"));
                }
            }
        }
        // The control: the same probes must be refused by a key that is read,
        // or this table proves nothing. The top level's tables are sections,
        // so it is controlled by its two plain keys.
        for key in &keys {
            let refused = PROBES
                .iter()
                .any(|value| refused_by_parsing(&document(&table, key, value)));
            if !refused {
                problems.push(format!("[{table}] control {key} refused no probe"));
            }
        }
        println!(
            "[{table}]: {UNREAD:?} ignored for every probe unless listed below; {} control keys",
            keys.len()
        );
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn the_maps_take_enable_and_command_finished_as_names_the_user_chooses() {
    for name in UNREAD {
        // A keybinding's value is a string, whatever the name, and a name
        // that is no action fails validation: neither name is a setting.
        assert!(refused_by_parsing(&document("keybindings", name, "1")));
        let bound = Config::from_toml_str(&document("keybindings", name, "\"Ctrl+A\""));
        assert!(
            matches!(&bound, Err(ConfigError::Validation(detail))
                if detail.contains(&format!("invalid action \"{name}\""))),
            "{name}: {bound:?}"
        );

        // Every entry of `[presets]` and `[custom_themes]` is a table with the
        // user's name for it.
        for table in ["presets", "custom_themes"] {
            assert!(refused_by_parsing(&document(table, name, "1")), "{table}");
        }
        let preset = format!("[presets.{name}]\nbell = \"none\"\n");
        let loaded = Config::from_toml_str(&preset).map(|config| config.presets.by_name.len());
        assert_eq!(loaded.ok(), Some(1), "{preset}");

        // A preset's `env` is a map of variable names to strings.
        assert!(refused_by_parsing(&document("presets.*.env", name, "1")));
        assert!(Config::from_toml_str(&document("presets.*.env", name, "\"x\"")).is_ok());
    }
    // The control: a known entry of each map loads with the right type and
    // refuses a wrong one.
    let copy = document("keybindings", "copy", "\"Ctrl+Shift+C\"");
    assert!(Config::from_toml_str(&copy).is_ok());
    assert!(refused_by_parsing(&document("keybindings", "copy", "1")));
    assert!(refused_by_parsing(&document("presets.*", "bell", "1")));
    assert!(refused_by_parsing(&document(
        "custom_themes.*",
        "foreground",
        "1"
    )));
}
