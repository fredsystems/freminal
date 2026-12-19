// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `docs/*.md`: the user documentation pages.
//!
//! Every Markdown file directly in `docs/` is copied byte for byte to
//! `docs/<name>.md` in the bundle, front matter included; the site reads the
//! front matter itself. Subdirectories, such as `docs/vt/`, are not pages and
//! are left alone. Anything else directly in `docs/` is an error, so a file is
//! never dropped without a word.
//!
//! # File names
//!
//! A page's name becomes its URL, so it must match `^[a-z0-9][a-z0-9-]*\.md$`.
//!
//! # Front matter
//!
//! A page starts with front matter: a line holding only `---`, then one
//! `key: value` line per key, then a line holding only `---`. The text after
//! the closing line is the page's body. Front matter is a deliberately small
//! subset of YAML, read by hand rather than by a YAML library:
//!
//! * the keys are `title`, `description` and `order`, each exactly once, in
//!   any order, and no others;
//! * every value is non-empty, and a line that is not `key: value` (a blank
//!   line, a comment, a list item) is an error; the key starts the line, with
//!   no indentation, and the colon is followed by a space or a tab;
//! * `title` and `description` are bare text, or text wrapped in a matching
//!   pair of double or single quotes, which are removed; there are no escapes,
//!   so a quoted value cannot contain its own quote character, and a
//!   double-quoted value cannot contain a backslash;
//! * `description` is at most 200 characters (characters, not bytes), and
//!   `title` is not blank;
//! * `order` is a non-negative integer, the page's place in the page list,
//!   written in decimal without leading zeros.
//!
//! The site reads the front matter with a real YAML parser, so the subset is
//! kept strict enough that both parsers see the same strings. A bare
//! `title` or `description` is therefore also refused when it:
//!
//! * contains `: ` or ` #`, or ends with `:` (YAML starts a mapping or a
//!   comment there);
//! * starts with a YAML indicator: one of ``, [ ] { } # & * ! | > % @ ` ``, or
//!   one of `-`, `?` and `:` followed by whitespace or nothing (`-x` is text,
//!   `- x` is a list item); a value that starts with a quote must be a
//!   properly quoted one;
//! * is one of `true`, `false`, `yes`, `no`, `on`, `off`, `null` or `~`, in
//!   any case, or looks like a number: YAML would read those as a boolean,
//!   null or a number and not as text. Quote the value to keep it text.

use std::{fs, path::Path};

use color_eyre::{
    eyre::{bail, Context},
    Result,
};
use regex::Regex;

/// The longest permitted `description`, in characters.
pub const MAX_DESCRIPTION_CHARS: usize = 200;

/// What a page's file name must match.
const FILE_NAME_PATTERN: &str = r"^[a-z0-9][a-z0-9-]*\.md$";

/// The keys a page's front matter holds.
const KEYS: [&str; 3] = ["title", "description", "order"];

/// The line that opens and closes front matter.
const FENCE: &str = "---";

/// One page of the user documentation.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct Doc {
    /// The file name, such as `install.md`.
    pub name: String,
    /// The front matter's `title`.
    pub title: String,
    /// The front matter's `description`.
    pub description: String,
    /// The text after the front matter.
    pub body: String,
    /// The whole file, which is what the bundle holds.
    pub bytes: Vec<u8>,
}

/// A page's front matter, with its values read. `order` is checked but not
/// kept: the bundle holds the file as written and the site reads it from there.
#[derive(Debug, Eq, PartialEq)]
struct FrontMatter {
    /// The page's title.
    title: String,
    /// The page's one-sentence description.
    description: String,
}

/// The pages directly in `docs/` under `root`, sorted by file name. A missing
/// `docs/` has no pages.
///
/// # Errors
///
/// Fails, naming every problem, when a file is not a valid page.
pub(super) fn docs(root: &Path) -> Result<Vec<Doc>> {
    let directory = root.join("docs");
    let listing = match fs::read_dir(&directory) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error).wrap_err_with(|| format!("failed to read {}", directory.display()));
        }
    };
    let mut paths = Vec::new();
    for item in listing {
        paths.push(item.wrap_err("failed to list docs/")?);
    }
    paths.sort_by_key(std::fs::DirEntry::file_name);

    let name_pattern =
        Regex::new(FILE_NAME_PATTERN).wrap_err("the page name pattern is invalid")?;
    let mut docs = Vec::new();
    let mut problems = Vec::new();
    for item in paths {
        if item.file_type()?.is_dir() {
            continue;
        }
        let Ok(name) = item.file_name().into_string() else {
            problems.push(format!(
                "docs/{}: the file name is not UTF-8",
                item.file_name().to_string_lossy()
            ));
            continue;
        };
        let label = format!("docs/{name}");
        if !name_pattern.is_match(&name) {
            problems.push(format!(
                "{label}: a page must be a Markdown file named like `install.md` \
                 (lowercase letters, digits and hyphens); this file is not one"
            ));
            continue;
        }
        let bytes = fs::read(item.path()).wrap_err_with(|| format!("failed to read {label}"))?;
        let Ok(text) = String::from_utf8(bytes.clone()) else {
            problems.push(format!("{label}: is not valid UTF-8"));
            continue;
        };
        match front_matter(&text) {
            Ok((front, body)) => docs.push(Doc {
                name,
                title: front.title,
                description: front.description,
                body: body.to_owned(),
                bytes,
            }),
            Err(problem) => problems.push(format!("{label}: {problem}")),
        }
    }
    if !problems.is_empty() {
        bail!(
            "docs/ has files that are not valid pages:\n{}",
            problems.join("\n")
        );
    }
    Ok(docs)
}

/// The front matter at the start of `text`, and the text after it.
///
/// # Errors
///
/// Returns what is wrong with the front matter.
fn front_matter(text: &str) -> Result<(FrontMatter, &str), String> {
    let mut lines = text.split_inclusive('\n');
    let opening = lines.next().unwrap_or_default();
    if line_text(opening) != FENCE {
        return Err(format!(
            "must start with front matter: a first line holding only `{FENCE}`"
        ));
    }
    let mut consumed = opening.len();
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    let mut closed = false;
    for line in lines {
        consumed += line.len();
        let content = line_text(line);
        if content == FENCE {
            closed = true;
            break;
        }
        let Some((key, value)) = content.split_once(':') else {
            return Err(format!("front matter line {content:?} is not `key: value`"));
        };
        if key.starts_with(char::is_whitespace) {
            return Err(format!(
                "front matter line {content:?} starts with whitespace; a key starts the line \
                 (indentation makes it part of another YAML value)"
            ));
        }
        if !value.is_empty() && !value.starts_with([' ', '\t']) {
            return Err(format!(
                "front matter line {content:?} needs a space or tab after the colon"
            ));
        }
        pairs.push((key.trim(), value.trim()));
    }
    if !closed {
        return Err(format!(
            "front matter is not closed: it needs a line holding only `{FENCE}`"
        ));
    }
    Ok((read_pairs(&pairs)?, &text[consumed..]))
}

/// `line` without its line ending.
fn line_text(line: &str) -> &str {
    line.trim_end_matches(['\n', '\r'])
}

/// The front matter the `key: value` pairs make.
fn read_pairs(pairs: &[(&str, &str)]) -> Result<FrontMatter, String> {
    for (index, (key, _)) in pairs.iter().enumerate() {
        if !KEYS.contains(key) {
            return Err(format!(
                "front matter key {key:?} is not allowed; use only {}",
                KEYS.join(", ")
            ));
        }
        if pairs[..index].iter().any(|(earlier, _)| earlier == key) {
            return Err(format!("front matter key `{key}` appears more than once"));
        }
    }
    let value = |key: &str| -> Result<&str, String> {
        let (_, value) = pairs
            .iter()
            .find(|(candidate, _)| *candidate == key)
            .ok_or_else(|| format!("front matter is missing `{key}`"))?;
        if value.is_empty() {
            return Err(format!("front matter `{key}` is empty"));
        }
        Ok(value)
    };

    let title = unquote("title", value("title")?)?;
    let description = unquote("description", value("description")?)?;
    if title.trim().is_empty() {
        return Err("front matter `title` is blank".to_owned());
    }
    if description.trim().is_empty() {
        return Err("front matter `description` is blank".to_owned());
    }
    let length = description.chars().count();
    if length > MAX_DESCRIPTION_CHARS {
        return Err(format!(
            "front matter `description` is {length} characters; \
             the most allowed is {MAX_DESCRIPTION_CHARS}"
        ));
    }
    let order_text = value("order")?;
    // Digits only, and no leading zero: YAML 1.1 reads `010` as octal.
    let plain_integer = order_text.chars().all(|c| c.is_ascii_digit())
        && (order_text == "0" || !order_text.starts_with('0'));
    if !plain_integer || order_text.parse::<u32>().is_err() {
        return Err(format!(
            "front matter `order` is {order_text:?}, not a non-negative integer \
             in decimal without leading zeros"
        ));
    }
    Ok(FrontMatter { title, description })
}

/// `value` without one matching pair of surrounding quotes. There are no
/// escapes, so a quoted value may not contain its own quote character.
fn unquote(key: &str, value: &str) -> Result<String, String> {
    let Some(quote) = value.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
        plain_scalar_problem(key, value)?;
        return Ok(value.to_owned());
    };
    let inner = value[quote.len_utf8()..]
        .strip_suffix(quote)
        .ok_or_else(|| {
            format!("front matter `{key}` opens with {quote} but does not end with it")
        })?;
    if inner.contains(quote) {
        return Err(format!(
            "front matter `{key}` contains {quote} inside its own quotes; \
             there are no escapes, so use the other kind of quote or none"
        ));
    }
    if quote == '"' && inner.contains('\\') {
        return Err(format!(
            "front matter `{key}` contains a backslash inside double quotes, which YAML \
             reads as an escape; use single quotes"
        ));
    }
    Ok(inner.to_owned())
}

/// The indicators that can never start a bare value (YAML 1.2.2 7.3.3, a plain
/// scalar's first character). The quotes are not here: a value that starts
/// with one is read as a quoted value, and is an error when it is not closed.
const PLAIN_FORBIDDEN_STARTS: &str = ",[]{}#&*!|>%@`";

/// The indicators that start a bare value only when a character that is not
/// whitespace follows: `-x` is text, `- x` is a list item.
const PLAIN_CONDITIONAL_STARTS: [char; 3] = ['-', '?', ':'];

/// The bare values YAML reads as a boolean or null, not as text.
const PLAIN_NON_TEXT: [&str; 8] = ["true", "false", "yes", "no", "on", "off", "null", "~"];

/// Why the bare (unquoted) `value` of `key` would be read as something other
/// than the same text by a YAML parser, or `Ok` when it would not.
fn plain_scalar_problem(key: &str, value: &str) -> Result<(), String> {
    let refuse = |why: &str| -> Result<(), String> {
        Err(format!(
            "front matter `{key}` is {value:?}, which YAML would not read as that text ({why}); \
             wrap it in quotes"
        ))
    };
    if value.contains(": ") || value.ends_with(':') {
        return refuse("it contains `:`");
    }
    if value.contains(" #") {
        return refuse("it contains ` #`");
    }
    if value
        .chars()
        .next()
        .is_some_and(|first| PLAIN_FORBIDDEN_STARTS.contains(first))
    {
        return refuse("it starts with a YAML indicator");
    }
    let mut characters = value.chars();
    if characters
        .next()
        .is_some_and(|first| PLAIN_CONDITIONAL_STARTS.contains(&first))
        && characters.next().is_none_or(char::is_whitespace)
    {
        return refuse("it starts with a YAML indicator");
    }
    if PLAIN_NON_TEXT
        .iter()
        .any(|word| value.eq_ignore_ascii_case(word))
    {
        return refuse("it is a boolean or null");
    }
    if looks_numeric(value) {
        return refuse("it is a number");
    }
    Ok(())
}

/// Whether a YAML parser would read `value` as a number.
fn looks_numeric(value: &str) -> bool {
    let digits = value.replace('_', "");
    let lowered = digits.to_ascii_lowercase();
    let unsigned = lowered.trim_start_matches(['+', '-']);
    digits.parse::<f64>().is_ok()
        || ["0x", "0o", "0b"].iter().any(|prefix| {
            unsigned
                .strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_hexdigit()))
        })
        || matches!(unsigned, ".inf" | ".nan")
        || is_sexagesimal(value)
        || is_date(value)
}

/// Whether `value` is digits joined by colons, like `12:30`, which YAML 1.1
/// reads as a base-60 number.
fn is_sexagesimal(value: &str) -> bool {
    value.contains(':')
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || c == ':' || c == '.')
        && value.chars().any(|c| c.is_ascii_digit())
}

/// Whether `value` starts like a YAML timestamp, `2026-01-31`.
fn is_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 10
        && bytes[..10]
            .iter()
            .enumerate()
            .all(|(index, byte)| match index {
                4 | 7 => *byte == b'-',
                _ => byte.is_ascii_digit(),
            })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(front: &str, body: &str) -> String {
        format!("---\n{front}---\n{body}")
    }

    fn valid_front() -> &'static str {
        "title: Install\ndescription: How to install freminal.\norder: 3\n"
    }

    #[test]
    fn a_valid_page_is_read_with_its_body() {
        let text = page(valid_front(), "# Install\n\nText.\n");

        let (front, body) = front_matter(&text).unwrap();

        assert_eq!(front.title, "Install");
        assert_eq!(front.description, "How to install freminal.");
        assert_eq!(body, "# Install\n\nText.\n");
    }

    #[test]
    fn keys_may_come_in_any_order_and_lines_may_end_in_crlf() {
        let text = "---\r\norder: 0\r\ndescription: D.\r\ntitle: T\r\n---\r\nBody\r\n";

        let (front, body) = front_matter(text).unwrap();

        assert_eq!(front.title, "T");
        assert_eq!(body, "Body\r\n");
    }

    #[test]
    fn values_may_be_wrapped_in_matching_quotes() {
        let text = page(
            "title: \"Quoted: title\"\ndescription: 'It''s'\norder: 1\n",
            "",
        );
        // `'It''s'` has a quote inside its quotes, which is not allowed.
        assert!(front_matter(&text)
            .unwrap_err()
            .contains("inside its own quotes"));

        let text = page(
            "title: \"Quoted: title\"\ndescription: 'Uses \"double\" quotes'\norder: 1\n",
            "",
        );
        let (front, _) = front_matter(&text).unwrap();
        assert_eq!(front.title, "Quoted: title");
        assert_eq!(front.description, "Uses \"double\" quotes");
    }

    #[test]
    fn a_quote_that_is_not_closed_is_an_error() {
        let text = page("title: \"Open\ndescription: D.\norder: 1\n", "");

        let error = front_matter(&text).unwrap_err();

        assert!(
            error.contains("`title`") && error.contains("does not end"),
            "{error}"
        );
    }

    #[test]
    fn a_missing_title_is_an_error() {
        let text = page("description: D.\norder: 1\n", "");

        assert_eq!(
            front_matter(&text).unwrap_err(),
            "front matter is missing `title`"
        );
    }

    #[test]
    fn an_unknown_key_is_an_error() {
        let text = page(&format!("{}author: me\n", valid_front()), "");

        let error = front_matter(&text).unwrap_err();

        assert!(error.contains("\"author\" is not allowed"), "{error}");
    }

    #[test]
    fn a_duplicate_key_is_an_error() {
        let text = page(&format!("{}title: Again\n", valid_front()), "");

        let error = front_matter(&text).unwrap_err();

        assert!(error.contains("`title` appears more than once"), "{error}");
    }

    #[test]
    fn an_empty_or_blank_value_is_an_error() {
        let empty = page("title:\ndescription: D.\norder: 1\n", "");
        assert!(front_matter(&empty)
            .unwrap_err()
            .contains("`title` is empty"));

        let blank = page("title: \"  \"\ndescription: D.\norder: 1\n", "");
        assert!(front_matter(&blank)
            .unwrap_err()
            .contains("`title` is blank"));
    }

    #[test]
    fn a_description_of_200_characters_passes_and_201_fails() {
        let at_limit = page(
            &format!("title: T\ndescription: {}\norder: 1\n", "é".repeat(200)),
            "",
        );
        assert!(front_matter(&at_limit).is_ok(), "200 characters is allowed");

        let over = page(
            &format!("title: T\ndescription: {}\norder: 1\n", "é".repeat(201)),
            "",
        );
        let error = front_matter(&over).unwrap_err();
        assert!(error.contains("201 characters"), "{error}");
    }

    #[test]
    fn order_must_be_a_non_negative_integer() {
        for bad in ["first", "-1", "1.5", "4294967296"] {
            let text = page(&format!("title: T\ndescription: D.\norder: {bad}\n"), "");

            let error = front_matter(&text).unwrap_err();

            assert!(
                error.contains("not a non-negative integer"),
                "{bad}: {error}"
            );
        }
    }

    #[test]
    fn missing_fences_and_stray_lines_are_errors() {
        assert!(front_matter("# No front matter\n")
            .unwrap_err()
            .contains("must start with front matter"));
        assert!(front_matter("---\ntitle: T\ndescription: D.\norder: 1\n")
            .unwrap_err()
            .contains("is not closed"));
        assert!(front_matter("---\ntitle: T\n\ndescription: D.\n---\n")
            .unwrap_err()
            .contains("is not `key: value`"));
        assert!(front_matter("").unwrap_err().contains("must start"));
    }

    #[test]
    fn a_key_must_start_the_line_and_be_followed_by_a_space_or_tab() {
        let with = |line: &str| {
            let text = page(&format!("{line}\ndescription: D.\norder: 1\n"), "");
            front_matter(&text).map(|(front, _)| front)
        };

        assert!(with("title: Install").is_ok());
        assert!(with("title:\tInstall").is_ok());

        let no_space = with("title:Install").unwrap_err();
        assert!(
            no_space.contains("space or tab after the colon"),
            "{no_space}"
        );
        let indented = with("  title: Install").unwrap_err();
        assert!(indented.contains("starts with whitespace"), "{indented}");
        let tabbed = with("\ttitle: Install").unwrap_err();
        assert!(tabbed.contains("starts with whitespace"), "{tabbed}");
    }

    #[test]
    fn a_bare_value_may_not_start_with_any_yaml_indicator() {
        // YAML 1.2.2 7.3.3: a plain scalar cannot start with a c-indicator.
        for indicator in [
            ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '%', '@', '`',
        ] {
            let value = format!("{indicator}text");

            let error = title_error(&value).unwrap_or_else(|| panic!("{value:?} was accepted"));

            assert!(
                error.contains("starts with a YAML indicator"),
                "{value:?}: {error}"
            );
        }
        // `-`, `?` and `:` start a plain scalar only when a non-space follows.
        for indicator in ['-', '?', ':'] {
            for rest in ["", " text", "\ttext"] {
                let value = format!("{indicator}{rest}");
                // A trailing tab or space is trimmed, so only the others differ.
                let error = title_error(&value).unwrap_or_else(|| panic!("{value:?} was accepted"));
                assert!(error.contains("YAML"), "{value:?}: {error}");
            }
            let accepted = format!("{indicator}text");
            assert_eq!(title_error(&accepted), None, "{accepted:?}");
        }
    }

    #[test]
    fn a_quoted_value_may_start_with_an_indicator() {
        for value in [
            "\"]\"",
            "']'",
            "\",x\"",
            "'{a}'",
            "\"- item\"",
            "'#tag'",
            "\"@home\"",
        ] {
            assert_eq!(title_error(value), None, "{value}");
        }
        // An unclosed quote is still an error, not a bare value.
        assert!(title_error("\"]").is_some());
        assert!(title_error("']").is_some());
    }

    /// The error for a page whose `title` is `title`, written as it is.
    fn title_error(title: &str) -> Option<String> {
        let text = page(&format!("title: {title}\ndescription: D.\norder: 1\n"), "");
        front_matter(&text).err()
    }

    #[test]
    fn a_bare_value_that_yaml_would_read_differently_is_an_error() {
        for (value, why) in [
            ("Foo: bar", "contains `:`"),
            ("Foo:", "contains `:`"),
            ("Foo # note", "contains ` #`"),
            ("[list]", "indicator"),
            ("{map}", "indicator"),
            ("&anchor", "indicator"),
            ("*alias", "indicator"),
            ("!tag", "indicator"),
            ("|block", "indicator"),
            (">folded", "indicator"),
            ("%directive", "indicator"),
            ("@at", "indicator"),
            ("`tick", "indicator"),
            ("#comment", "indicator"),
            ("- item", "indicator"),
            ("? key", "indicator"),
            ("true", "boolean or null"),
            ("False", "boolean or null"),
            ("YES", "boolean or null"),
            ("no", "boolean or null"),
            ("On", "boolean or null"),
            ("off", "boolean or null"),
            ("Null", "boolean or null"),
            ("~", "boolean or null"),
            ("42", "number"),
            ("3.14", "number"),
            ("1e3", "number"),
            ("0x1F", "number"),
            ("1_000", "number"),
            ("12:30", "number"),
            ("2026-01-31", "number"),
        ] {
            let error = title_error(value).unwrap_or_else(|| panic!("{value:?} was accepted"));

            assert!(error.contains("wrap it in quotes"), "{value:?}: {error}");
            assert!(error.contains(why), "{value:?}: {error}");
        }
    }

    #[test]
    fn quoting_makes_those_values_text() {
        for value in [
            "\"Foo: bar\"",
            "'true'",
            "\"42\"",
            "'[list]'",
            "\"2026-01-31\"",
            "'# note'",
        ] {
            assert_eq!(title_error(value), None, "{value}");
        }
    }

    #[test]
    fn ordinary_bare_text_is_accepted() {
        for value in [
            "Install",
            "Using the - dash",
            "Version 2",
            "What is a `code span`?",
            "Tabs & panes",
            "a:b",
            "C#",
        ] {
            assert_eq!(title_error(value), None, "{value}");
        }
    }

    #[test]
    fn a_backslash_inside_double_quotes_is_an_error_but_not_inside_single_quotes() {
        let error = title_error("\"C:\\path\"").unwrap();
        assert!(error.contains("backslash"), "{error}");

        assert_eq!(title_error("'C:\\path'"), None);
    }

    #[test]
    fn order_with_a_leading_zero_or_a_sign_is_an_error() {
        for bad in ["010", "00", "+1"] {
            let text = page(&format!("title: T\ndescription: D.\norder: {bad}\n"), "");

            assert!(front_matter(&text).is_err(), "{bad}");
        }
        let text = page("title: T\ndescription: D.\norder: 0\n", "");
        assert!(front_matter(&text).is_ok());
    }

    /// A root with `docs/` holding the given files.
    fn root_with(files: &[(&str, &str)]) -> tempfile::TempDir {
        let root = freminal_common::test_temp::tempdir().unwrap();
        fs::create_dir(root.path().join("docs")).unwrap();
        for (name, text) in files {
            fs::write(root.path().join("docs").join(name), text).unwrap();
        }
        root
    }

    #[test]
    fn pages_are_read_sorted_and_kept_byte_for_byte() {
        let first = page(valid_front(), "A\n");
        let second = page("title: B\ndescription: D.\norder: 2\n", "B\n");
        let root = root_with(&[("zeta.md", &second), ("alpha.md", &first)]);

        let docs = docs(root.path()).unwrap();

        let names: Vec<&str> = docs.iter().map(|doc| doc.name.as_str()).collect();
        assert_eq!(names, ["alpha.md", "zeta.md"]);
        assert_eq!(docs[0].bytes, first.as_bytes());
        assert_eq!(docs[0].body, "A\n");
        assert_eq!(docs[1].title, "B");
    }

    #[test]
    fn a_page_without_a_title_fails_naming_the_file() {
        let root = root_with(&[("broken.md", &page("description: D.\norder: 1\n", "x"))]);

        let error = docs(root.path()).unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("docs/broken.md"), "{message}");
        assert!(message.contains("missing `title`"), "{message}");
    }

    #[test]
    fn every_problem_is_reported_not_just_the_first() {
        let root = root_with(&[
            ("a.md", &page("description: D.\norder: 1\n", "")),
            ("b.md", "no front matter\n"),
        ]);

        let message = format!("{:#}", docs(root.path()).unwrap_err());

        assert!(
            message.contains("docs/a.md") && message.contains("docs/b.md"),
            "{message}"
        );
    }

    #[test]
    fn a_bad_file_name_or_a_non_markdown_file_fails() {
        for name in [
            "Install.md",
            "install page.md",
            "-install.md",
            "notes.txt",
            "page.markdown",
        ] {
            let root = root_with(&[(name, &page(valid_front(), ""))]);

            let message = format!("{:#}", docs(root.path()).unwrap_err());

            assert!(
                message.contains(&format!("docs/{name}")),
                "{name}: {message}"
            );
        }
    }

    #[test]
    fn directories_such_as_docs_vt_are_ignored() {
        let root = root_with(&[("page.md", &page(valid_front(), ""))]);
        fs::create_dir_all(root.path().join("docs/vt/concepts")).unwrap();
        fs::write(root.path().join("docs/vt/concepts/x.md"), "no front matter").unwrap();
        fs::create_dir(root.path().join("docs/images")).unwrap();

        let docs = docs(root.path()).unwrap();

        assert_eq!(docs.len(), 1);
    }

    #[test]
    fn a_missing_docs_directory_has_no_pages() {
        let root = freminal_common::test_temp::tempdir().unwrap();

        assert_eq!(docs(root.path()).unwrap().len(), 0);
    }

    #[test]
    fn a_file_that_is_not_utf8_fails() {
        let root = root_with(&[]);
        fs::write(root.path().join("docs/bad.md"), [0xff, 0xfe, 0x00]).unwrap();

        let message = format!("{:#}", docs(root.path()).unwrap_err());

        assert!(
            message.contains("docs/bad.md") && message.contains("UTF-8"),
            "{message}"
        );
    }

    #[test]
    fn the_real_docs_directory_is_valid() {
        let root = super::super::workspace_root().unwrap();

        docs(root).unwrap();
    }
}
