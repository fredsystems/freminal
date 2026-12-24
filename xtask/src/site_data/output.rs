// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The shapes of the files in the `site-data` bundle.
//!
//! These are the contract with the website: each struct serialises to exactly
//! the JSON the site reads, and nothing else. They are deliberately separate
//! from the input types (the changelog schema, `Config`, `KeyAction`, ...): a
//! field added to an input is only published once it is copied here on
//! purpose, so a note meant for maintainers cannot reach the site by accident.
//!
//! Every struct also derives `JsonSchema`, so the declared shape of each file
//! (`shape_v*.txt`) is computed from these types and not from the data.
//!
//! Optional values serialise as `null` rather than being left out, so every
//! key is always present and the site never has to distinguish "absent" from
//! "empty". Fields that are plain `bool` are JSON booleans in the contract
//! and are independent facts about one item, not states of a machine.

use serde::Serialize;

/// `manifest.json`: which build of freminal the rest of the bundle describes.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Manifest {
    /// The bundle format version; the site refuses a bundle it does not know.
    pub schema_version: u32,
    /// The release channel the bundle was built for (`stable` or `nightly`);
    /// the site uses it to pick the URL prefix and to show the nightly banner.
    pub channel: String,
    /// The workspace version of freminal, shown on the download page.
    pub version: String,
    /// The git tag the bundle was built for, or `null` for a build that is
    /// not a tagged release.
    pub tag: Option<String>,
    /// The full commit hash the bundle was built from.
    pub commit: String,
    /// The commit's date in strict ISO 8601, shown as the build date.
    pub commit_date: String,
}

/// `config.json`: the configuration reference page.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ConfigFile {
    /// The `[section]` tables of the configuration file, in file order.
    pub sections: Vec<ConfigSection>,
}

/// One `[section]` of the configuration file.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ConfigSection {
    /// The table name, shown as the section heading.
    pub key: String,
    /// Prose describing the section, shown under the heading.
    pub description: String,
    /// The options of the section, in file order.
    pub options: Vec<ConfigOption>,
    /// The Home Manager option the section is set through
    /// (`programs.freminal.settings.<section>`), shown with the section, or
    /// `null` when the Home Manager module does not pass the section through.
    pub home_manager: Option<String>,
}

/// One option of a configuration section.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ConfigOption {
    /// The key name, shown as the option's name.
    pub key: String,
    /// The value type, shown beside the name: `boolean`, `integer`, `number`,
    /// `string`, `array of <type>` or `table of <type>`.
    #[serde(rename = "type")]
    pub kind: String,
    /// The default as a TOML literal, shown verbatim, or `null` for an option
    /// that is unset unless the user sets it.
    pub default: Option<String>,
    /// Prose describing the option.
    pub description: String,
    /// The accepted values of an enumerated option; empty for any other type.
    pub values: Vec<ConfigValue>,
    /// Whether the site marks the option as deprecated.
    pub deprecated: bool,
    /// The places in the Settings window where the option can be set, shown
    /// as "Settings > Tab > Heading"; empty when the window has no control
    /// for it and the option can only be set in the configuration file.
    pub settings: Vec<ConfigSettingsLocation>,
    /// The Home Manager option that sets this option
    /// (`programs.freminal.settings.<section>.<key>`), shown beside the
    /// option, or `null` when the Home Manager module does not set it.
    pub home_manager: Option<String>,
    /// The release that introduced the option, such as `0.9.0` (no leading
    /// `v`), shown as "Since 0.9.0".
    pub since: String,
}

/// One place in the Settings window where an option has a control.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ConfigSettingsLocation {
    /// The tab, as the Settings window labels it.
    pub tab: String,
    /// The heading inside the tab, as the Settings window draws it, or
    /// `null` when the control sits directly in the tab.
    pub group: Option<String>,
}

/// One accepted value of an enumerated configuration option.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ConfigValue {
    /// The value as written in the configuration file.
    pub value: String,
    /// Prose describing what the value does.
    pub description: String,
}

/// `cli.json`: the command-line reference page.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Cli {
    /// The program name, shown in the usage line.
    pub name: String,
    /// The one-paragraph description of the program, shown at the top.
    pub about: String,
    /// The program's options, in `--help` order.
    pub args: Vec<CliArg>,
}

/// One command-line option.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CliArg {
    /// The long name without the leading dashes, shown as `--name`, or `null`
    /// for an option that has none (the positional program, `-e`).
    pub long: Option<String>,
    /// The one-letter short name, or `null` when the option has none.
    pub short: Option<String>,
    /// The placeholder for the option's argument, or `null` for a flag.
    pub value_name: Option<String>,
    /// The option's help text.
    pub help: String,
    /// The value used when the option is absent, or `null` when there is none.
    pub default: Option<String>,
    /// The accepted values, in order; empty when any value is accepted.
    pub possible_values: Vec<String>,
}

/// One entry of `themes.json`: a built-in colour theme and its swatch.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Theme {
    /// The identifier used in the configuration file and in page URLs.
    pub slug: String,
    /// The display name, shown as the theme's title.
    pub name: String,
    /// Whether this is the theme freminal starts with.
    pub default: bool,
    /// The default text colour, as `#rrggbb`.
    pub foreground: String,
    /// The default background colour, as `#rrggbb`.
    pub background: String,
    /// The cursor colour, as `#rrggbb`.
    pub cursor: String,
    /// The colour of the character under the cursor, as `#rrggbb`.
    pub cursor_text: String,
    /// The selection background, as `#rrggbb`.
    pub selection_bg: String,
    /// The selection text colour, as `#rrggbb`.
    pub selection_fg: String,
    /// The sixteen ANSI colours in palette order, each as `#rrggbb`.
    pub ansi: Vec<String>,
}

/// One entry of `keybindings.json`: an action and its default shortcuts.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Keybinding {
    /// The action's name as written in the configuration file.
    pub action: String,
    /// The action's name as the menus show it.
    pub label: String,
    /// Prose describing what the action does.
    pub description: String,
    /// The default shortcuts for the action; empty when it is unbound.
    pub defaults: Vec<KeyCombo>,
}

/// One shortcut, kept structured so the site can write it as `Ctrl+Shift+T`
/// or as `⌘⇧T` as the reader's platform prefers.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct KeyCombo {
    /// The key name, as written in the configuration file.
    pub key: String,
    /// Whether Ctrl must be held.
    pub ctrl: bool,
    /// Whether Shift must be held.
    pub shift: bool,
    /// Whether Alt must be held.
    pub alt: bool,
}

/// `changelog.json`: the changelog page and its feed.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Changelog {
    /// Every released version, newest first.
    pub released: Vec<ReleasedVersion>,
    /// The changes not yet in a release, shown as "Unreleased".
    pub unreleased: Vec<ChangelogEntry>,
}

/// One released version in the changelog.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ReleasedVersion {
    /// The version, shown as the heading and used in the page URL.
    pub version: String,
    /// The release date as `YYYY-MM-DD`.
    pub date: String,
    /// Markdown saying what the release is about, shown above the entries.
    pub highlights: String,
    /// The release's changes.
    pub entries: Vec<ChangelogEntry>,
}

/// One user-visible change in the changelog.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ChangelogEntry {
    /// The kind of change (`added`, `fixed`, ...); the site groups by it.
    pub kind: String,
    /// The part of freminal the change is about; the site groups by it.
    pub area: String,
    /// The one-sentence summary shown as the entry's line.
    pub summary: String,
    /// Markdown shown under the summary, or `null`.
    pub details: Option<String>,
    /// Markdown saying what to do about a breaking change, or `null`.
    pub migration: Option<String>,
    /// The platforms the change is limited to; empty means every platform.
    pub platforms: Vec<String>,
    /// Pull request numbers the site links to.
    pub prs: Vec<u64>,
    /// Issue numbers the site links to.
    pub issues: Vec<u64>,
    /// Security advisory ids the site links to.
    pub advisories: Vec<String>,
}

/// One entry of `assets.json`: a downloadable file of a release.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Asset {
    /// The file name, shown on the download page.
    pub name: String,
    /// The size in bytes, shown beside the link.
    pub size: u64,
    /// The SHA-256 of the file as lowercase hex, shown for verification.
    pub sha256: String,
    /// The URL the download button points at.
    pub url: String,
}

/// One entry of `vt/sequences.json`: an escape sequence, control code, mode or
/// SGR code, and how much of it freminal supports. Implementation notes are
/// not part of this type, so they cannot be published.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct VtSequence {
    /// The entry's identifier, such as `csi-cup`, used in its page URL.
    pub id: String,
    /// The kind of sequence (`csi`, `osc`, `dec-mode`, ...); the site groups
    /// the reference by it.
    pub family: String,
    /// The standard's short name, such as `CUP`, or `null`.
    pub mnemonic: Option<String>,
    /// The sequence's name, such as `Cursor Position`.
    pub name: String,
    /// How the sequence is written, such as `CSI Pl ; Pc H`.
    pub syntax: String,
    /// How much of it freminal supports: `done`, `partial`, `stub` or
    /// `missing`.
    pub status: String,
    /// One sentence saying what the sequence does.
    pub summary: String,
    /// Markdown for a reader who wants more than the summary, or `null`.
    pub description: Option<String>,
    /// A command that shows the sequence at work, or `null`.
    pub example: Option<String>,
    /// Slugs of the concept pages the entry links to.
    pub concepts: Vec<String>,
    /// Where the behaviour is defined, shown as links to the sources.
    pub references: Vec<VtReference>,
    /// What is missing from a sequence that is not fully supported, or `null`
    /// for one that is.
    pub gap: Option<VtGap>,
    /// The mode number, for the mode families, or `null`.
    pub number: Option<u32>,
    /// The code range an SGR entry covers, such as `30-37`, or `null`.
    pub codes: Option<String>,
}

/// One place in a source that defines an entry's behaviour.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct VtReference {
    /// The id of the source in `vt/sources.json`.
    pub source: String,
    /// A page of the source, for a manual with one page per function, or
    /// `null`.
    pub page: Option<String>,
    /// A section number, or `null`.
    pub section: Option<String>,
    /// An anchor on the source's web page, or `null`.
    pub anchor: Option<String>,
}

/// What is missing from a sequence freminal does not fully support.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct VtGap {
    /// How much the gap matters: `low`, `medium` or `not-planned`.
    pub importance: String,
    /// The release that is planned to close the gap, such as `v0.13.3`, or
    /// `null`.
    pub planned: Option<String>,
}

/// One entry of `vt/sources.json`: a document the reference cites.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct VtSource {
    /// The identifier entries cite the source by.
    pub id: String,
    /// The document's title, shown as the link text.
    pub title: String,
    /// How the source is authoritative: `specification`, `de-facto` or
    /// `freminal`.
    pub kind: String,
    /// Where to read the document.
    pub url: String,
}
