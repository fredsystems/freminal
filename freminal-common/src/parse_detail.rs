// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The text of a TOML parse error, for config, layout and state files.
//!
//! Values are dropped, keys never are. Any value in a file may be a secret
//! (a password, a token in an environment variable), and the text ends up in
//! logs and toasts that get shared, so none is shown. A key is what the reader
//! needs to find and fix the fault, so it is always named where it can be.
//!
//! `toml::de::Error` must not be formatted anywhere else: its `Display` prints
//! the offending source line.

/// Where and why a config, layout or state file failed to parse.
///
/// No value from the file is in it, so it is safe to log and to show: any
/// value may be a secret. It does name the key that is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseDetail {
    message: String,
    /// The path to the key, when the file is well-formed enough to have one.
    key_path: Option<String>,
    /// 1-based line and column of the start of the error, when it has a span.
    position: Option<(usize, usize)>,
}

impl ParseDetail {
    pub(crate) fn new(error: &toml::de::Error, source: &str) -> Self {
        let position = error.span().map(|span| {
            let mut start = span.start.min(source.len());
            while !source.is_char_boundary(start) {
                start -= 1;
            }
            let before = &source[..start];
            let line = before.matches('\n').count() + 1;
            let line_start = before.rfind('\n').map_or(0, |i| i + 1);
            (line, before[line_start..].chars().count() + 1)
        });
        Self {
            message: without_values(error.message()),
            key_path: error.span().and_then(|span| key_path(source, &span)),
            position,
        }
    }
}

impl std::fmt::Display for ParseDetail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some((line, column)) = self.position {
            write!(f, "line {line}, column {column}: ")?;
        }
        if let Some(key_path) = &self.key_path {
            write!(f, "{key_path}: ")?;
        }
        f.write_str(&self.message)
    }
}

/// Shown in place of a message that quotes a value and cannot be taken apart.
const UNREADABLE_PARSE_MESSAGE: &str = "the value is not one this key accepts";

/// A `serde` or `toml` error message with any value from the file removed.
///
/// These forms quote a value, and every other message holds only fixed text
/// and key names:
///
/// - `invalid type: <what was found>, expected <what>`
/// - `invalid value: <what was found>, expected <what>`
/// - ``unknown variant `<value>`, expected <accepted names>``
///
/// where `<what was found>` is `string "<escaped>"`, a noun followed by the
/// value in backticks, or a noun alone. A value can hold any text, including
/// the words that follow it, so its end is never searched for.
fn without_values(message: &str) -> String {
    for prefix in ["invalid type: ", "invalid value: "] {
        if let Some(found) = message.strip_prefix(prefix) {
            return split_found(found).map_or_else(
                || UNREADABLE_PARSE_MESSAGE.to_owned(),
                |(kind, expected)| format!("{prefix}{kind}, expected {expected}"),
            );
        }
    }
    if let Some(rest) = message.strip_prefix("unknown variant `") {
        // The value is not escaped, so it is read from the other end: the
        // message ends with the accepted names, which are fixed text.
        return rest
            .rsplit_once("`, expected ")
            .filter(|(_, names)| is_name_list(names))
            .map_or_else(
                || UNREADABLE_PARSE_MESSAGE.to_owned(),
                |(_, names)| format!("unknown variant, expected {names}"),
            );
    }
    message.to_owned()
}

/// Split `<what was found>, expected <what>` into the kind of value found,
/// without the value, and what was expected.
fn split_found(found: &str) -> Option<(&str, &str)> {
    const EXPECTED: &str = ", expected ";

    if let Some(literal) = found.strip_prefix("string \"") {
        let mut escaped = false;
        let end = literal.find(|c| {
            let closes = c == '"' && !escaped;
            escaped = c == '\\' && !escaped;
            closes
        })?;
        return Some(("string", literal[end + 1..].strip_prefix(EXPECTED)?));
    }
    if let Some((kind, quoted)) = found.split_once(" `") {
        if !["boolean", "integer", "floating point", "character"].contains(&kind) {
            return None;
        }
        // The value of a character may itself be a backtick.
        let first = quoted.chars().next()?.len_utf8();
        let close = first + quoted[first..].find('`')?;
        let after = &quoted[close + 1..];
        let after = [" as i128", " as u128"]
            .iter()
            .find_map(|suffix| after.strip_prefix(suffix))
            .unwrap_or(after);
        return Some((kind, after.strip_prefix(EXPECTED)?));
    }
    let (kind, expected) = found.split_once(EXPECTED)?;
    [
        "byte array",
        "datetime",
        "unit value",
        "Option value",
        "newtype struct",
        "sequence",
        "map",
        "enum",
        "unit variant",
        "newtype variant",
        "tuple variant",
        "struct variant",
    ]
    .contains(&kind)
    .then_some((kind, expected))
}

/// Whether `text` is a list of accepted names as `serde` writes one:
/// `` `a` ``, `` `a` or `b` `` or ``one of `a`, `b`, `c` ``.
fn is_name_list(text: &str) -> bool {
    let (list, separator) = text
        .strip_prefix("one of ")
        .map_or((text, " or "), |list| (list, ", "));
    list.split(separator).all(|item| {
        item.strip_prefix('`')
            .and_then(|item| item.strip_suffix('`'))
            .is_some_and(|name| !name.contains(['`', ' ', '\n']))
    })
}

/// The longest key path an error shows, in characters. Keys come from the
/// file and may be of any length.
const MAX_KEY_PATH_CHARS: usize = 120;

/// The path to the entry of `source` whose value or key `span` covers, such
/// as `tabs[0].panes[1].env`.
///
/// The keys come from a parse of the whole document, so a file that is not
/// valid TOML gives no path: text cut out of its offending line could be part
/// of a value.
fn key_path(source: &str, span: &std::ops::Range<usize>) -> Option<String> {
    use toml::{
        Spanned,
        de::{DeTable, DeValue},
    };

    fn key_name(key: &str) -> String {
        let bare = !key.is_empty()
            && key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if bare {
            key.to_owned()
        } else {
            format!("{key:?}")
        }
    }

    fn in_value(value: &Spanned<DeValue<'_>>, at: &std::ops::Range<usize>) -> Option<String> {
        // The deepest match wins, since a table defined by a dotted header
        // has the same span as the table holding it.
        let below = match value.get_ref() {
            DeValue::Table(table) => in_table(table, at).map(|rest| format!(".{rest}")),
            DeValue::Array(array) => array.iter().enumerate().find_map(|(index, item)| {
                in_value(item, at).map(|rest| format!("[{index}]{rest}"))
            }),
            _ => None,
        };
        below.or_else(|| (value.span() == *at).then(String::new))
    }

    fn in_table(table: &DeTable<'_>, at: &std::ops::Range<usize>) -> Option<String> {
        table.iter().find_map(|(key, value)| {
            // Some errors, such as one naming a variant, are about the key.
            in_value(value, at)
                .or_else(|| (key.span() == *at).then(String::new))
                .map(|rest| format!("{}{rest}", key_name(key.get_ref())))
        })
    }

    let document = DeTable::parse(source).ok()?;
    let path = in_table(document.get_ref(), span)?;
    Some(match path.char_indices().nth(MAX_KEY_PATH_CHARS) {
        Some((cut, _)) => format!("{}...", &path[..cut]),
        None => path,
    })
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Deserialize)]
    struct One<T> {
        #[serde(rename = "v")]
        _v: T,
    }

    /// What `toml` itself says about `text`, before any value is removed.
    fn raw_message<T: serde::de::DeserializeOwned + std::fmt::Debug>(text: &str) -> String {
        toml::from_str::<T>(text)
            .expect_err(text)
            .message()
            .to_owned()
    }

    /// The message forms that quote a value. A dependency upgrade that words
    /// one differently must fail here, because `without_values` matches the
    /// wording.
    #[test]
    fn the_parse_messages_that_quote_a_value_are_worded_as_expected() {
        #[derive(Debug, Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Word {
            Yes,
            No,
        }

        let quoted = "v = \"a\\\"b`c\\nd, expected `x`\"";
        for (raw, shown) in [
            (
                raw_message::<One<f32>>(quoted),
                [
                    "invalid type: string \"a\\\"b`c\\nd, expected `x`\", expected f32",
                    "invalid type: string, expected f32",
                ],
            ),
            (
                raw_message::<One<u32>>("v = 1.5"),
                [
                    "invalid type: floating point `1.5`, expected u32",
                    "invalid type: floating point, expected u32",
                ],
            ),
            (
                raw_message::<One<u32>>("v = true"),
                [
                    "invalid type: boolean `true`, expected u32",
                    "invalid type: boolean, expected u32",
                ],
            ),
            (
                raw_message::<One<String>>("v = 7"),
                [
                    "invalid type: integer `7`, expected a string",
                    "invalid type: integer, expected a string",
                ],
            ),
            (
                raw_message::<One<u32>>("v = 99999999999999999999"),
                [
                    "invalid type: integer `99999999999999999999` as i128, expected u32",
                    "invalid type: integer, expected u32",
                ],
            ),
            (
                raw_message::<One<u32>>("v = -7"),
                [
                    "invalid value: integer `-7`, expected u32",
                    "invalid value: integer, expected u32",
                ],
            ),
            (
                raw_message::<One<String>>("v = [1]"),
                [
                    "invalid type: sequence, expected a string",
                    "invalid type: sequence, expected a string",
                ],
            ),
            (
                raw_message::<One<String>>("v = {}"),
                [
                    "invalid type: map, expected a string",
                    "invalid type: map, expected a string",
                ],
            ),
            (
                raw_message::<One<Word>>("v = \"a`, expected `b\\nc\""),
                [
                    "unknown variant `a`, expected `b\nc`, expected `yes` or `no`",
                    "unknown variant, expected `yes` or `no`",
                ],
            ),
        ] {
            assert_eq!(raw, shown[0]);
            assert_eq!(without_values(&raw), shown[1]);
        }
    }

    #[test]
    fn a_quoting_message_that_cannot_be_taken_apart_quotes_nothing() {
        for message in [
            "invalid type: string \"SECRET",
            "invalid type: string \"SECRET\" and more",
            "invalid type: integer `SECRET",
            "invalid type: SECRET, expected u32",
            "invalid type: thing `SECRET`, expected u32",
            "invalid value: SECRET",
            "unknown variant `SECRET`, there are no variants",
            "unknown variant `SECRET`, expected SECRET",
        ] {
            assert_eq!(
                without_values(message),
                UNREADABLE_PARSE_MESSAGE,
                "{message}"
            );
        }
    }

    #[test]
    fn a_long_key_path_is_cut() {
        let name = "k".repeat(2 * MAX_KEY_PATH_CHARS);
        let text = format!("[{name}]\nv = \"SECRET\"");
        let error =
            toml::from_str::<std::collections::BTreeMap<String, One<u32>>>(&text).expect_err(&text);

        let shown = ParseDetail::new(&error, &text).to_string();

        let path = &name[..MAX_KEY_PATH_CHARS];
        assert_eq!(
            shown,
            format!("line 2, column 5: {path}...: invalid type: string, expected u32")
        );
    }

    fn config_error(toml: &str) -> String {
        crate::config::Config::from_toml_str(toml)
            .expect_err(toml)
            .to_string()
    }

    /// The span of an error may be that of a key, not of its value.
    #[test]
    fn an_error_about_a_key_names_it() {
        for (toml, path) in [
            (
                "[presets.work]\nbell = { loud = \"MARKER\" }\n",
                "presets.work.bell.loud: ",
            ),
            (
                "[presets.work.bell.x]\ny = \"MARKER\"\n",
                "presets.work.bell",
            ),
            (
                "[presets.work]\nbell.loud = \"MARKER\"\n",
                "presets.work.bell",
            ),
        ] {
            let shown = config_error(toml);

            assert!(shown.contains(path), "{toml:?}: {shown}");
            assert!(!shown.contains("MARKER"), "{toml:?}: {shown}");
        }
    }

    #[test]
    fn an_error_inside_nested_arrays_names_the_entry() {
        type Nested = One<Vec<Vec<Vec<u32>>>>;
        for (toml, path) in [
            ("v = [[[\"MARKER\"]]]", "v[0][0][0]: "),
            ("v = [[], [[1], [2, \"MARKER\"]]]", "v[1][1][1]: "),
            ("v = [[\"MARKER\"]]", "v[0][0]: "),
        ] {
            let error = toml::from_str::<Nested>(toml).expect_err(toml);

            let shown = ParseDetail::new(&error, toml).to_string();
            assert!(shown.contains(path), "{toml:?}: {shown}");
            assert!(!shown.contains("MARKER"), "{toml:?}: {shown}");
        }
    }

    #[test]
    fn a_table_inside_nested_arrays_is_searched() {
        type Nested = One<Vec<Vec<One<u32>>>>;
        let toml = "v = [[{ v = \"MARKER\" }]]";
        let error = toml::from_str::<Nested>(toml).expect_err(toml);

        let shown = ParseDetail::new(&error, toml).to_string();

        assert!(shown.contains("v[0][0].v: "), "{shown}");
        assert!(!shown.contains("MARKER"), "{shown}");
    }
}
