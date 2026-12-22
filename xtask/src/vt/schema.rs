// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The escape-sequence reference data model and the rules that apply to a
//! single source or a single entry.
//!
//! The reference is TOML under `docs/vt/`: a registry of [`Source`]s in
//! `sources.toml` and one [`Entry`] per sequence. Unknown keys are errors, and
//! enum values are kebab-case.
//!
//! The validators here are pure functions over parsed values and strings, so
//! they run without a filesystem. The rules that need other files (a
//! reference names a known source, a concept page exists, a file is where its
//! `family` says it should be) live in the parent module.

use regex::Regex;
use serde::Deserialize;

use crate::published_text::{text_problems, PublishedText};

/// The longest permitted `summary`, in characters.
pub const MAX_SUMMARY_CHARS: usize = 200;

/// The characters an `anchor` may not contain, besides whitespace: each ends
/// or confuses a Markdown link. Parentheses are allowed, since real anchors
/// have them; the renderer percent-encodes them in a link target.
const ANCHOR_FORBIDDEN: &str = "[]<>";

/// The characters a `section` may not contain: they end a Markdown link's text.
const SECTION_FORBIDDEN: [char; 2] = ['[', ']'];

/// What a source id, an entry id and a concept slug must match.
pub const SLUG_PATTERN: &str = r"^[a-z0-9][a-z0-9-]*$";

/// What an SGR `codes` range must match: a number, or two joined by a hyphen.
pub const CODES_PATTERN: &str = r"^\d+(-\d+)?$";

/// How a source is authoritative.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "kebab-case")]
pub enum SourceKind {
    /// A published standard or manual.
    Specification,
    /// The reference implementation most terminals follow.
    DeFacto,
    /// One of freminal's own documents.
    Freminal,
}

/// A document an entry can cite: one `[[source]]` table in `sources.toml`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// What entries cite the source by.
    pub id: String,
    /// The document's title.
    pub title: String,
    /// How the source is authoritative.
    pub kind: SourceKind,
    /// Where to read it.
    pub url: String,
}

/// The whole of `sources.toml`.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SourceRegistry {
    /// The `[[source]]` tables.
    #[serde(default)]
    pub source: Vec<Source>,
}

impl SourceRegistry {
    /// Parse the text of `sources.toml`.
    ///
    /// # Errors
    ///
    /// Returns the TOML error when `text` is not a valid registry.
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }
}

/// The kind of sequence an entry describes. The declaration order is the
/// order the families are listed in.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "kebab-case")]
pub enum Family {
    /// A C0 control code.
    C0,
    /// A C1 control code.
    C1,
    /// An escape sequence.
    Esc,
    /// A control sequence.
    Csi,
    /// A Select Graphic Rendition code.
    Sgr,
    /// An operating system command.
    Osc,
    /// A device control string.
    Dcs,
    /// An application program command.
    Apc,
    /// A DEC private mode.
    DecMode,
    /// A standard (ANSI) mode.
    AnsiMode,
}

impl Family {
    /// Every family, in declaration order.
    pub const ALL: [Self; 10] = [
        Self::C0,
        Self::C1,
        Self::Esc,
        Self::Csi,
        Self::Sgr,
        Self::Osc,
        Self::Dcs,
        Self::Apc,
        Self::DecMode,
        Self::AnsiMode,
    ];

    /// The name this family has in a data file and as a directory: the
    /// kebab-case form that deserialisation accepts.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::C0 => "c0",
            Self::C1 => "c1",
            Self::Esc => "esc",
            Self::Csi => "csi",
            Self::Sgr => "sgr",
            Self::Osc => "osc",
            Self::Dcs => "dcs",
            Self::Apc => "apc",
            Self::DecMode => "dec-mode",
            Self::AnsiMode => "ansi-mode",
        }
    }

    /// The family whose directory is called `slug`.
    #[must_use]
    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|family| family.slug() == slug)
    }

    /// Whether entries of this family are keyed by a mode number.
    #[must_use]
    pub const fn is_mode(self) -> bool {
        matches!(self, Self::DecMode | Self::AnsiMode)
    }
}

/// How much of a sequence freminal supports.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// Fully handled.
    Done,
    /// Handled in part.
    Partial,
    /// Recognised and ignored.
    Stub,
    /// Not handled.
    Missing,
}

/// How much a gap matters.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "kebab-case")]
pub enum Importance {
    /// Rarely needed.
    Low,
    /// Worth doing.
    Medium,
    /// Deliberately left out.
    NotPlanned,
}

/// Where in a source an entry's behaviour is defined: one `[[reference]]`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    /// The id of a source in the registry.
    pub source: String,
    /// A page of the source, as a path relative to the source's URL, for a
    /// manual that has one page per function: `DECRQSS.html`.
    #[serde(default)]
    pub page: Option<String>,
    /// A section number, for a document that has them.
    #[serde(default)]
    pub section: Option<String>,
    /// An anchor, for a web page.
    #[serde(default)]
    pub anchor: Option<String>,
}

/// What is missing from a sequence that is not fully supported.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Gap {
    /// How much the gap matters.
    pub importance: Importance,
    /// The release that closes the gap, `v0.13.3`.
    #[serde(default)]
    pub planned: Option<String>,
}

/// One sequence, control code, mode or SGR code.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The kind of sequence.
    pub family: Family,
    /// The standard's short name, `CUP`.
    #[serde(default)]
    pub mnemonic: Option<String>,
    /// The sequence's name, `Cursor Position`.
    pub name: String,
    /// How the sequence is written, `CSI Pl ; Pc H`.
    pub syntax: String,
    /// How much of it freminal supports.
    pub status: Status,
    /// One sentence saying what it does.
    pub summary: String,
    /// Markdown for a user who wants more than the summary.
    #[serde(default)]
    pub description: Option<String>,
    /// A command that shows the sequence at work.
    #[serde(default)]
    pub example: Option<String>,
    /// Slugs of the concept pages the entry links to.
    #[serde(default)]
    pub concepts: Vec<String>,
    /// Where the behaviour is defined, the `[[reference]]` tables.
    #[serde(default)]
    pub reference: Vec<Reference>,
    /// What is missing; present exactly when `status` is not `done`.
    #[serde(default)]
    pub gap: Option<Gap>,
    /// Implementation notes that are never published.
    #[serde(default)]
    pub internal_notes: Option<String>,
    /// The mode number, for the mode families.
    #[serde(default)]
    pub number: Option<u32>,
    /// The code range an SGR entry covers, `30-37`.
    #[serde(default)]
    pub codes: Option<String>,
}

impl Entry {
    /// Parse the text of an entry file.
    ///
    /// # Errors
    ///
    /// Returns the TOML error when `text` is not a valid [`Entry`].
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }
}

/// The compiled regular expressions the rules use, built once per run.
#[derive(Debug)]
pub struct Patterns {
    slug: Regex,
    codes: Regex,
    published: PublishedText,
}

impl Patterns {
    /// Compile every pattern.
    ///
    /// # Errors
    ///
    /// Returns the regex error when a pattern constant does not compile.
    pub fn new() -> Result<Self, regex::Error> {
        Ok(Self {
            slug: Regex::new(SLUG_PATTERN)?,
            codes: Regex::new(CODES_PATTERN)?,
            published: PublishedText::new()?,
        })
    }

    /// Whether `text` is a valid id or slug.
    #[must_use]
    pub fn is_slug(&self, text: &str) -> bool {
        self.slug.is_match(text)
    }

    /// The published-text problems of `text`, the value of the field called
    /// `field`.
    #[must_use]
    pub fn published_text_problems(&self, field: &str, text: &str) -> Vec<String> {
        text_problems(field, text, &self.published)
    }
}

/// Every rule that applies to one source, as human-readable messages.
#[must_use]
pub fn source_problems(source: &Source, patterns: &Patterns) -> Vec<String> {
    let mut problems = Vec::new();
    if !patterns.is_slug(&source.id) {
        problems.push(format!(
            "source id {:?} must match {SLUG_PATTERN}",
            source.id
        ));
    }
    if source.title.trim().is_empty() {
        problems.push(format!("source {:?} has an empty title", source.id));
    }
    // The title is published as the link text of every reference to the source.
    problems.extend(
        patterns.published_text_problems(&format!("source {} title", source.id), &source.title),
    );
    if !source.url.starts_with("https://") {
        problems.push(format!(
            "source {:?} has url {:?}, which does not start with https://",
            source.id, source.url
        ));
    }
    problems
}

/// Every rule that applies to one entry on its own, as human-readable
/// messages. The rules that need other files are in the parent module.
#[must_use]
pub fn entry_problems(entry: &Entry, patterns: &Patterns) -> Vec<String> {
    let mut problems = published_field_problems(entry, patterns);
    problems.extend(summary_problems(&entry.summary));
    problems.extend(reference_shape_problems(&entry.reference));
    problems.extend(reference_text_problems(&entry.reference, patterns));
    problems.extend(gap_problems(entry));
    problems.extend(number_and_codes_problems(entry, patterns));
    problems
}

/// The rules that tie an entry's id (its file stem) to what is inside it: a
/// mode's id is `<family>-<number>` and an SGR entry's id is `sgr-<codes>`, so
/// the number or the range is unique per family because the id is.
#[must_use]
pub fn identity_problems(id: &str, entry: &Entry) -> Vec<String> {
    let slug = entry.family.slug();
    let expected = match (entry.family, entry.number, entry.codes.as_deref()) {
        (family, Some(number), _) if family.is_mode() => format!("{slug}-{number}"),
        (Family::Sgr, _, Some(codes)) => format!("{slug}-{codes}"),
        _ => return Vec::new(),
    };
    if id == expected {
        Vec::new()
    } else {
        vec![format!(
            "id {id:?} must be {expected:?} to match its content"
        )]
    }
}

/// The first and last code of an SGR `codes` value (`30-37`, or `1`), or
/// `None` when it is not a well-formed number or rising range.
#[must_use]
pub fn codes_range(codes: &str) -> Option<(u32, u32)> {
    match codes.split_once('-') {
        None => codes.parse().ok().map(|code| (code, code)),
        Some((start, end)) => {
            let (start, end) = (start.parse().ok()?, end.parse().ok()?);
            (start < end).then_some((start, end))
        }
    }
}

/// The rules for the fields that are published: the published-text checks,
/// and one line each for the fields that are not prose. `internal_notes` is
/// not looked at, since it may say anything.
fn published_field_problems(entry: &Entry, patterns: &Patterns) -> Vec<String> {
    let mut problems = Vec::new();
    for (field, text) in [("name", &entry.name), ("syntax", &entry.syntax)] {
        if text.trim().is_empty() {
            problems.push(format!("`{field}` is empty"));
        }
    }
    for (field, text) in [
        ("mnemonic", entry.mnemonic.as_deref()),
        ("example", entry.example.as_deref()),
        ("description", entry.description.as_deref()),
    ] {
        if text.is_some_and(|text| text.trim().is_empty()) {
            problems.push(format!("`{field}` is empty; leave it out instead"));
        }
    }
    for (field, text) in [
        ("name", Some(entry.name.as_str())),
        ("syntax", Some(entry.syntax.as_str())),
        ("mnemonic", entry.mnemonic.as_deref()),
        ("example", entry.example.as_deref()),
    ] {
        if text.is_some_and(|text| text.contains(['\n', '\r'])) {
            problems.push(format!("`{field}` must be one line"));
        }
    }
    for (field, text) in [
        ("name", Some(entry.name.as_str())),
        ("syntax", Some(entry.syntax.as_str())),
        ("summary", Some(entry.summary.as_str())),
        ("description", entry.description.as_deref()),
        ("example", entry.example.as_deref()),
        ("mnemonic", entry.mnemonic.as_deref()),
    ] {
        if let Some(text) = text {
            problems.extend(text_problems(field, text, &patterns.published));
        }
    }
    problems
}

/// The rules for a `summary`: non-empty, one line, short, and a sentence.
fn summary_problems(summary: &str) -> Vec<String> {
    let mut problems = Vec::new();
    if summary.trim().is_empty() {
        problems.push("`summary` is empty".to_owned());
        return problems;
    }
    if summary.contains(['\n', '\r']) {
        problems.push("`summary` must be one line".to_owned());
    }
    let length = summary.chars().count();
    if length > MAX_SUMMARY_CHARS {
        problems.push(format!(
            "`summary` is {length} characters; the limit is {MAX_SUMMARY_CHARS}"
        ));
    }
    if !summary.ends_with('.') {
        problems.push("`summary` must end with a full stop".to_owned());
    }
    problems
}

/// The published-text checks for the label of each reference's `section`,
/// which is shown to readers beside the link.
fn reference_text_problems(references: &[Reference], patterns: &Patterns) -> Vec<String> {
    references
        .iter()
        .enumerate()
        .filter_map(|(index, reference)| {
            reference.section.as_deref().map(|section| {
                patterns
                    .published_text_problems(&format!("reference {} section", index + 1), section)
            })
        })
        .flatten()
        .collect()
}

/// At least one reference, and each names a `page` and/or one of a section
/// and an anchor, none blank. Whether the source exists is the parent
/// module's rule.
fn reference_shape_problems(references: &[Reference]) -> Vec<String> {
    if references.is_empty() {
        return vec!["has no `[[reference]]` tables; cite at least one source".to_owned()];
    }
    let mut problems = Vec::new();
    for (index, reference) in references.iter().enumerate() {
        let number = index + 1;
        match (&reference.section, &reference.anchor) {
            (Some(_), Some(_)) => problems.push(format!(
                "reference {number} has both `section` and `anchor`; use one"
            )),
            (None, None) if reference.page.is_none() => problems.push(format!(
                "reference {number} has none of `page`, `section` and `anchor`; use at least one"
            )),
            (None, None) => {}
            (Some(text), None) | (None, Some(text)) => {
                if text.trim().is_empty() {
                    problems.push(format!(
                        "reference {number} has a blank `section` or `anchor`"
                    ));
                }
            }
        }
        if let Some(page) = &reference.page {
            if let Some(why) = page_problem(page) {
                problems.push(format!("reference {number} has page {page:?}, {why}"));
            }
        }
        if let Some(anchor) = &reference.anchor {
            if anchor.contains(|c: char| c.is_whitespace() || ANCHOR_FORBIDDEN.contains(c)) {
                problems.push(format!(
                    "reference {number} has anchor {anchor:?}, which contains whitespace or \
                     one of {ANCHOR_FORBIDDEN}; they would break the link"
                ));
            }
        }
        if let Some(section) = &reference.section {
            if section.contains(SECTION_FORBIDDEN) {
                problems.push(format!(
                    "reference {number} has section {section:?}, which contains `[` or `]`; \
                     they would break the link"
                ));
            }
        }
    }
    problems
}

/// Why `page` is not a path relative to a source's URL, if it is not.
fn page_problem(page: &str) -> Option<&'static str> {
    if page.is_empty() {
        Some("which is empty")
    } else if page.contains("://") {
        Some("which is a URL; give a path relative to the source's URL")
    } else if page.starts_with('/') {
        Some("which starts with `/`; give a path relative to the source's URL")
    } else if page.contains('#') {
        Some("which contains `#`; put the fragment in `anchor`")
    } else if page.contains(char::is_whitespace) {
        Some("which contains whitespace")
    } else if page.contains("..") {
        Some("which contains `..`")
    } else {
        None
    }
}

/// A `gap` exactly when `status` is not `done`, and a `planned` that is a
/// release such as `v0.13.3`.
fn gap_problems(entry: &Entry) -> Vec<String> {
    let mut problems = Vec::new();
    match (entry.status, &entry.gap) {
        (Status::Done, Some(_)) => {
            problems.push("status is `done`, so it must not have a `[gap]`".to_owned());
        }
        (Status::Done, None) | (_, Some(_)) => {}
        (_, None) => problems.push("status is not `done`, so it needs a `[gap]`".to_owned()),
    }
    if let Some(gap) = &entry.gap {
        if gap.importance == Importance::NotPlanned && gap.planned.is_some() {
            problems.push(
                "gap importance is `not-planned`, so it must not have a `planned` release"
                    .to_owned(),
            );
        }
    }
    if let Some(planned) = entry.gap.as_ref().and_then(|gap| gap.planned.as_deref()) {
        let release = planned.strip_prefix('v').unwrap_or("");
        if semver::Version::parse(release).is_err() {
            problems.push(format!(
                "gap `planned` {planned:?} is not a release such as v0.13.3"
            ));
        }
    }
    problems
}

/// A `number` on the mode families and only there, and `codes` on SGR entries
/// and only there, as a number or a rising range.
fn number_and_codes_problems(entry: &Entry, patterns: &Patterns) -> Vec<String> {
    let mut problems = Vec::new();
    let slug = entry.family.slug();
    match (entry.family.is_mode(), entry.number) {
        (true, None) => problems.push(format!("a {slug} entry needs a `number`")),
        (false, Some(_)) => problems.push(format!("a {slug} entry must not have a `number`")),
        _ => {}
    }
    match (&entry.codes, entry.family) {
        (None, Family::Sgr) => problems.push("an sgr entry needs `codes`".to_owned()),
        (Some(_), family) if family != Family::Sgr => {
            problems.push(format!("a {slug} entry must not have `codes`"));
        }
        (Some(codes), _) => {
            if !patterns.codes.is_match(codes) {
                problems.push(format!(
                    "`codes` {codes:?} must be a number or a range such as 30-37"
                ));
            } else if codes_range(codes).is_none() {
                problems.push(format!("`codes` {codes:?} must start below where it ends"));
            }
        }
        (None, _) => {}
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patterns() -> Patterns {
        Patterns::new().unwrap()
    }

    fn assert_empty<T: std::fmt::Debug>(items: &[T]) {
        assert!(items.is_empty(), "expected nothing, found {items:?}");
    }

    const VALID: &str = "family = \"csi\"\nname = \"Cursor Position\"\n\
        syntax = \"CSI Pl ; Pc H\"\nstatus = \"done\"\n\
        summary = \"Moves the cursor.\"\n\
        [[reference]]\nsource = \"ecma-48\"\nsection = \"8.3.21\"\n";

    fn problems_of(text: &str) -> Vec<String> {
        entry_problems(&Entry::parse(text).unwrap(), &patterns())
    }

    /// `VALID` with the top-level line `extra` added before its first table.
    fn valid_with(extra: &str) -> String {
        VALID.replacen("[[reference]]", &format!("{extra}\n[[reference]]"), 1)
    }

    /// `text` with its family changed to `family`.
    fn in_family(text: &str, family: &str) -> String {
        text.replacen("\"csi\"", &format!("\"{family}\""), 1)
    }

    fn assert_one_problem(problems: &[String], needle: &str) {
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains(needle), "{problems:?}");
    }

    #[test]
    fn a_minimal_entry_parses_and_has_no_problems() {
        let entry = Entry::parse(VALID).unwrap();
        assert_eq!(entry.family, Family::Csi);
        assert_eq!(entry.status, Status::Done);
        assert_eq!(entry.reference.len(), 1);
        assert_eq!(entry.mnemonic, None);
        assert_empty(&entry.concepts);
        assert_empty(&entry_problems(&entry, &patterns()));
    }

    #[test]
    fn a_fully_populated_entry_parses() {
        let text = "family = \"dec-mode\"\nmnemonic = \"DECCKM\"\nname = \"Cursor Keys\"\n\
            syntax = \"CSI ? 1 h\"\nstatus = \"partial\"\nsummary = \"Switches modes.\"\n\
            description = \"More.\"\nexample = 'printf x'\nconcepts = [\"a\"]\nnumber = 1\n\
            internal_notes = \"Task 5.\"\n\
            [[reference]]\nsource = \"xterm\"\nanchor = \"h\"\n\
            [gap]\nimportance = \"medium\"\nplanned = \"v0.13.3\"\n";
        let entry = Entry::parse(text).unwrap();
        assert_eq!(entry.family, Family::DecMode);
        assert_eq!(entry.number, Some(1));
        assert_eq!(entry.gap.unwrap().importance, Importance::Medium);
        assert_empty(&problems_of(text));
    }

    #[test]
    fn unknown_keys_and_values_are_rejected() {
        assert!(Entry::parse(&valid_with("surprise = 1")).is_err());
        assert!(Entry::parse(&in_family(VALID, "csj")).is_err());
        assert!(Entry::parse(&VALID.replace("\"done\"", "\"finished\"")).is_err());
        assert!(Entry::parse(&format!("{VALID}surprise = 1\n")).is_err());
        assert!(Entry::parse(&format!("{VALID}[gap]\nimportance = \"low\"\nx = 1\n")).is_err());
        assert!(Entry::parse(&format!("{VALID}[gap]\nimportance = \"huge\"\n")).is_err());
        assert!(SourceRegistry::parse("[[source]]\nid = \"a\"\nextra = 1\n").is_err());
        assert!(SourceRegistry::parse("extra = 1\n").is_err());
    }

    #[test]
    fn every_family_slug_round_trips() {
        #[derive(Deserialize)]
        struct Wrapper {
            family: Family,
        }
        for family in Family::ALL {
            assert_eq!(Family::from_slug(family.slug()), Some(family));
            let text = format!("family = \"{}\"\n", family.slug());
            assert_eq!(toml::from_str::<Wrapper>(&text).unwrap().family, family);
        }
        assert_eq!(Family::from_slug("nope"), None);
    }

    #[test]
    fn a_source_with_all_its_keys_has_no_problems() {
        let registry = SourceRegistry::parse(
            "[[source]]\nid = \"ecma-48\"\ntitle = \"ECMA-48\"\nkind = \"de-facto\"\n\
             url = \"https://example.org/\"\n",
        )
        .unwrap();
        assert_eq!(registry.source[0].kind, SourceKind::DeFacto);
        assert_empty(&source_problems(&registry.source[0], &patterns()));
    }

    #[test]
    fn a_bad_source_id_title_or_url_is_a_problem() {
        let good = Source {
            id: "ecma-48".to_owned(),
            title: "T".to_owned(),
            kind: SourceKind::Specification,
            url: "https://example.org/".to_owned(),
        };
        let patterns = patterns();
        for id in ["", "-a", "A", "a_b", "a b"] {
            let bad = Source {
                id: id.to_owned(),
                ..good.clone()
            };
            assert_one_problem(&source_problems(&bad, &patterns), "source id");
        }
        let bad = Source {
            title: "  ".to_owned(),
            ..good.clone()
        };
        assert_one_problem(&source_problems(&bad, &patterns), "title");
        for url in ["http://example.org/", "example.org", ""] {
            let bad = Source {
                url: url.to_owned(),
                ..good.clone()
            };
            assert_one_problem(&source_problems(&bad, &patterns), "https://");
        }
    }

    #[test]
    fn published_fields_may_not_name_internal_documents() {
        for (field, original) in [
            ("name", "name = \"Cursor Position\""),
            ("syntax", "syntax = \"CSI Pl ; Pc H\""),
            ("summary", "summary = \"Moves the cursor.\""),
        ] {
            let text = VALID.replace(original, &format!("{field} = \"See Task 5.\""));
            let problems = problems_of(&text);
            assert!(
                problems
                    .iter()
                    .any(|p| p.contains(field) && p.contains("internal")),
                "{field}: {problems:?}"
            );
        }
        for field in ["description", "example", "mnemonic"] {
            let problems = problems_of(&valid_with(&format!("{field} = \"Task 5 did it.\"")));
            assert_one_problem(&problems, field);
        }
        assert_empty(&problems_of(&valid_with("example = \"cargo 0.13.2\"")));
    }

    #[test]
    fn published_fields_may_not_hold_stray_html() {
        assert_one_problem(
            &problems_of(&valid_with("description = \"Use <kbd>x</kbd>.\"")),
            "description",
        );
        assert_empty(&problems_of(&valid_with("description = \"Use `<kbd>`.\"")));
    }

    #[test]
    fn internal_notes_may_name_internal_documents() {
        let text = valid_with("internal_notes = \"Task 5 and PLAN_X, 148.4, <b>.\"");
        assert_empty(&problems_of(&text));
    }

    #[test]
    fn name_syntax_mnemonic_and_example_are_one_line() {
        for (field, original) in [
            ("name", "name = \"Cursor Position\""),
            ("syntax", "syntax = \"CSI Pl ; Pc H\""),
        ] {
            let text = VALID.replace(original, &format!("{field} = \"a\\nb\""));
            assert_one_problem(&problems_of(&text), "one line");
        }
        for field in ["mnemonic", "example"] {
            let text = valid_with(&format!("{field} = \"a\\nb\""));
            assert_one_problem(&problems_of(&text), "one line");
        }
        assert_empty(&problems_of(&valid_with("example = \"a b\"")));
    }

    #[test]
    fn an_empty_name_or_syntax_is_a_problem() {
        let problems = problems_of(&VALID.replace("\"Cursor Position\"", "\" \""));
        assert_one_problem(&problems, "`name` is empty");
        let problems = problems_of(&VALID.replace("\"CSI Pl ; Pc H\"", "\"\""));
        assert_one_problem(&problems, "`syntax` is empty");
    }

    #[test]
    fn a_summary_is_one_sentence_of_bounded_length() {
        assert_empty(&summary_problems("Moves the cursor."));
        assert_eq!(summary_problems("  ").len(), 1);
        assert_eq!(summary_problems("One.\nTwo.").len(), 1);
        assert_eq!(summary_problems("No stop").len(), 1);
        let at_limit = format!("{}.", "é".repeat(MAX_SUMMARY_CHARS - 1));
        assert_empty(&summary_problems(&at_limit));
        let over = format!("{}.", "a".repeat(MAX_SUMMARY_CHARS));
        assert_eq!(summary_problems(&over).len(), 1);
        assert_one_problem(
            &problems_of(&VALID.replace("Moves the cursor.", "Moves the cursor")),
            "full stop",
        );
    }

    #[test]
    fn an_entry_needs_a_reference() {
        let text = VALID.split("[[reference]]").next().unwrap();
        assert_one_problem(&problems_of(text), "no `[[reference]]`");
    }

    #[test]
    fn a_reference_never_has_both_a_section_and_an_anchor() {
        assert_one_problem(
            &problems_of(&format!("{VALID}anchor = \"x\"\n")),
            "both `section` and `anchor`",
        );
        assert_one_problem(
            &problems_of(&VALID.replace("section = \"8.3.21\"\n", "")),
            "none of",
        );
        assert_one_problem(&problems_of(&VALID.replace("\"8.3.21\"", "\" \"")), "blank");
        assert_empty(&problems_of(&VALID.replace("section", "anchor")));
    }

    #[test]
    fn a_reference_may_be_a_page_alone_or_with_a_section_or_an_anchor() {
        let without_locator = VALID.replace("section = \"8.3.21\"\n", "");
        for locator in [
            "page = \"CUP.html\"\n",
            "page = \"CUP.html\"\nanchor = \"x\"\n",
            "page = \"CUP.html\"\nsection = \"2\"\n",
        ] {
            let text = format!("{without_locator}{locator}");
            assert_empty(&problems_of(&text));
            assert_eq!(
                Entry::parse(&text).unwrap().reference[0].page.as_deref(),
                Some("CUP.html")
            );
        }
        assert_one_problem(
            &problems_of(&format!("{VALID}page = \"CUP.html\"\nanchor = \"x\"\n")),
            "both `section` and `anchor`",
        );
    }

    #[test]
    fn a_page_is_a_relative_path_without_a_fragment_or_spaces() {
        let with_page = |page: &str| {
            format!(
                "{}page = {page:?}\n",
                VALID.replace("section = \"8.3.21\"\n", "")
            )
        };
        for good in ["CUP.html", "a/b.html", "x"] {
            assert_empty(&problems_of(&with_page(good)));
        }
        for (bad, why) in [
            ("", "empty"),
            ("https://example.org/x.html", "URL"),
            ("/CUP.html", "starts with `/`"),
            ("CUP.html#x", "`#`"),
            ("CUP .html", "whitespace"),
            ("CUP\t.html", "whitespace"),
            ("../CUP.html", "`..`"),
            ("a/../b", "`..`"),
        ] {
            assert_one_problem(&problems_of(&with_page(bad)), why);
        }
    }

    #[test]
    fn a_gap_is_present_exactly_when_status_is_not_done() {
        let gap = "[gap]\nimportance = \"low\"\n";
        assert_one_problem(
            &problems_of(&format!("{VALID}{gap}")),
            "must not have a `[gap]`",
        );
        for status in ["partial", "stub", "missing"] {
            let text = VALID.replace("\"done\"", &format!("\"{status}\""));
            assert_one_problem(&problems_of(&text), "needs a `[gap]`");
            assert!(problems_of(&format!("{text}{gap}")).is_empty(), "{status}");
        }
    }

    #[test]
    fn a_planned_release_is_v_and_semver() {
        let base = VALID.replace("\"done\"", "\"stub\"");
        for good in ["v0.13.3", "v1.0.0", "v0.14.0-beta.1"] {
            let text = format!("{base}[gap]\nimportance = \"low\"\nplanned = \"{good}\"\n");
            assert!(problems_of(&text).is_empty(), "{good}");
        }
        for bad in ["0.13.3", "v0.13", "Task 5", "", "v", "next"] {
            let text = format!("{base}[gap]\nimportance = \"low\"\nplanned = \"{bad}\"\n");
            assert_one_problem(&problems_of(&text), "planned");
        }
    }

    #[test]
    fn modes_need_a_number_and_other_families_must_not_have_one() {
        for family in ["dec-mode", "ansi-mode"] {
            assert_one_problem(&problems_of(&in_family(VALID, family)), "needs a `number`");
            let text = in_family(&valid_with("number = 1049"), family);
            assert!(problems_of(&text).is_empty(), "{family}");
        }
        assert_one_problem(
            &problems_of(&valid_with("number = 1")),
            "must not have a `number`",
        );
    }

    #[test]
    fn codes_are_for_sgr_and_a_rising_range() {
        let sgr_with = |codes: &str| in_family(&valid_with(&format!("codes = \"{codes}\"")), "sgr");
        for good in ["30-37", "1", "38-39"] {
            assert!(problems_of(&sgr_with(good)).is_empty(), "{good}");
        }
        for bad in ["a", "30-", "-37", "30--37", "30-37-40", " 30", "1-2 "] {
            assert_one_problem(&problems_of(&sgr_with(bad)), "`codes`");
        }
        for bad in ["37-30", "30-30", "1-99999999999"] {
            assert_one_problem(&problems_of(&sgr_with(bad)), "start below");
        }
        assert_one_problem(
            &problems_of(&valid_with("codes = \"30-37\"")),
            "must not have `codes`",
        );
    }

    #[test]
    fn an_sgr_entry_needs_codes() {
        assert_one_problem(&problems_of(&in_family(VALID, "sgr")), "needs `codes`");
    }

    #[test]
    fn a_mode_id_is_its_family_and_number() {
        let entry = Entry::parse(&in_family(&valid_with("number = 25"), "dec-mode")).unwrap();
        assert_empty(&identity_problems("dec-mode-25", &entry));
        let found = identity_problems("dec-mode-1049", &entry);
        assert_one_problem(&found, "\"dec-mode-25\"");
        let entry = Entry::parse(&in_family(&valid_with("number = 4"), "ansi-mode")).unwrap();
        assert_empty(&identity_problems("ansi-mode-4", &entry));
        assert_one_problem(
            &identity_problems("ansi-mode-04", &entry),
            "\"ansi-mode-4\"",
        );
    }

    #[test]
    fn an_sgr_id_is_sgr_and_its_codes() {
        let entry = Entry::parse(&in_family(&valid_with("codes = \"30-37\""), "sgr")).unwrap();
        assert_empty(&identity_problems("sgr-30-37", &entry));
        assert_one_problem(&identity_problems("sgr-30", &entry), "\"sgr-30-37\"");
        let single = Entry::parse(&in_family(&valid_with("codes = \"1\""), "sgr")).unwrap();
        assert_empty(&identity_problems("sgr-1", &single));
    }

    #[test]
    fn an_id_is_not_tied_to_content_for_the_other_families() {
        let entry = Entry::parse(VALID).unwrap();
        assert_empty(&identity_problems("csi-anything", &entry));
    }

    #[test]
    fn codes_ranges_parse_as_a_number_or_a_rising_range() {
        assert_eq!(codes_range("1"), Some((1, 1)));
        assert_eq!(codes_range("30-37"), Some((30, 37)));
        for bad in ["37-30", "30-30", "a", "30-", "-37", ""] {
            assert_eq!(codes_range(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_anchor_may_not_hold_characters_that_break_a_link() {
        let with_anchor =
            |anchor: &str| VALID.replace("section = \"8.3.21\"", &format!("anchor = {anchor:?}"));
        for good in ["h3-Functions", "NDECCKM", "a_b.c:d", "progress-(osc-94)"] {
            assert_empty(&problems_of(&with_anchor(good)));
        }
        for bad in ["a b", "a\tb", "a[b", "a]b", "a<b", "a>b"] {
            assert_one_problem(&problems_of(&with_anchor(bad)), "anchor");
        }
    }

    #[test]
    fn a_section_may_not_hold_square_brackets() {
        let with_section = |section: &str| VALID.replace("8.3.21", section);
        assert_empty(&problems_of(&with_section("Functions using CSI (a, b)")));
        for bad in ["a[b", "a]b"] {
            assert_one_problem(&problems_of(&with_section(bad)), "section");
        }
    }

    #[test]
    fn a_not_planned_gap_has_no_planned_release() {
        let base = VALID.replace("\"done\"", "\"stub\"");
        let text = format!("{base}[gap]\nimportance = \"not-planned\"\nplanned = \"v0.13.3\"\n");
        assert_one_problem(&problems_of(&text), "not-planned");
        let text = format!("{base}[gap]\nimportance = \"not-planned\"\n");
        assert_empty(&problems_of(&text));
    }

    #[test]
    fn mnemonic_example_and_description_are_left_out_rather_than_empty() {
        for field in ["mnemonic", "example", "description"] {
            for empty in ["", "  "] {
                let found = problems_of(&valid_with(&format!("{field} = \"{empty}\"")));
                assert_one_problem(&found, &format!("`{field}` is empty"));
            }
        }
    }

    #[test]
    fn a_source_title_is_published_text() {
        let source = Source {
            id: "ecma-48".to_owned(),
            title: "ECMA-48, see Task 123".to_owned(),
            kind: SourceKind::Specification,
            url: "https://example.org/".to_owned(),
        };

        let found = source_problems(&source, &patterns());

        assert_one_problem(&found, "source ecma-48 title");
        assert_one_problem(&found, "internal planning document");
        let clean = Source {
            title: "ECMA-48: Control Functions, 5th edition".to_owned(),
            ..source
        };
        assert_empty(&source_problems(&clean, &patterns()));
    }

    #[test]
    fn a_reference_section_is_published_text() {
        let text = VALID.replace("\"8.3.21\"", "\"8.3.21, see Task 123\"");

        let found = problems_of(&text);

        assert_one_problem(&found, "reference 1 section");
        assert_one_problem(&found, "internal planning document");
    }

    #[test]
    fn internal_notes_may_name_tasks_but_a_reference_section_may_not() {
        let notes = valid_with("internal_notes = \"Task 123 audit; see PLAN_VERSION_999_9.\"");

        assert_empty(&problems_of(&notes));
    }

    #[test]
    fn published_text_problems_name_the_field() {
        let found = patterns().published_text_problems("concept page", "See Task 5.");
        assert_one_problem(&found, "concept page");
        assert_empty(&patterns().published_text_problems("concept page", "Plain text."));
    }
}
