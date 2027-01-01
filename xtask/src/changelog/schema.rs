// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The changelog data model and the rules that apply to a single entry.
//!
//! Every changelog file is TOML. A fragment in `changelog.d/` is one [`Entry`]
//! at the top level of the file; a version file in `changelog/` is a
//! [`ReleasedVersion`] holding its entries as `[[entry]]` tables. Unknown keys
//! are errors, and enum values are kebab-case.
//!
//! The validators here are pure functions over parsed values and strings, so
//! they run without a filesystem. The file-level and cross-file rules live in
//! the parent module.

use std::collections::BTreeSet;

use regex::Regex;
use serde::Deserialize;

use crate::published_text::{text_problems, PublishedText};

/// The longest permitted `summary`, in characters.
pub const MAX_SUMMARY_CHARS: usize = 160;

/// What a fragment's file name must match.
pub const FRAGMENT_FILE_NAME_PATTERN: &str = r"^[a-z0-9][a-z0-9-]*\.toml$";

/// What a GitHub security advisory id must match. The alphabet is the one
/// GitHub uses for the three groups: no vowels and none of `0 1 l o i u`.
pub const ADVISORY_PATTERN: &str = r"^GHSA(-[23456789cfghjmpqrvwx]{4}){3}$";

/// What kind of change an entry describes. The declaration order is the order
/// the kinds render in.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// New functionality.
    Added,
    /// A change to behaviour that existed before.
    Changed,
    /// A speed or resource improvement a user can notice.
    Performance,
    /// A fix to behaviour that shipped in an earlier release.
    Fixed,
    /// A security fix.
    Security,
    /// Something that still works but is going away.
    Deprecated,
    /// Something that no longer exists.
    Removed,
}

impl Kind {
    /// The name this kind has in a changelog file: the kebab-case form that
    /// deserialisation accepts.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Changed => "changed",
            Self::Performance => "performance",
            Self::Fixed => "fixed",
            Self::Security => "security",
            Self::Deprecated => "deprecated",
            Self::Removed => "removed",
        }
    }
}

/// The part of freminal an entry is about.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "kebab-case")]
pub enum Area {
    /// Escape-sequence and terminal-state behaviour.
    Terminal,
    /// Inline images and the graphics protocols.
    Graphics,
    /// Keyboard input and keyboard protocols.
    Keyboard,
    /// Mouse input and mouse reporting.
    Mouse,
    /// The system clipboard and the PRIMARY selection.
    Clipboard,
    /// Text selection.
    Selection,
    /// Scrollback search.
    Search,
    /// Scrollback storage and navigation.
    Scrollback,
    /// Drawing the terminal surface.
    Rendering,
    /// Font loading, fallback and ligatures.
    Fonts,
    /// Colour themes.
    Themes,
    /// Menus, dialogs, toasts and other chrome.
    Ui,
    /// Tabs, split panes and the multiplexer.
    TabsAndPanes,
    /// Window management.
    Windows,
    /// Saved layouts.
    Layouts,
    /// Session recording.
    Recording,
    /// Shell integration scripts.
    ShellIntegration,
    /// Desktop notifications.
    Notifications,
    /// The configuration file and settings.
    Config,
    /// Command-line arguments.
    Cli,
    /// Packages, installers and distribution.
    Packaging,
}

impl Area {
    /// The name this area has in a changelog file: the kebab-case form that
    /// deserialisation accepts.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Graphics => "graphics",
            Self::Keyboard => "keyboard",
            Self::Mouse => "mouse",
            Self::Clipboard => "clipboard",
            Self::Selection => "selection",
            Self::Search => "search",
            Self::Scrollback => "scrollback",
            Self::Rendering => "rendering",
            Self::Fonts => "fonts",
            Self::Themes => "themes",
            Self::Ui => "ui",
            Self::TabsAndPanes => "tabs-and-panes",
            Self::Windows => "windows",
            Self::Layouts => "layouts",
            Self::Recording => "recording",
            Self::ShellIntegration => "shell-integration",
            Self::Notifications => "notifications",
            Self::Config => "config",
            Self::Cli => "cli",
            Self::Packaging => "packaging",
        }
    }

    /// The name the changelog shows for this area.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal emulation",
            Self::Graphics => "Graphics",
            Self::Keyboard => "Keyboard",
            Self::Mouse => "Mouse",
            Self::Clipboard => "Clipboard",
            Self::Selection => "Selection",
            Self::Search => "Search",
            Self::Scrollback => "Scrollback",
            Self::Rendering => "Rendering",
            Self::Fonts => "Fonts",
            Self::Themes => "Themes",
            Self::Ui => "Interface",
            Self::TabsAndPanes => "Tabs and panes",
            Self::Windows => "Window management",
            Self::Layouts => "Layouts",
            Self::Recording => "Recording",
            Self::ShellIntegration => "Shell integration",
            Self::Notifications => "Notifications",
            Self::Config => "Configuration",
            Self::Cli => "Command line",
            Self::Packaging => "Packaging",
        }
    }
}

/// An operating system an entry is limited to.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "kebab-case")]
pub enum Platform {
    /// Linux.
    Linux,
    /// macOS.
    Macos,
    /// Windows.
    Windows,
}

impl Platform {
    /// The name this platform has in a changelog file: the kebab-case form
    /// that deserialisation accepts.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Macos => "macos",
            Self::Windows => "windows",
        }
    }

    /// The name the changelog shows for this platform.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Linux => "Linux",
            Self::Macos => "macOS",
            Self::Windows => "Windows",
        }
    }
}

/// One user-visible change.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// What kind of change this is.
    pub kind: Kind,
    /// The part of freminal it is about.
    pub area: Area,
    /// One sentence, ending in a full stop.
    pub summary: String,
    /// Markdown shown under the summary.
    #[serde(default)]
    pub details: Option<String>,
    /// Markdown saying what to do about a breaking change; present only on one.
    #[serde(default)]
    pub migration: Option<String>,
    /// The platforms the change is limited to; empty means every platform.
    #[serde(default)]
    pub platforms: Vec<Platform>,
    /// Pull request numbers in `fredsystems/freminal`.
    #[serde(default)]
    pub prs: Vec<u64>,
    /// Issue numbers in `fredsystems/freminal`.
    #[serde(default)]
    pub issues: Vec<u64>,
    /// GitHub security advisory ids.
    #[serde(default)]
    pub advisories: Vec<String>,
    /// Why a security entry has no advisory of freminal's own, for example
    /// because the flaw is in a dependency that has its own. A note for the
    /// check only: it is neither rendered nor exported.
    #[serde(default)]
    pub no_advisory: Option<String>,
}

/// An [`Entry`] read from `changelog.d/`, with the name of the file it came from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Fragment {
    /// The file name, without its directory.
    pub file_name: String,
    /// The change the file describes.
    pub entry: Entry,
}

impl Fragment {
    /// Parse the text of the fragment file `file_name`.
    ///
    /// # Errors
    ///
    /// Returns the TOML error when `text` is not a single valid [`Entry`].
    pub fn parse(file_name: &str, text: &str) -> Result<Self, toml::de::Error> {
        Ok(Self {
            file_name: file_name.to_owned(),
            entry: toml::from_str(text)?,
        })
    }
}

/// A published advisory that a released version does not fix, and why.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UnfixedAdvisory {
    /// The GitHub security advisory id.
    pub id: String,
    /// Why the version does not fix it.
    pub reason: String,
}

/// A released version: one file in `changelog/`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReleasedVersion {
    /// `SemVer` without the leading `v`.
    pub version: String,
    /// The release's publication date, `YYYY-MM-DD`.
    pub date: String,
    /// The plan versions this release delivered, when they differ from `version`.
    #[serde(default)]
    pub roadmap: Vec<String>,
    /// Markdown saying what the release is about.
    pub highlights: String,
    /// The published advisories this version does not fix. A note for the
    /// checks only: it is neither rendered nor exported.
    #[serde(default)]
    pub unfixed_advisories: Vec<UnfixedAdvisory>,
    /// The release's changes, the `[[entry]]` tables of the file.
    #[serde(default)]
    pub entry: Vec<Entry>,
}

impl ReleasedVersion {
    /// Parse the text of a version file.
    ///
    /// # Errors
    ///
    /// Returns the TOML error when `text` is not a valid [`ReleasedVersion`].
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }
}

/// The compiled regular expressions the rules use, built once per run.
#[derive(Debug)]
pub struct Patterns {
    fragment_file_name: Regex,
    advisory: Regex,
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
            fragment_file_name: Regex::new(FRAGMENT_FILE_NAME_PATTERN)?,
            advisory: Regex::new(ADVISORY_PATTERN)?,
            published: PublishedText::new()?,
        })
    }

    /// The checks every published text field must pass.
    #[must_use]
    pub const fn published(&self) -> &PublishedText {
        &self.published
    }

    /// Whether `name` is a valid fragment file name.
    #[must_use]
    pub fn is_fragment_file_name(&self, name: &str) -> bool {
        self.fragment_file_name.is_match(name)
    }
}

/// Every rule that applies to one entry, as human-readable messages.
#[must_use]
pub fn entry_problems(entry: &Entry, patterns: &Patterns) -> Vec<String> {
    let mut problems = summary_problems(&entry.summary);
    problems.extend(text_problems(
        "summary",
        &entry.summary,
        patterns.published(),
    ));
    for (name, numbers) in [("prs", &entry.prs), ("issues", &entry.issues)] {
        if numbers.contains(&0) {
            problems.push(format!("`{name}` must be positive numbers, found 0"));
        }
    }
    for advisory in &entry.advisories {
        if !patterns.advisory.is_match(advisory) {
            problems.push(format!(
                "advisory {advisory:?} is not a GHSA id (expected GHSA-xxxx-xxxx-xxxx)"
            ));
        }
    }
    if entry.no_advisory.is_some() {
        if !entry.advisories.is_empty() {
            problems
                .push("`no_advisory` and `advisories` cannot both be set; remove one".to_owned());
        }
        if entry.kind != Kind::Security {
            problems.push("`no_advisory` belongs only on a `security` entry".to_owned());
        }
    }
    if entry.kind == Kind::Security && entry.advisories.is_empty() && entry.no_advisory.is_none() {
        problems.push(
            "a `security` entry must name the advisories it fixes in `advisories`, \
             or say in `no_advisory` why there is none"
                .to_owned(),
        );
    }
    for (name, text) in [
        ("details", entry.details.as_deref()),
        ("migration", entry.migration.as_deref()),
        ("no_advisory", entry.no_advisory.as_deref()),
    ] {
        if let Some(text) = text {
            if text.trim().is_empty() {
                problems.push(format!(
                    "`{name}` is blank; remove the key or write something"
                ));
            }
            problems.extend(text_problems(name, text, patterns.published()));
        }
    }
    problems
}

/// The rules for the `unfixed_advisories` of a version file: each id is a GHSA
/// id, listed once, with a reason, and not one an entry of the same file fixes.
#[must_use]
pub fn unfixed_advisory_problems(released: &ReleasedVersion, patterns: &Patterns) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen = BTreeSet::new();
    for UnfixedAdvisory { id, reason } in &released.unfixed_advisories {
        if !patterns.advisory.is_match(id) {
            problems.push(format!(
                "unfixed advisory {id:?} is not a GHSA id (expected GHSA-xxxx-xxxx-xxxx)"
            ));
        }
        if !seen.insert(id.as_str()) {
            problems.push(format!("`unfixed_advisories` lists {id} more than once"));
        }
        if reason.trim().is_empty() {
            problems.push(format!("the reason for unfixed advisory {id} is blank"));
        }
        problems.extend(text_problems(
            &format!("unfixed_advisories reason for {id}"),
            reason,
            patterns.published(),
        ));
        if released
            .entry
            .iter()
            .any(|entry| entry.advisories.contains(id))
        {
            problems.push(format!(
                "{id} is in `unfixed_advisories` and also in the `advisories` of an entry"
            ));
        }
    }
    problems
}

/// The rules for a `summary`: non-empty, one line, short, and a sentence.
#[must_use]
pub fn summary_problems(summary: &str) -> Vec<String> {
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

/// Why `date` is not a real `YYYY-MM-DD` calendar date, or `None` when it is.
#[must_use]
pub fn date_problem(date: &str) -> Option<String> {
    let Some((year, month, day)) = split_date(date) else {
        return Some(format!("date {date:?} is not in the form YYYY-MM-DD"));
    };
    if !(1..=12).contains(&month) {
        return Some(format!("date {date:?} has no month {month}"));
    }
    if day < 1 || day > days_in_month(year, month) {
        return Some(format!("date {date:?} has no day {day} in that month"));
    }
    None
}

/// The year, month and day of a string of exactly the shape `YYYY-MM-DD`.
fn split_date(date: &str) -> Option<(u32, u32, u32)> {
    let mut parts = date.split('-');
    let year = digits(parts.next()?, 4)?;
    let month = digits(parts.next()?, 2)?;
    let day = digits(parts.next()?, 2)?;
    if parts.next().is_some() {
        return None;
    }
    Some((year, month, day))
}

/// `text` as a number, when it is exactly `width` ASCII digits.
fn digits(text: &str, width: usize) -> Option<u32> {
    if text.len() == width && text.bytes().all(|byte| byte.is_ascii_digit()) {
        text.parse().ok()
    } else {
        None
    }
}

/// The number of days in `month` (1 to 12) of `year`; zero for any other month.
const fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Whether `year` is a Gregorian leap year.
const fn is_leap_year(year: u32) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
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

    fn assert_not_empty<T: std::fmt::Debug>(items: &[T]) {
        assert!(!items.is_empty(), "expected something, found {items:?}");
    }

    fn entry(extra: &str) -> Result<Entry, toml::de::Error> {
        toml::from_str(&format!(
            "kind = \"fixed\"\narea = \"terminal\"\nsummary = \"Something works.\"\n{extra}"
        ))
    }

    fn problems_of(extra: &str) -> Vec<String> {
        entry_problems(&entry(extra).unwrap(), &patterns())
    }

    #[test]
    fn a_minimal_entry_parses_with_empty_lists_and_no_problems() {
        let parsed = entry("").unwrap();
        assert_empty(&parsed.platforms);
        assert_empty(&parsed.prs);
        assert_empty(&parsed.issues);
        assert_empty(&parsed.advisories);
        assert_eq!(parsed.no_advisory, None);
        assert_eq!(parsed.details, None);
        assert_eq!(parsed.migration, None);
        assert_empty(&entry_problems(&parsed, &patterns()));
    }

    #[test]
    fn a_fully_populated_entry_parses() {
        let parsed = entry(
            "details = \"More.\"\nmigration = \"Do this.\"\nplatforms = [\"linux\", \"macos\"]\n\
             prs = [1, 2]\nissues = [3]\nadvisories = [\"GHSA-8f32-mj37-fw6v\"]\n",
        )
        .unwrap();
        assert_eq!(parsed.kind, Kind::Fixed);
        assert_eq!(parsed.area, Area::Terminal);
        assert_eq!(parsed.platforms, [Platform::Linux, Platform::Macos]);
        assert_eq!(parsed.prs, [1, 2]);
        assert_eq!(parsed.issues, [3]);
        assert_empty(&entry_problems(&parsed, &patterns()));
    }

    #[test]
    fn an_unknown_key_is_rejected() {
        assert!(entry("surprise = 1\n").is_err());
    }

    #[test]
    fn an_unknown_kind_area_or_platform_is_rejected() {
        assert!(toml::from_str::<Entry>(
            "kind = \"fixd\"\narea = \"terminal\"\nsummary = \"A.\"\n"
        )
        .is_err());
        assert!(toml::from_str::<Entry>(
            "kind = \"fixed\"\narea = \"everything\"\nsummary = \"A.\"\n"
        )
        .is_err());
        assert!(entry("platforms = [\"beos\"]\n").is_err());
    }

    #[test]
    fn kebab_case_area_values_parse() {
        for (slug, area) in [
            ("tabs-and-panes", Area::TabsAndPanes),
            ("shell-integration", Area::ShellIntegration),
        ] {
            let parsed: Entry = toml::from_str(&format!(
                "kind = \"added\"\narea = \"{slug}\"\nsummary = \"A.\"\n"
            ))
            .unwrap();
            assert_eq!(parsed.area, area);
        }
    }

    #[test]
    fn kinds_are_declared_in_render_order() {
        let mut kinds = [
            Kind::Removed,
            Kind::Deprecated,
            Kind::Security,
            Kind::Fixed,
            Kind::Performance,
            Kind::Changed,
            Kind::Added,
        ];
        kinds.sort();
        assert_eq!(
            kinds,
            [
                Kind::Added,
                Kind::Changed,
                Kind::Performance,
                Kind::Fixed,
                Kind::Security,
                Kind::Deprecated,
                Kind::Removed,
            ]
        );
    }

    #[test]
    fn display_names_match_the_documented_names() {
        assert_eq!(Area::Terminal.display_name(), "Terminal emulation");
        assert_eq!(Area::Ui.display_name(), "Interface");
        assert_eq!(Area::TabsAndPanes.display_name(), "Tabs and panes");
        assert_eq!(Area::ShellIntegration.display_name(), "Shell integration");
        assert_eq!(Area::Config.display_name(), "Configuration");
        assert_eq!(Area::Cli.display_name(), "Command line");
        assert_eq!(Platform::Linux.display_name(), "Linux");
        assert_eq!(Platform::Macos.display_name(), "macOS");
        assert_eq!(Platform::Windows.display_name(), "Windows");
    }

    #[test]
    fn a_fragment_remembers_its_file_name() {
        let fragment = Fragment::parse(
            "reverse-wrap.toml",
            "kind = \"fixed\"\narea = \"terminal\"\nsummary = \"Works.\"\n",
        )
        .unwrap();
        assert_eq!(fragment.file_name, "reverse-wrap.toml");
        assert_eq!(fragment.entry.kind, Kind::Fixed);
        assert!(Fragment::parse("x.toml", "kind = \"fixed\"\n").is_err());
    }

    #[test]
    fn a_version_file_holds_entry_tables_and_rejects_unknown_keys() {
        let text = "version = \"1.0.0\"\ndate = \"2026-01-01\"\nhighlights = \"H.\"\n\
                    [[entry]]\nkind = \"added\"\narea = \"cli\"\nsummary = \"A.\"\n";
        let parsed = ReleasedVersion::parse(text).unwrap();
        assert_eq!(parsed.entry.len(), 1);
        assert_empty(&parsed.roadmap);
        assert!(ReleasedVersion::parse(&format!("{text}extra = 1\n")).is_err());
    }

    #[test]
    fn fragment_file_names_follow_the_pattern() {
        let patterns = patterns();
        for good in [
            "a.toml",
            "reverse-wrap-xterm.toml",
            "0-start.toml",
            "x9.toml",
        ] {
            assert!(patterns.is_fragment_file_name(good), "{good}");
        }
        for bad in [
            "A.toml",
            "-a.toml",
            "a_b.toml",
            "a.txt",
            "a.toml.bak",
            ".toml",
            "a b.toml",
            "a.TOML",
        ] {
            assert!(!patterns.is_fragment_file_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_good_summary_has_no_problems() {
        assert_empty(&summary_problems("Backspace works."));
    }

    #[test]
    fn an_empty_summary_is_a_problem() {
        assert_eq!(summary_problems("").len(), 1);
        assert_eq!(summary_problems("   ").len(), 1);
    }

    #[test]
    fn a_multi_line_summary_is_a_problem() {
        assert_not_empty(&summary_problems("One.\nTwo."));
        assert_not_empty(&summary_problems("One.\r\nTwo."));
    }

    #[test]
    fn a_summary_over_the_limit_is_a_problem_and_at_the_limit_is_not() {
        let at_limit = format!("{}.", "a".repeat(MAX_SUMMARY_CHARS - 1));
        assert_empty(&summary_problems(&at_limit));
        let over = format!("{}.", "a".repeat(MAX_SUMMARY_CHARS));
        assert_not_empty(&summary_problems(&over));
    }

    #[test]
    fn the_summary_limit_counts_characters_not_bytes() {
        let at_limit = format!("{}.", "é".repeat(MAX_SUMMARY_CHARS - 1));
        assert_empty(&summary_problems(&at_limit));
    }

    #[test]
    fn a_summary_must_end_with_a_full_stop() {
        assert_not_empty(&summary_problems("No stop"));
        assert_not_empty(&summary_problems("Question?"));
    }

    #[test]
    fn positive_pr_and_issue_numbers_pass_and_zero_fails() {
        assert_empty(&problems_of("prs = [1, 625]\nissues = [7]\n"));
        assert_eq!(problems_of("prs = [0]\n").len(), 1);
        assert_eq!(problems_of("issues = [4, 0]\n").len(), 1);
    }

    #[test]
    fn a_negative_pr_number_is_rejected_at_parse_time() {
        assert!(entry("prs = [-1]\n").is_err());
    }

    #[test]
    fn well_formed_advisories_pass() {
        assert_empty(&problems_of(
            "advisories = [\"GHSA-8f32-mj37-fw6v\", \"GHSA-cfgh-jmpq-rvwx\"]\n",
        ));
    }

    #[test]
    fn malformed_advisories_fail() {
        for bad in [
            "GHSA-cfgh-2345",
            "ghsa-cfgh-2345-vwxc",
            "GHSA-8f32-mj37-fw6v-cfgh",
            // `o`, `l`, `i`, `u`, `y`, `0` and `1` are outside the alphabet.
            "GHSA-cfgo-2345-vwxc",
            "GHSA-cfgh-2345-vwxy",
            "GHSA-cfgh-2345-vwx1",
            "GHSA-CFGH-2345-VWXC",
            "CVE-2026-1234",
        ] {
            assert_eq!(
                problems_of(&format!("advisories = [\"{bad}\"]\n")).len(),
                1,
                "{bad}"
            );
        }
    }

    /// The problems of a `security` entry that also has the keys in `extra`.
    fn security_problems_of(extra: &str) -> Vec<String> {
        let mut parsed = entry(extra).unwrap();
        parsed.kind = Kind::Security;
        entry_problems(&parsed, &patterns())
    }

    #[test]
    fn a_security_entry_may_say_why_it_has_no_advisory() {
        let extra = "no_advisory = \"The flaw is in a dependency.\"\n";
        assert_eq!(
            entry(extra).unwrap().no_advisory.as_deref(),
            Some("The flaw is in a dependency.")
        );
        assert_empty(&security_problems_of(extra));
    }

    #[test]
    fn a_security_entry_needs_an_advisory_or_a_reason() {
        for neither in ["", "advisories = []\n"] {
            let problems = security_problems_of(neither);
            assert_eq!(problems.len(), 1, "{neither:?}: {problems:?}");
            assert!(
                problems[0].contains("in `advisories`") && problems[0].contains("`no_advisory`"),
                "{problems:?}"
            );
        }
        assert_empty(&security_problems_of(
            "advisories = [\"GHSA-8f32-mj37-fw6v\"]\n",
        ));
        assert_empty(&security_problems_of("no_advisory = \"None.\"\n"));
        assert_empty(&security_problems_of(
            "advisories = []\nno_advisory = \"None.\"\n",
        ));
        // Another kind needs neither.
        assert_empty(&problems_of(""));
        assert_empty(&problems_of("advisories = []\n"));
    }

    #[test]
    fn a_reason_beside_an_advisory_is_a_problem() {
        let problems = security_problems_of(
            "advisories = [\"GHSA-8f32-mj37-fw6v\"]\nno_advisory = \"None.\"\n",
        );
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("cannot both be set"), "{problems:?}");
    }

    #[test]
    fn a_reason_on_an_entry_that_is_not_security_is_a_problem() {
        let problems = problems_of("no_advisory = \"None.\"\n");
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("`security`"), "{problems:?}");
    }

    #[test]
    fn a_blank_reason_is_a_problem() {
        for blank in ["", "   ", "\\n\\n", " \\t\\n "] {
            let problems = security_problems_of(&format!("no_advisory = \"{blank}\"\n"));
            assert_eq!(problems.len(), 1, "{blank:?}: {problems:?}");
            assert!(problems[0].contains("no_advisory") && problems[0].contains("blank"));
        }
    }

    #[test]
    fn a_reason_must_pass_the_published_text_rules() {
        for (reason, expected) in [
            ("See Task 12.", "no_advisory"),
            ("Only <b>bold</b>.", "backticks"),
        ] {
            let problems = security_problems_of(&format!("no_advisory = \"{reason}\"\n"));
            assert_eq!(problems.len(), 1, "{reason}: {problems:?}");
            assert!(problems[0].contains("no_advisory"), "{problems:?}");
            assert!(problems[0].contains(expected), "{problems:?}");
        }
    }

    #[test]
    fn internal_references_are_found_in_every_text_field() {
        let head = "kind = \"fixed\"\narea = \"cli\"\n";
        for (field, body) in [
            ("summary", "summary = \"Done in Task 5.\"\n"),
            (
                "details",
                "summary = \"Done.\"\ndetails = \"See Task 12 for more.\"\n",
            ),
            (
                "migration",
                "summary = \"Done.\"\nmigration = \"See 126.C1.\"\n",
            ),
        ] {
            let text = format!("{head}{body}");
            let parsed: Entry = toml::from_str(&text).unwrap();
            let problems = entry_problems(&parsed, &patterns());
            assert_eq!(problems.len(), 1, "{field}: {problems:?}");
            assert!(problems[0].contains(field), "{field}: {problems:?}");
        }
    }

    #[test]
    fn a_tag_in_prose_is_a_problem_in_every_text_field() {
        let head = "kind = \"fixed\"\narea = \"cli\"\n";
        for (field, body) in [
            ("summary", "summary = \"Shows <b>bold</b> text.\"\n"),
            (
                "details",
                "summary = \"Done.\"\ndetails = \"Use <kbd>Ctrl</kbd>.\"\n",
            ),
            (
                "migration",
                "summary = \"Done.\"\nmigration = \"Replace </div> here.\"\n",
            ),
        ] {
            let parsed: Entry = toml::from_str(&format!("{head}{body}")).unwrap();
            let problems = entry_problems(&parsed, &patterns());
            assert_eq!(problems.len(), 1, "{field}: {problems:?}");
            assert!(problems[0].contains(field), "{field}: {problems:?}");
            assert!(problems[0].contains("backticks"), "{field}: {problems:?}");
        }
    }

    #[test]
    fn present_details_and_migration_must_not_be_blank() {
        for field in ["details", "migration"] {
            for blank in ["", "   ", "\\n\\n", " \\t\\n "] {
                let problems = problems_of(&format!("{field} = \"{blank}\"\n"));
                assert_eq!(problems.len(), 1, "{field} {blank:?}: {problems:?}");
                assert!(problems[0].contains(field) && problems[0].contains("blank"));
            }
            assert_empty(&problems_of(&format!("{field} = \"Something.\"\n")));
        }
    }

    #[test]
    fn real_calendar_dates_pass() {
        for good in [
            "2026-12-14",
            "2026-01-31",
            "2026-04-30",
            "2026-02-28",
            "2024-02-29",
            "2000-02-29",
            "2026-12-31",
        ] {
            assert_eq!(date_problem(good), None, "{good}");
        }
    }

    #[test]
    fn impossible_or_malformed_dates_fail() {
        for bad in [
            "2026-02-29",
            "1900-02-29",
            "2100-02-29",
            "2026-04-31",
            "2026-13-01",
            "2026-00-10",
            "2026-01-00",
            "2026-01-32",
            "26-01-01",
            "2026-1-1",
            "2026/01/01",
            "2026-01-01 ",
            "2026-01-01T00:00:00Z",
            "+026-01-01",
            "",
            "yesterday",
        ] {
            assert!(date_problem(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn leap_years_follow_the_gregorian_rule() {
        assert!(is_leap_year(2024));
        assert!(is_leap_year(2000));
        assert!(!is_leap_year(1900));
        assert!(!is_leap_year(2100));
        assert!(!is_leap_year(2026));
    }

    /// Parse `value` as a quoted TOML string into `T`, the way a file does.
    fn from_slug<T: serde::de::DeserializeOwned>(value: &str) -> T {
        #[derive(Deserialize)]
        struct Wrapper<T> {
            value: T,
        }
        toml::from_str::<Wrapper<T>>(&format!("value = \"{value}\""))
            .unwrap()
            .value
    }

    #[test]
    fn every_slug_deserialises_back_to_its_variant() {
        for kind in [
            Kind::Added,
            Kind::Changed,
            Kind::Performance,
            Kind::Fixed,
            Kind::Security,
            Kind::Deprecated,
            Kind::Removed,
        ] {
            assert_eq!(from_slug::<Kind>(kind.slug()), kind);
        }
        for area in [
            Area::Terminal,
            Area::Graphics,
            Area::Keyboard,
            Area::Mouse,
            Area::Clipboard,
            Area::Selection,
            Area::Search,
            Area::Scrollback,
            Area::Rendering,
            Area::Fonts,
            Area::Themes,
            Area::Ui,
            Area::TabsAndPanes,
            Area::Windows,
            Area::Layouts,
            Area::Recording,
            Area::ShellIntegration,
            Area::Notifications,
            Area::Config,
            Area::Cli,
            Area::Packaging,
        ] {
            assert_eq!(from_slug::<Area>(area.slug()), area);
        }
        for platform in [Platform::Linux, Platform::Macos, Platform::Windows] {
            assert_eq!(from_slug::<Platform>(platform.slug()), platform);
        }
    }
}
