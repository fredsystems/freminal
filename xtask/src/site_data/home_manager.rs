// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which configuration sections and options the Home Manager module sets.
//!
//! The module (`nix/home-manager-module.nix`) is written by hand. This reads
//! it at compile time and recovers, for each section, either the keys it
//! passes through (`inherit (s.font) family size;`) or that it passes the whole
//! section (`keybindingsSection = s.keybindings;`), so the configuration
//! reference can name the Home Manager option for each setting.
//!
//! The reading is strict, because a module this does not understand would
//! silently drop options from the reference. It accepts one small grammar and
//! fails, naming the line, on anything else:
//!
//! - `cfg = config.programs.freminal;` and `s = cfg.settings;` bindings.
//!   `cfg.settings`, `programs.freminal.settings`, `inherit (cfg) settings`
//!   and `cfg."…"` are errors anywhere else, so the settings cannot be reached
//!   by a route this does not follow.
//! - A section binding is a whole statement starting a line:
//!   `<name> = { inherit (s.<section>) <keys>; };`, the same wrapped in
//!   `lib.filterAttrs (_: v: v != null)`, or `<name> = s.<section>;` for a
//!   whole section. `<name>` is a plain name, so `other-name = …` or
//!   `a.name = …` is not a binding, and its `s.<section>` is then an
//!   unrecognised use.
//! - The one `result = …;` expression is a top-level `{ … }` followed by any
//!   number of `// lib.optionalAttrs (…) { … }` terms. A section is written
//!   when `<section> = <binding>;` sits directly in one of those attrsets, not
//!   nested deeper and not elsewhere in the file. Literal entries
//!   (`version = 1;`) are allowed; any other entry or term is an error.
//! - Every other mention of `s` is an error: a bare `s` (`with s;`,
//!   `inherit (s) a;`), `s` with spaces around the dot, an unrecognised
//!   `s.<name>` use, or a nested table such as `inherit (s.a.b) c;`. Nested
//!   configuration tables are therefore not supported and fail loudly.
//! - Comments are `#` to the end of the line. A `/*` in code is an error,
//!   because block comments are not read. Inside a string (`"…"` or
//!   `''…''`, however many lines it spans) `#` and `/*` are ordinary text, and
//!   so is anything that looks like code. An unescaped `${` in a string is an
//!   error, since interpolation would put code where this reads text; write
//!   `\${` in `"…"` and `''${` in `''…''` for a literal one.
//! - Line endings may be LF or CRLF; the text is read as LF.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use color_eyre::{
    eyre::{bail, eyre},
    Result,
};
use regex::Regex;

/// The text of the Home Manager module, read when xtask is compiled so that
/// building from any root needs no `nix/` directory.
const MODULE_TEXT: &str = include_str!("../../../nix/home-manager-module.nix");

/// The Home Manager option every setting lives under.
const OPTION_PREFIX: &str = "programs.freminal.settings";

/// An identifier as the module writes one.
const IDENTIFIER: &str = r"[A-Za-z_][A-Za-z0-9_]*";

/// How the module passes one section on to the configuration file.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum PassedThrough {
    /// Only these keys of the section.
    Keys(BTreeSet<String>),
    /// The whole section as one value.
    Whole,
}

/// What the Home Manager module passes through, by section name.
#[derive(Debug, Default)]
pub(super) struct HomeManagerModule {
    /// Each section the module passes through, and how.
    sections: BTreeMap<String, PassedThrough>,
}

impl HomeManagerModule {
    /// Every section the module passes through, in name order.
    pub(super) fn sections(&self) -> impl Iterator<Item = (&str, &PassedThrough)> {
        self.sections
            .iter()
            .map(|(name, passed)| (name.as_str(), passed))
    }

    /// The Home Manager option for `section` as a whole, when the module
    /// passes the section through at all.
    pub(super) fn section_option(&self, section: &str) -> Option<String> {
        self.sections
            .contains_key(section)
            .then(|| format!("{OPTION_PREFIX}.{section}"))
    }

    /// The Home Manager option for `key` of `section`, when the module passes
    /// that key through by name.
    pub(super) fn key_option(&self, section: &str, key: &str) -> Option<String> {
        match self.sections.get(section) {
            Some(PassedThrough::Keys(keys)) if keys.contains(key) => {
                Some(format!("{OPTION_PREFIX}.{section}.{key}"))
            }
            _ => None,
        }
    }
}

/// The real module, read from `nix/home-manager-module.nix`.
pub(super) fn real_module() -> Result<HomeManagerModule> {
    parse(MODULE_TEXT)
}

/// The line number (from 1) of byte `offset` in `text`.
fn line_number(text: &str, offset: usize) -> usize {
    text[..offset].matches('\n').count() + 1
}

/// The text of line `number` (from 1) of `text`, trimmed.
fn line_text(text: &str, number: usize) -> &str {
    text.lines().nth(number - 1).unwrap_or_default().trim()
}

/// Where the scanner is in the text.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Nix code, where `#` starts a comment.
    Code,
    /// Inside `"…"`.
    Quoted,
    /// Inside `''…''`.
    Indented,
}

/// Whether `character` can be part of a Nix identifier.
const fn is_name_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '\'' | '-')
}

/// A single walk over the module text that blanks comments and strings.
struct Scanner {
    /// The text being walked.
    chars: Vec<char>,
    /// The position of the next character to read.
    at: usize,
    /// The line (from 1) of the character at `at`.
    line: usize,
    /// The scrubbed text so far.
    out: String,
    /// Whether the walk is in code or in a string.
    mode: Mode,
}

impl Scanner {
    /// The character `ahead` places after the current one.
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).copied()
    }

    /// Replace the next `count` characters with spaces, keeping newlines.
    fn blank(&mut self, count: usize) {
        for _ in 0..count {
            let Some(character) = self.peek(0) else {
                return;
            };
            if character == '\n' {
                self.out.push('\n');
                self.line += 1;
            } else {
                self.out.push(' ');
            }
            self.at += 1;
        }
    }

    /// Copy the next `count` characters, which are not newlines.
    fn keep(&mut self, count: usize) {
        for _ in 0..count {
            if let Some(character) = self.peek(0) {
                self.out.push(character);
                self.at += 1;
            }
        }
    }

    /// One step in code.
    fn code(&mut self, character: char) -> Result<()> {
        let after_name = self
            .at
            .checked_sub(1)
            .and_then(|previous| self.chars.get(previous))
            .is_some_and(|previous| is_name_character(*previous));
        match (character, self.peek(1)) {
            ('#', _) => {
                while self.peek(0).is_some_and(|next| next != '\n') {
                    self.blank(1);
                }
            }
            ('/', Some('*')) => bail!(
                "the Home Manager module line {} has a `/*` comment, which this export does not \
                 read; use `#` comments",
                self.line
            ),
            ('"', _) => {
                self.mode = Mode::Quoted;
                self.keep(1);
            }
            ('\'', Some('\'')) if !after_name => {
                self.mode = Mode::Indented;
                self.keep(2);
            }
            ('\n', _) => {
                self.out.push('\n');
                self.line += 1;
                self.at += 1;
            }
            _ => self.keep(1),
        }
        Ok(())
    }

    /// An error for an unescaped `${` at the current position.
    fn reject_interpolation(&self) -> Result<()> {
        bail!(
            "the Home Manager module line {} has `${{` in a string; write `\\${{` in \"…\" or \
             `''${{` in ''…'' for a literal one",
            self.line
        )
    }

    /// One step inside `"…"`.
    fn quoted(&mut self, character: char) -> Result<()> {
        match character {
            '\\' => self.blank(2),
            '"' => {
                self.mode = Mode::Code;
                self.keep(1);
            }
            '$' if self.peek(1) == Some('{') => self.reject_interpolation()?,
            _ => self.blank(1),
        }
        Ok(())
    }

    /// One step inside `''…''`.
    fn indented(&mut self, character: char) -> Result<()> {
        if character == '\'' && self.peek(1) == Some('\'') {
            match self.peek(2) {
                // `'''` and `''$` stand for a quote and a dollar.
                Some('\'' | '$') => self.blank(3),
                // `''\` escapes the character after it.
                Some('\\') => self.blank(4),
                _ => {
                    self.mode = Mode::Code;
                    self.keep(2);
                }
            }
        } else if character == '$' && self.peek(1) == Some('{') {
            self.reject_interpolation()?;
        } else {
            self.blank(1);
        }
        Ok(())
    }
}

/// `text` with every comment and the inside of every string replaced by
/// spaces, newlines kept so line numbers do not move; the string delimiters
/// stay. What is left is code only, so prose in a description or a comment is
/// never read as a statement.
///
/// The text is walked once, so a `#` or `/*` is a comment only in code and is
/// ordinary text inside a string, however many lines the string spans. A
/// `/*` in code is an error, because block comments are not read, and so is
/// an unescaped `${` in a string. Strings are `"…"` (with `\` escapes) and
/// `''…''` (with the `'''`, `''$` and `''\` escapes); `''` opens a string
/// only where it does not follow a name character.
fn scrub(text: &str) -> Result<String> {
    let mut scanner = Scanner {
        chars: text.chars().collect(),
        at: 0,
        line: 1,
        out: String::with_capacity(text.len()),
        mode: Mode::Code,
    };
    while let Some(character) = scanner.peek(0) {
        match scanner.mode {
            Mode::Code => scanner.code(character)?,
            Mode::Quoted => scanner.quoted(character)?,
            Mode::Indented => scanner.indented(character)?,
        }
    }
    Ok(scanner.out)
}

/// Whether `byte` can be part of a Nix identifier.
const fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'\'' | b'-')
}

/// The byte offsets of every `s` in `text` that stands alone as a name: not
/// part of a longer identifier and not an attribute after a dot.
fn standalone_s(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    for (at, byte) in bytes.iter().enumerate() {
        if *byte != b's' {
            continue;
        }
        let before_is_name = at
            .checked_sub(1)
            .and_then(|previous| bytes.get(previous))
            .is_some_and(|previous| is_identifier_byte(*previous) || *previous == b'.');
        let after_is_name = bytes
            .get(at + 1)
            .is_some_and(|next| is_identifier_byte(*next));
        if !before_is_name && !after_is_name {
            found.push(at);
        }
    }
    found
}

/// What a section is assigned to before it is written to the result.
struct Binding {
    /// The name the section's value is assigned to.
    name: String,
    /// The line the assignment is on, for the error naming a missing write.
    line: usize,
}

/// What reading the module found so far.
#[derive(Default)]
struct Reading {
    /// Each section passed through, and how.
    sections: BTreeMap<String, PassedThrough>,
    /// The binding each section is assigned to.
    bindings: BTreeMap<String, Binding>,
    /// The parts of the text that are recognised statements.
    understood: Vec<Range<usize>>,
}

impl Reading {
    /// Note that `section` is passed through as `passed`, assigned to
    /// `binding` by the statement at `statement`.
    fn record(
        &mut self,
        section: &str,
        passed: PassedThrough,
        binding: &str,
        text: &str,
        statement: Range<usize>,
    ) -> Result<()> {
        let line = line_number(text, statement.start);
        if self.sections.insert(section.to_owned(), passed).is_some() {
            bail!(
                "the Home Manager module passes section `{section}` through more than once \
                 (line {line})"
            );
        }
        self.bindings.insert(
            section.to_owned(),
            Binding {
                name: binding.to_owned(),
                line,
            },
        );
        self.understood.push(statement);
        Ok(())
    }
}

/// The keys listed after `inherit (s.<section>)` on `line`, checked to be
/// plain, distinct names and not empty. `identifier` matches a plain name.
fn inherited_keys(
    list: &str,
    section: &str,
    line: usize,
    identifier: &Regex,
) -> Result<BTreeSet<String>> {
    let mut keys = BTreeSet::new();
    for key in list.split_whitespace() {
        if !identifier.is_match(key) {
            bail!(
                "the Home Manager module line {line} inherits `{key}` from `s.{section}`, which \
                 is not a plain name"
            );
        }
        if !keys.insert(key.to_owned()) {
            bail!("the Home Manager module line {line} inherits `{section}.{key}` twice");
        }
    }
    if keys.is_empty() {
        bail!("the Home Manager module line {line} inherits no keys from `s.{section}`");
    }
    Ok(keys)
}

/// Read every `<binding> = { inherit (s.<section>) <keys>; };` and every
/// `<binding> = s.<section>;` of `stripped` into `reading`.
fn read_statements(stripped: &str, reading: &mut Reading) -> Result<()> {
    let inherit = Regex::new(&format!(
        r"(?m)^[ \t]*({IDENTIFIER})\s*=\s*(?:lib\.filterAttrs\s*\(\s*_\s*:\s*v\s*:\s*v\s*!=\s*null\s*\)\s*)?\{{\s*inherit\s*\(\s*s\.({IDENTIFIER})\s*\)([^;]*);\s*\}}\s*;"
    ))?;
    let direct = Regex::new(&format!(
        r"(?m)^[ \t]*({IDENTIFIER})\s*=\s*s\.({IDENTIFIER})\s*;"
    ))?;
    let identifier = Regex::new(&format!(r"^{IDENTIFIER}$"))?;

    for found in inherit.captures_iter(stripped) {
        let (Some(whole), Some(binding), Some(section), Some(list)) =
            (found.get(0), found.get(1), found.get(2), found.get(3))
        else {
            continue;
        };
        let line = line_number(stripped, whole.start());
        let keys = inherited_keys(list.as_str(), section.as_str(), line, &identifier)?;
        reading.record(
            section.as_str(),
            PassedThrough::Keys(keys),
            binding.as_str(),
            stripped,
            whole.range(),
        )?;
    }
    for found in direct.captures_iter(stripped) {
        let (Some(whole), Some(binding), Some(section)) =
            (found.get(0), found.get(1), found.get(2))
        else {
            continue;
        };
        reading.record(
            section.as_str(),
            PassedThrough::Whole,
            binding.as_str(),
            stripped,
            whole.range(),
        )?;
    }
    Ok(())
}

/// Whether `offset` is inside one of `ranges`.
fn inside(ranges: &[Range<usize>], offset: usize) -> bool {
    ranges
        .iter()
        .any(|range| range.start <= offset && offset < range.end)
}

/// An error for the first `s` outside the recognised statements and the
/// `s = cfg.settings;` binding. `shown` is the text with strings intact, for
/// the error to quote.
fn reject_stray_names(
    stripped: &str,
    shown: &str,
    reading: &Reading,
    binding_spans: &[Range<usize>],
) -> Result<()> {
    for at in standalone_s(stripped) {
        if inside(&reading.understood, at) || inside(binding_spans, at) {
            continue;
        }
        let line = line_number(stripped, at);
        let quoted = line_text(shown, line);
        let attribute = stripped[at + 1..]
            .strip_prefix('.')
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'));
        if attribute {
            bail!(
                "the Home Manager module line {line} uses `s.<name>` in a way this export does \
                 not understand: `{quoted}`; use `<binding> = {{ inherit (s.<section>) <keys>; \
                 }};` (a table nested in a section is not supported) or `<binding> = \
                 s.<section>;`"
            );
        }
        bail!(
            "the Home Manager module line {line} uses the name `s` other than as `s.<name>` or \
             in its binding: `{quoted}`"
        );
    }
    Ok(())
}

/// An error for the first route to the settings other than the
/// `s = cfg.settings;` binding.
fn reject_other_routes_to_settings(
    stripped: &str,
    shown: &str,
    binding_spans: &[Range<usize>],
) -> Result<()> {
    let routes = [
        (r"\bcfg\s*\.\s*settings\b", "`cfg.settings`"),
        (
            r"\bprograms\s*\.\s*freminal\s*\.\s*settings\b",
            "`programs.freminal.settings`",
        ),
        (
            r"\binherit\s*\(\s*cfg\s*\)[^;]*\bsettings\b",
            "`inherit (cfg) settings`",
        ),
        (r#"\bcfg\s*\.\s*""#, "`cfg.\"…\"`"),
    ];
    for (pattern, name) in routes {
        let route = Regex::new(pattern)?;
        for found in route.find_iter(stripped) {
            if !inside(binding_spans, found.start()) {
                let line = line_number(stripped, found.start());
                bail!(
                    "the Home Manager module line {line} reaches the settings through {name} \
                     instead of the `s = cfg.settings;` binding: `{}`",
                    line_text(shown, line)
                );
            }
        }
    }
    Ok(())
}

/// The index in `text` of the bracket that closes the one at `open`, counting
/// every kind of bracket. Strings are already blanked.
fn matching_close(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0_usize;
    for (offset, character) in text[open..].char_indices() {
        match character {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(open + offset);
                }
            }
            _ => {}
        }
    }
    None
}

/// The expression of the one `result = …;` binding of `stripped`, up to the
/// `;` that ends it.
fn result_expression(stripped: &str) -> Result<&str> {
    let binding = Regex::new(r"(?m)^[ \t]*result\s*=")?;
    let mut found = binding.find_iter(stripped);
    let Some(first) = found.next() else {
        bail!("the Home Manager module has no `result = …` binding to write the sections to");
    };
    if found.next().is_some() {
        bail!("the Home Manager module has more than one `result = …` binding");
    }
    let expression = &stripped[first.end()..];
    let mut depth = 0_usize;
    for (offset, character) in expression.char_indices() {
        match character {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ';' if depth == 0 => return Ok(&expression[..offset]),
            _ => {}
        }
    }
    bail!("the Home Manager module's `result = …` binding has no closing `;`")
}

/// The `{ … }` at the start of `text` (after whitespace): what is inside the
/// braces, and what follows them.
fn braced(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    text.strip_prefix('{')?;
    let close = matching_close(text, 0)?;
    Some((&text[1..close], &text[close + 1..]))
}

/// Add the `<name> = <name>;` entries of one attrset body to `written`. A
/// literal value (`version = 1;`, `managed_by = "…";`) is allowed and ignored;
/// anything else is an error.
fn read_entries(
    body: &str,
    plain_name: &Regex,
    written: &mut BTreeSet<(String, String)>,
) -> Result<()> {
    let mut depth = 0_usize;
    let mut start = 0;
    let mut statements = Vec::new();
    for (offset, character) in body.char_indices() {
        match character {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ';' if depth == 0 => {
                statements.push(&body[start..offset]);
                start = offset + 1;
            }
            _ => {}
        }
    }
    if !body[start..].trim().is_empty() {
        bail!(
            "the Home Manager module's `result` has an entry without a closing `;`: `{}`",
            body[start..].trim()
        );
    }
    for statement in statements {
        let Some((name, value)) = statement.split_once('=') else {
            bail!(
                "the Home Manager module's `result` has an entry this export does not read: `{}`",
                statement.trim()
            );
        };
        let (name, value) = (name.trim(), value.trim());
        if !plain_name.is_match(name) {
            bail!(
                "the Home Manager module's `result` sets `{name}`, which is not a plain name; \
                 write `<section> = <binding>;`"
            );
        }
        let literal = value.chars().all(|c| c.is_ascii_digit())
            || matches!(value, "true" | "false" | "null")
            || (value.starts_with('"')
                && value.ends_with('"')
                && value.trim_matches(['"', ' ']).is_empty());
        if literal {
            continue;
        }
        if !plain_name.is_match(value) {
            bail!(
                "the Home Manager module's `result` sets `{name}` to `{value}`; write \
                 `<section> = <binding>;`, a literal, or nothing nested"
            );
        }
        written.insert((name.to_owned(), value.to_owned()));
    }
    Ok(())
}

/// Every `<section> = <binding>;` the `result` expression writes: directly in
/// its top attrset or in an attrset of a `// lib.optionalAttrs (…) { … }` term
/// after it, and nowhere deeper.
fn written_sections(stripped: &str) -> Result<BTreeSet<(String, String)>> {
    let plain_name = Regex::new(&format!(r"^{IDENTIFIER}$"))?;
    let expression = result_expression(stripped)?;
    let unsupported = |rest: &str| {
        let snippet: String = rest.trim().chars().take(60).collect();
        eyre!(
            "the Home Manager module's `result` has a term this export does not read: \
             `{snippet}`; only a top-level `{{ … }}` followed by `// lib.optionalAttrs (…) {{ … }}` \
             terms is supported"
        )
    };

    let mut written = BTreeSet::new();
    let Some((body, mut rest)) = braced(expression) else {
        return Err(unsupported(expression));
    };
    read_entries(body, &plain_name, &mut written)?;
    while !rest.trim().is_empty() {
        let term = rest
            .trim_start()
            .strip_prefix("//")
            .map(str::trim_start)
            .and_then(|term| term.strip_prefix("lib.optionalAttrs"))
            .map(str::trim_start)
            .filter(|term| term.starts_with('('));
        let Some(term) = term else {
            return Err(unsupported(rest));
        };
        let Some(close) = matching_close(term, 0) else {
            return Err(unsupported(rest));
        };
        let Some((body, after)) = braced(&term[close + 1..]) else {
            return Err(unsupported(rest));
        };
        read_entries(body, &plain_name, &mut written)?;
        rest = after;
    }
    Ok(written)
}

/// An error for the first section whose binding is not written to the
/// `result` expression as `<section> = <binding>;`.
fn check_every_binding_is_written(stripped: &str, reading: &Reading) -> Result<()> {
    let written = written_sections(stripped)?;
    for (section, binding) in &reading.bindings {
        if !written.contains(&(section.clone(), binding.name.clone())) {
            bail!(
                "the Home Manager module computes section `{section}` in `{name}` (line {line}) \
                 but never writes it to the result as `{section} = {name};`",
                name = binding.name,
                line = binding.line
            );
        }
    }
    Ok(())
}

/// Read what the module text `text` passes through.
pub(super) fn parse(text: &str) -> Result<HomeManagerModule> {
    // A checkout that turned line feeds into CRLF reads the same.
    let text = text.replace("\r\n", "\n");
    let text = text.as_str();
    let stripped = scrub(text)?;

    let settings_binding = Regex::new(r"(?m)^\s*s\s*=\s*cfg\.settings\s*;")?;
    let cfg_binding = Regex::new(r"(?m)^\s*cfg\s*=\s*config\.programs\.freminal\s*;")?;
    if !cfg_binding.is_match(&stripped) {
        bail!("the Home Manager module has no `cfg = config.programs.freminal;` binding");
    }
    let binding_spans: Vec<Range<usize>> = settings_binding
        .find_iter(&stripped)
        .map(|found| found.range())
        .collect();
    if binding_spans.is_empty() {
        bail!("the Home Manager module has no `s = cfg.settings;` binding");
    }

    let mut reading = Reading::default();
    read_statements(&stripped, &mut reading)?;
    reject_stray_names(&stripped, text, &reading, &binding_spans)?;
    reject_other_routes_to_settings(&stripped, text, &binding_spans)?;
    check_every_binding_is_written(&stripped, &reading)?;

    Ok(HomeManagerModule {
        sections: reading.sections,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two bindings every module starts with.
    const BINDINGS: &str = "cfg = config.programs.freminal;\ns = cfg.settings;\n";

    fn module(body: &str) -> String {
        format!("{BINDINGS}{body}")
    }

    fn keys(module: &HomeManagerModule, section: &str) -> Vec<String> {
        match module.sections.get(section) {
            Some(PassedThrough::Keys(keys)) => keys.iter().cloned().collect(),
            other => panic!("{section}: {other:?}"),
        }
    }

    fn failure(text: &str) -> String {
        parse(text).unwrap_err().to_string()
    }

    #[test]
    fn an_inherit_list_may_span_lines_and_a_single_line_list_works() {
        let parsed = parse(&module(
            "a = lib.filterAttrs (_: v: v != null) {\n  inherit (s.font)\n    family\n    size\n    ;\n};\nb = { inherit (s.shell) path term; };\nresult = { font = a; shell = b; };\n",
        ))
        .unwrap();

        assert_eq!(keys(&parsed, "font"), ["family", "size"]);
        assert_eq!(keys(&parsed, "shell"), ["path", "term"]);
        assert_eq!(
            parsed.key_option("font", "size").as_deref(),
            Some("programs.freminal.settings.font.size")
        );
        assert_eq!(parsed.key_option("font", "other"), None);
        assert_eq!(
            parsed.section_option("shell").as_deref(),
            Some("programs.freminal.settings.shell")
        );
        assert_eq!(parsed.section_option("missing"), None);
    }

    #[test]
    fn a_direct_assignment_passes_the_whole_section() {
        let parsed = parse(&module(
            "keybindingsSection = s.keybindings;\nresult = { } // lib.optionalAttrs (x != { }) { keybindings = keybindingsSection; };\n",
        ))
        .unwrap();

        assert_eq!(
            parsed.sections.get("keybindings"),
            Some(&PassedThrough::Whole)
        );
        assert_eq!(
            parsed.section_option("keybindings").as_deref(),
            Some("programs.freminal.settings.keybindings")
        );
        assert_eq!(parsed.key_option("keybindings", "x"), None);
    }

    #[test]
    fn comments_are_ignored() {
        let parsed = parse(&module(
            "# inherit (s.ghost) boo;\nx = { inherit (s.font) size; }; # s.bogus here\nresult = { font = x; };\n",
        ))
        .unwrap();

        assert_eq!(parsed.sections().count(), 1);
        assert_eq!(keys(&parsed, "font"), ["size"]);
    }

    #[test]
    fn a_block_comment_in_code_is_an_error_naming_the_line() {
        let block = failure(&module("/* hidden */\nx = { inherit (s.font) size; };\n"));

        assert!(block.contains("line 3") && block.contains("/*"), "{block}");
    }

    #[test]
    fn a_hash_or_block_comment_marker_inside_a_string_is_ordinary_text() {
        let parsed = parse(&module(
            "d = ''\n  use \"#rrggbb\"\n  colour #fff and /* not a comment\n  more '';\nc = ''colour #fff '';\ne = \"a # b /* c\";\nx = { inherit (s.font) size; };\nresult = { font = x; };\n",
        ))
        .unwrap();

        assert_eq!(keys(&parsed, "font"), ["size"]);
    }

    #[test]
    fn a_statement_after_a_multi_line_string_keeps_its_line_number() {
        let error = failure(&module(
            "d = ''\n  # not a comment\n  '';\nbad = s.cursor.shape;\n",
        ));

        assert!(error.contains("line 6"), "{error}");
    }

    #[test]
    fn a_commented_out_inherit_is_ignored() {
        let parsed = parse(&module(
            "# inherit (s.ghost) a;\nx = { inherit (s.font) size; };\nresult = { font = x; };\n",
        ))
        .unwrap();

        assert_eq!(parsed.sections().count(), 1);
    }

    #[test]
    fn an_inherit_without_keys_is_an_error() {
        let error = failure(&module(
            "x = { inherit (s.font) ; };\nresult = { font = x; };\n",
        ));

        assert!(
            error.contains("no keys") && error.contains("s.font"),
            "{error}"
        );
    }

    #[test]
    fn any_other_use_of_s_or_of_cfg_settings_is_an_error_naming_the_line() {
        for (body, expected) in [
            (
                "ok = { inherit (s.font) size; };\nbad = s.cursor.shape;\n",
                "line 4",
            ),
            ("with s;\n", "line 3"),
            ("x = s;\n", "line 3"),
            ("x = { inherit (s) a; };\n", "line 3"),
            ("x = s . font;\n", "line 3"),
            ("x = s .font;\n", "line 3"),
            ("x = cfg.settings.font;\n", "line 3"),
        ] {
            let error = failure(&module(body));
            assert!(error.contains(expected), "{body}: {error}");
        }
    }

    #[test]
    fn a_table_nested_in_a_section_is_not_supported() {
        let error = failure(&module(
            "x = { inherit (s.a.b) c; };\nresult = { a = x; };\n",
        ));

        assert!(error.contains("line 3"), "{error}");
        assert!(error.contains("nested"), "{error}");
    }

    #[test]
    fn an_inherit_outside_a_recognised_binding_is_an_error() {
        let error = failure(&module(
            "f (inherit (s.font) size;);\nresult = { font = x; };\n",
        ));

        assert!(error.contains("line 3"), "{error}");
    }

    #[test]
    fn a_binding_never_written_to_the_result_is_an_error_naming_the_section_and_binding() {
        let error = failure(&module(
            "fontSection = { inherit (s.font) size; };\nresult = { };\n",
        ));

        assert!(
            error.contains("`font`") && error.contains("`fontSection`"),
            "{error}"
        );
        let whole = failure(&module("kb = s.keybindings;\nresult = { other = kb; };\n"));
        assert!(
            whole.contains("`keybindings`") && whole.contains("`kb`"),
            "{whole}"
        );
    }

    #[test]
    fn missing_bindings_fail() {
        let no_settings = failure("cfg = config.programs.freminal;\n");
        assert!(no_settings.contains("s = cfg.settings;"), "{no_settings}");
        let no_cfg = failure("s = cfg.settings;\n");
        assert!(
            no_cfg.contains("cfg = config.programs.freminal;"),
            "{no_cfg}"
        );
    }

    #[test]
    fn a_repeated_key_or_section_fails() {
        let key = failure(&module(
            "x = { inherit (s.font) size size; };\nresult = { font = x; };\n",
        ));
        assert!(key.contains("font.size"), "{key}");

        let section = failure(&module(
            "x = { inherit (s.font) size; };\ny = { inherit (s.font) family; };\n",
        ));
        assert!(section.contains("`font`"), "{section}");

        let mixed = failure(&module(
            "x = { inherit (s.font) size; };\nfontSection = s.font;\n",
        ));
        assert!(mixed.contains("`font`"), "{mixed}");
    }

    /// Parses `body` after the bindings, with `result` writing `font = x;`.
    fn font_module(body: &str) -> String {
        module(&format!(
            "{body}\nx = {{ inherit (s.font) size; }};\nresult = {{ font = x; }};\n"
        ))
    }

    #[test]
    fn an_unescaped_interpolation_in_a_string_is_an_error_but_an_escaped_one_is_text() {
        for body in ["d = \"a ${b}\";", "d = ''a ${b}'';"] {
            let error = failure(&font_module(body));
            assert!(
                error.contains("line 3") && error.contains("${"),
                "{body}: {error}"
            );
        }
        let parsed = parse(&font_module("d = \"a \\${b}\";\ne = ''a ''${b}'';")).unwrap();
        assert_eq!(keys(&parsed, "font"), ["size"]);
    }

    #[test]
    fn the_other_routes_to_the_settings_are_errors() {
        for (body, route) in [
            ("a = cfg.settings.font;", "cfg.settings"),
            (
                "a = config.programs.freminal.settings.font;",
                "programs.freminal.settings",
            ),
            ("a = { inherit (cfg) settings; };", "inherit (cfg) settings"),
            (
                "a = { inherit (cfg)\n  other\n  settings; };",
                "inherit (cfg) settings",
            ),
            ("a = cfg.\"settings\";", "cfg."),
            ("a = cfg . settings;", "cfg.settings"),
        ] {
            let error = failure(&font_module(body));
            assert!(
                error.contains("line 3") && error.contains(route),
                "{body}: {error}"
            );
        }
    }

    #[test]
    fn the_result_binding_must_exist_and_the_write_must_come_after_it() {
        let none = failure(&module("x = { inherit (s.font) size; };\nfont = x;\n"));
        assert!(none.contains("result"), "{none}");

        let before = failure(&module(
            "x = { inherit (s.font) size; };\ny = { font = x; };\nresult = { };\n",
        ));
        assert!(
            before.contains("`font`") && before.contains("`x`"),
            "{before}"
        );
    }

    #[test]
    fn the_section_name_in_the_write_must_stand_alone() {
        for written in ["my-font = x;", "foo.font = x;", "font' = x;", "font.a = x;"] {
            let error = failure(&module(&format!(
                "x = {{ inherit (s.font) size; }};\nresult = {{ {written} }};\n"
            )));
            let name = written.split(" =").next().unwrap();
            assert!(error.contains(name), "{written}: {error}");
        }
        for written in ["font = x;", "other = 1;font = x;", "other = 1; font = x;"] {
            let parsed = parse(&module(&format!(
                "x = {{ inherit (s.font) size; }};\nresult = {{ {written} }};\n"
            )))
            .unwrap();
            assert_eq!(keys(&parsed, "font"), ["size"], "{written}");
        }
    }

    #[test]
    fn strings_that_hold_code_like_text_are_blanked_and_a_following_inherit_is_read() {
        for body in [
            "d = '' /* x '';",
            "d = '' s.bogus '';",
            "d = '' a ''' b /* c '';",
            "d = '' a ''$ b s.bogus '';",
            "d = '' a ''\\n b /* c s.bogus '';",
            "d = '' a ''\\\n b /* c s.bogus '';",
            "d = '' a ''' '';",
        ] {
            let parsed =
                parse(&font_module(body)).unwrap_or_else(|error| panic!("{body}: {error}"));
            assert_eq!(keys(&parsed, "font"), ["size"], "{body}");
        }
    }

    #[test]
    fn two_quotes_after_a_name_character_do_not_open_a_string() {
        // `a''` is an identifier with two primes, so the text after it is code.
        let error = failure(&font_module("a'' = 1; bad = s.cursor.shape;"));

        assert!(error.contains("line 3"), "{error}");
    }

    #[test]
    fn a_binding_must_be_a_whole_statement_at_the_start_of_a_line() {
        for body in [
            "other-fontSection = { inherit (s.font) size; };",
            "a.fontSection = { inherit (s.font) size; };",
            "other-fontSection = lib.filterAttrs (_: v: v != null) { inherit (s.font) size; };",
            "other-fontSection = s.font;",
            "x.y = s.font;",
            "q = 1; fontSection = { inherit (s.font) size; };",
        ] {
            let error = failure(&module(&format!(
                "{body}\nresult = {{ font = fontSection; }};\n"
            )));
            assert!(error.contains("line 3"), "{body}: {error}");
        }
        let parsed = parse(&module(
            "  fontSection = lib.filterAttrs (_: v: v != null) {\n    inherit (s.font) size;\n  };\nresult = { font = fontSection; };\n",
        ))
        .unwrap();
        assert_eq!(keys(&parsed, "font"), ["size"]);
    }

    #[test]
    fn a_write_must_sit_directly_in_the_result_attrset_or_an_optional_attrs_term() {
        let bound = "x = { inherit (s.font) size; };\n";
        for (result, wired) in [
            ("result = { font = x; };", true),
            ("result = { version = 1; managed_by = \"m\"; font = x; };", true),
            (
                "result = { version = 1; } // lib.optionalAttrs (x != { }) { font = x; };",
                true,
            ),
            (
                "result = { a = 1; }\n  // lib.optionalAttrs (a) { b = 1; }\n  // lib.optionalAttrs (b) { font = x; };",
                true,
            ),
            ("result = {}; unused = { font = x; };", false),
            ("result = { a = { font = x; }; };", false),
            ("result = { } // lib.optionalAttrs (f { font = x; }) { };", false),
        ] {
            let outcome = parse(&module(&format!("{bound}{result}\n")));
            assert_eq!(outcome.is_ok(), wired, "{result}: {outcome:?}");
        }
    }

    #[test]
    fn a_result_this_export_does_not_read_is_an_error_naming_the_term() {
        for (result, term) in [
            ("result = { } // other { font = x; };", "other"),
            ("result = { } // { font = x; };", "{ font"),
            ("result = other // { font = x; };", "other"),
            ("result = { a.font = x; };", "a.font"),
            ("result = { font = f x; };", "f x"),
            ("result = { font = x };", "font = x"),
        ] {
            let error = failure(&module(&format!(
                "x = {{ inherit (s.font) size; }};\n{result}\n"
            )));
            assert!(error.contains(term), "{result}: {error}");
        }
    }

    #[test]
    fn the_result_binding_must_appear_exactly_once() {
        let error = failure(&module(
            "x = { inherit (s.font) size; };\nresult = { font = x; };\nresult = { };\n",
        ));

        assert!(error.contains("more than one"), "{error}");
    }

    #[test]
    fn a_module_with_crlf_line_endings_reads_the_same() {
        let text = font_module("# comment\nd = ''\n  a ${'' }\n  '';").replace("${'' }", "x");
        let lf = parse(&text).unwrap();
        let crlf = parse(&text.replace('\n', "\r\n")).unwrap();

        assert_eq!(keys(&crlf, "font"), keys(&lf, "font"));
        let real = real_module().unwrap();
        let real_crlf = parse(&MODULE_TEXT.replace('\n', "\r\n")).unwrap();
        assert_eq!(
            real.sections().collect::<Vec<_>>(),
            real_crlf.sections().collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_real_module_parses_and_passes_the_known_sections() {
        let parsed = real_module().unwrap();

        assert_eq!(
            parsed.sections.get("keybindings"),
            Some(&PassedThrough::Whole)
        );
        assert!(keys(&parsed, "paste_guard").contains(&"enabled".to_owned()));
        assert!(parsed.sections().count() > 20);
    }
}
