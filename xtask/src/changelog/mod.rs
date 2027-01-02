// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask changelog`: tooling for the structured changelog.
//!
//! The changelog has two sources, both at the repository root:
//!
//! * `changelog/v<version>.toml` -- one file per released version;
//! * `changelog.d/<slug>.toml` -- one fragment per unreleased change.
//!
//! The data model and the rules for a single entry live in [`schema`]. This
//! module holds the rules that span a file or several files (file names,
//! version order) and the thin layer that reads the directories. Everything
//! that decides whether the data is valid is a pure function over file names
//! and text, so it is tested without a filesystem; only [`read_directory`]
//! and the functions that write or read `CHANGELOG.md` touch the disk.
//!
//! [`render`] turns the data into `CHANGELOG.md` and into the release notes
//! of one section of it. [`mod@release`] folds the fragments into a version file.
//! [`require`] is the pull-request gate that wants a fragment for a change to
//! the product.

mod release;
mod render;
mod require;
pub mod schema;

use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
};

use clap::Subcommand;
use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};

use crate::published_text::text_problems;
use release::{release, ReleaseRequest};
use render::{render_changelog, unreleased_notes, version_notes};
use require::require_fragment;
use schema::{
    date_problem, entry_problems, unfixed_advisory_problems, Fragment, Patterns, ReleasedVersion,
};

/// The directory of released versions, relative to the workspace root.
const VERSIONS_DIR: &str = "changelog";

/// The directory of unreleased fragments, relative to the workspace root.
const FRAGMENTS_DIR: &str = "changelog.d";

/// The generated changelog, relative to the workspace root.
const CHANGELOG_FILE: &str = "CHANGELOG.md";

/// The `notes` argument that selects the unreleased changes.
const UNRELEASED: &str = "unreleased";

/// What `cargo xtask changelog` can do.
#[derive(Clone, Debug, Subcommand)]
pub enum ChangelogAction {
    /// Validate every file in `changelog/` and `changelog.d/`
    ///
    /// Prints each problem as `<path>: <message>` and exits non-zero when
    /// there is one. A missing directory counts as empty. When the files are
    /// valid it also fails if `CHANGELOG.md` is missing or differs from what
    /// `render` would write.
    Check,

    /// Write `CHANGELOG.md` from `changelog/`
    ///
    /// Overwrites the file at the workspace root. It lists released versions
    /// only; the unreleased fragments are in `notes unreleased`. It is
    /// generated: edit the source files and run this again.
    Render,

    /// Print the release notes of one version, or of the unreleased changes
    ///
    /// Prints what `CHANGELOG.md` shows under that section's heading, without
    /// the heading. Fails when the version has no file in `changelog/`;
    /// `unreleased` with no fragments prints nothing and succeeds.
    Notes {
        /// The version, `0.13.1` or `v0.13.1`, or `unreleased`
        #[arg(value_name = "VERSION|unreleased")]
        version: String,
    },

    /// Fold the unreleased fragments into a new version
    ///
    /// Writes `changelog/v<VERSION>.toml` with one `[[entry]]` per fragment
    /// (ordered by kind, then file name), deletes the fragments and renders
    /// `CHANGELOG.md`. The file's `highlights` are written empty, so `check`
    /// fails until you write them. Refuses, changing nothing, when VERSION is
    /// not `SemVer` or not greater than every released version, when its file
    /// exists, when the date is not a real date, when there are no fragments,
    /// or when a fragment is invalid.
    Release {
        /// The new version, `0.13.2` or `v0.13.2`
        #[arg(value_name = "VERSION")]
        version: String,

        /// The release's publication date (UTC)
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: String,

        /// A plan version this release delivered; repeat for several
        ///
        /// Recorded as given, for a release whose plan versions differ from
        /// its own, such as `--roadmap v0.11.0 --roadmap v0.11.1`.
        #[arg(long, value_name = "PLAN_VERSION")]
        roadmap: Vec<String>,
    },

    /// Fail when the product changed and no fragment was added or edited
    ///
    /// Lists `git diff -z --name-status --no-renames <BASE>...HEAD`. Fails when a
    /// product path changed (a crate's `src/`, `res/`, `shell-integration/`,
    /// `config_example.toml` or a Nix module) and no `changelog.d/*.toml` file
    /// was added or edited. A fragment that was only deleted does not count.
    RequireFragment {
        /// The revision the branch is compared against, such as `origin/main`
        #[arg(long, value_name = "REV")]
        base: String,
    },
}

/// Run one changelog action.
pub fn run(action: ChangelogAction) -> Result<()> {
    match action {
        ChangelogAction::Check => check(),
        ChangelogAction::Render => write_changelog(workspace_root()?),
        ChangelogAction::Notes { version } => {
            let notes = notes(workspace_root()?, &version)?;
            if !notes.is_empty() {
                println!("{notes}");
            }
            Ok(())
        }
        ChangelogAction::Release {
            version,
            date,
            roadmap,
        } => release(
            workspace_root()?,
            &ReleaseRequest {
                version,
                date,
                roadmap,
            },
        ),
        ChangelogAction::RequireFragment { base } => require_fragment(workspace_root()?, &base),
    }
}

/// A problem found in one file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Problem {
    /// The file, relative to the workspace root.
    path: String,
    /// What is wrong with it.
    message: String,
}

impl Problem {
    fn new(path: &str, message: impl Into<String>) -> Self {
        Self {
            path: path.to_owned(),
            message: message.into(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

/// A file read from one of the changelog directories.
#[derive(Clone, Debug, Eq, PartialEq)]
struct SourceFile {
    /// The path relative to the workspace root, with `/` separators.
    path: String,
    /// The file name, without its directory.
    name: String,
    /// The contents.
    text: String,
}

/// What ordering the released versions needs to know about one version file.
#[derive(Clone, Debug, Eq, PartialEq)]
struct ReleaseKey {
    path: String,
    version: semver::Version,
    date: String,
}

/// The workspace root, found from this crate's manifest directory.
fn workspace_root() -> Result<&'static Path> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| eyre!("could not determine workspace root"))
}

/// `cargo xtask changelog check`, also run by `cargo xtask precommit`.
pub fn check() -> Result<()> {
    let problems = check_all(workspace_root()?)?;
    if problems.is_empty() {
        tracing::info!("changelog: no problems found");
        return Ok(());
    }
    for problem in &problems {
        println!("{problem}");
    }
    bail!("changelog: {} problem(s) found", problems.len())
}

/// The problems with the data and, only when the data has none, with the
/// committed `CHANGELOG.md`. A render of data that is not valid means nothing,
/// so the file is compared only once the data is clean.
pub fn check_all(root: &Path) -> Result<Vec<Problem>> {
    let mut problems = check_repository(root)?;
    if problems.is_empty() {
        let expected = render_repository(root)?;
        let committed = match fs::read_to_string(root.join(CHANGELOG_FILE)) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(error).wrap_err_with(|| format!("failed to read {CHANGELOG_FILE}"));
            }
        };
        problems.extend(committed_file_problem(committed.as_deref(), &expected));
    }
    Ok(problems)
}

/// Why the committed file (`None` when it does not exist) is not `expected`,
/// or `None` when it is.
fn committed_file_problem(committed: Option<&str>, expected: &str) -> Option<Problem> {
    match committed {
        Some(text) if text == expected => None,
        Some(_) => Some(Problem::new(
            CHANGELOG_FILE,
            "is out of date; run `cargo xtask changelog render` to regenerate it",
        )),
        None => Some(Problem::new(
            CHANGELOG_FILE,
            "is missing; run `cargo xtask changelog render` to generate it",
        )),
    }
}

/// The changelog data parsed from the directories under `root`.
pub struct Data {
    pub versions: Vec<ReleasedVersion>,
    pub fragments: Vec<Fragment>,
}

/// Read and parse both directories under `root`.
///
/// This does not apply the validation rules: data that parses can be rendered,
/// and `check` is what reports data that is wrong. An `Err` means a file could
/// not be read or does not parse, with every such file named.
pub fn load_data(root: &Path) -> Result<Data> {
    let (version_files, mut problems) = read_directory(root, VERSIONS_DIR)?;
    let (fragment_files, unreadable) = read_directory(root, FRAGMENTS_DIR)?;
    problems.extend(unreadable);

    let mut versions = Vec::new();
    for file in &version_files {
        match ReleasedVersion::parse(&file.text) {
            Ok(released) => versions.push(released),
            Err(error) => problems.push(Problem::new(&file.path, error.to_string())),
        }
    }
    let mut fragments = Vec::new();
    for file in &fragment_files {
        match Fragment::parse(&file.name, &file.text) {
            Ok(fragment) => fragments.push(fragment),
            Err(error) => problems.push(Problem::new(&file.path, error.to_string())),
        }
    }

    if !problems.is_empty() {
        bail!(
            "the changelog files cannot be read:\n{}",
            problems
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    Ok(Data {
        versions,
        fragments,
    })
}

/// The text `CHANGELOG.md` should have for the released versions under `root`.
/// The fragments are not part of it: they change with every pull request.
pub fn render_repository(root: &Path) -> Result<String> {
    let data = load_data(root)?;
    Ok(render_changelog(&data.versions))
}

/// Write `CHANGELOG.md` at `root`.
fn write_changelog(root: &Path) -> Result<()> {
    let text = render_repository(root)?;
    fs::write(root.join(CHANGELOG_FILE), text)
        .wrap_err_with(|| format!("failed to write {CHANGELOG_FILE}"))?;
    tracing::info!("changelog: wrote {CHANGELOG_FILE}");
    Ok(())
}

/// The body of the section `selector` names: a version, with or without a
/// leading `v`, or `unreleased`.
fn notes(root: &Path, selector: &str) -> Result<String> {
    let data = load_data(root)?;
    if selector == UNRELEASED {
        return Ok(unreleased_notes(&data.fragments));
    }
    let version = selector.strip_prefix('v').unwrap_or(selector);
    version_notes(&data.versions, version)
        .ok_or_else(|| eyre!("there is no file in {VERSIONS_DIR}/ for version {version}"))
}

/// Read both directories under `root` and validate everything in them.
///
/// An `Err` means the directories could not be read; a problem with the data
/// is a [`Problem`] in the returned list.
fn check_repository(root: &Path) -> Result<Vec<Problem>> {
    let patterns = Patterns::new().wrap_err("a changelog pattern does not compile")?;
    let (versions, mut problems) = read_directory(root, VERSIONS_DIR)?;
    let (fragments, unreadable) = read_directory(root, FRAGMENTS_DIR)?;
    problems.extend(unreadable);
    problems.extend(check_sources(&versions, &fragments, &patterns));
    Ok(problems)
}

/// Every file in the directory `dir` under `root`, sorted by name, plus a
/// [`Problem`] for each entry that is not a readable UTF-8 file. A directory
/// that does not exist is empty.
fn read_directory(root: &Path, dir: &str) -> Result<(Vec<SourceFile>, Vec<Problem>)> {
    let directory = root.join(dir);
    let listing = match fs::read_dir(&directory) {
        Ok(listing) => listing,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((Vec::new(), Vec::new()));
        }
        Err(error) => {
            return Err(error).wrap_err_with(|| format!("failed to read {}", directory.display()));
        }
    };

    let mut paths: Vec<PathBuf> = Vec::new();
    for item in listing {
        paths.push(
            item.wrap_err_with(|| format!("failed to list {}", directory.display()))?
                .path(),
        );
    }
    paths.sort();

    let mut files = Vec::new();
    let mut problems = Vec::new();
    for path in paths {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            problems.push(Problem::new(
                &format!(
                    "{dir}/{}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ),
                "file name is not valid UTF-8",
            ));
            continue;
        };
        let relative = format!("{dir}/{name}");
        if !path.is_file() {
            problems.push(Problem::new(&relative, "is not a regular file"));
            continue;
        }
        match fs::read_to_string(&path) {
            Ok(text) => files.push(SourceFile {
                path: relative,
                name: name.to_owned(),
                text,
            }),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                problems.push(Problem::new(&relative, "is not valid UTF-8"));
            }
            Err(error) => {
                return Err(error).wrap_err_with(|| format!("failed to read {}", path.display()));
            }
        }
    }
    Ok((files, problems))
}

/// Validate the version files, the fragments and the order of the versions.
fn check_sources(
    versions: &[SourceFile],
    fragments: &[SourceFile],
    patterns: &Patterns,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    let mut keys = Vec::new();
    for file in versions {
        let (found, key) = check_version_file(file, patterns);
        problems.extend(found);
        keys.extend(key);
    }
    for file in fragments {
        problems.extend(check_fragment_file(file, patterns));
    }
    problems.extend(check_release_order(&keys));
    problems
}

/// Validate one fragment file.
fn check_fragment_file(file: &SourceFile, patterns: &Patterns) -> Vec<Problem> {
    let mut problems = Vec::new();
    if !patterns.is_fragment_file_name(&file.name) {
        problems.push(Problem::new(
            &file.path,
            format!(
                "file name must match {}",
                schema::FRAGMENT_FILE_NAME_PATTERN
            ),
        ));
    }
    match Fragment::parse(&file.name, &file.text) {
        Ok(fragment) => problems.extend(
            entry_problems(&fragment.entry, patterns)
                .into_iter()
                .map(|message| Problem::new(&file.path, message)),
        ),
        Err(error) => problems.push(Problem::new(&file.path, error.to_string())),
    }
    problems
}

/// Validate one version file, and return what ordering needs from it when its
/// version is valid `SemVer`.
fn check_version_file(
    file: &SourceFile,
    patterns: &Patterns,
) -> (Vec<Problem>, Option<ReleaseKey>) {
    let released = match ReleasedVersion::parse(&file.text) {
        Ok(released) => released,
        Err(error) => return (vec![Problem::new(&file.path, error.to_string())], None),
    };

    let mut messages = Vec::new();
    let key = match semver::Version::parse(&released.version) {
        Ok(version) => Some(ReleaseKey {
            path: file.path.clone(),
            version,
            date: released.date.clone(),
        }),
        Err(error) => {
            messages.push(format!(
                "version {:?} is not valid SemVer: {error}",
                released.version
            ));
            None
        }
    };
    let expected_name = format!("v{}.toml", released.version);
    if file.name != expected_name {
        messages.push(format!(
            "file name must be {expected_name} to match `version`"
        ));
    }
    messages.extend(date_problem(&released.date));
    if released.highlights.trim().is_empty() {
        messages.push("`highlights` is empty".to_owned());
    }
    messages.extend(text_problems(
        "highlights",
        &released.highlights,
        patterns.published(),
    ));
    messages.extend(unfixed_advisory_problems(&released, patterns));
    if released.entry.is_empty() {
        messages.push("has no `[[entry]]` tables; a version needs at least one".to_owned());
    }
    for (index, entry) in released.entry.iter().enumerate() {
        messages.extend(
            entry_problems(entry, patterns)
                .into_iter()
                .map(|message| format!("entry {}: {message}", index + 1)),
        );
    }

    let problems = messages
        .into_iter()
        .map(|message| Problem::new(&file.path, message))
        .collect();
    (problems, key)
}

/// The rules between version files: no version twice, and dates that do not go
/// backwards when the versions are sorted.
fn check_release_order(keys: &[ReleaseKey]) -> Vec<Problem> {
    let mut sorted: Vec<&ReleaseKey> = keys.iter().collect();
    sorted.sort_by(|a, b| a.version.cmp(&b.version).then_with(|| a.path.cmp(&b.path)));

    let mut problems = Vec::new();
    let mut previous: Option<&ReleaseKey> = None;
    for key in sorted {
        if let Some(earlier) = previous {
            if earlier.version == key.version {
                problems.push(Problem::new(
                    &key.path,
                    format!(
                        "version {} is already declared by {}",
                        key.version, earlier.path
                    ),
                ));
            } else if date_problem(&key.date).is_none()
                && date_problem(&earlier.date).is_none()
                && key.date < earlier.date
            {
                problems.push(Problem::new(
                    &key.path,
                    format!(
                        "date {} is earlier than {}, the date of the previous version {}",
                        key.date, earlier.date, earlier.version
                    ),
                ));
            }
        }
        previous = Some(key);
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

    const ENTRY: &str =
        "[[entry]]\nkind = \"added\"\narea = \"cli\"\nsummary = \"Adds a thing.\"\n";

    fn version_text(version: &str, date: &str) -> String {
        format!("version = \"{version}\"\ndate = \"{date}\"\nhighlights = \"A release.\"\n{ENTRY}")
    }

    fn version_file(name: &str, text: &str) -> SourceFile {
        SourceFile {
            path: format!("{VERSIONS_DIR}/{name}"),
            name: name.to_owned(),
            text: text.to_owned(),
        }
    }

    fn fragment_file(name: &str, text: &str) -> SourceFile {
        SourceFile {
            path: format!("{FRAGMENTS_DIR}/{name}"),
            name: name.to_owned(),
            text: text.to_owned(),
        }
    }

    const FRAGMENT: &str = "kind = \"fixed\"\narea = \"terminal\"\nsummary = \"Fixes a thing.\"\n";

    fn version_problems(name: &str, text: &str) -> Vec<String> {
        check_version_file(&version_file(name, text), &patterns())
            .0
            .into_iter()
            .map(|problem| problem.message)
            .collect()
    }

    #[test]
    fn a_valid_version_file_passes() {
        assert_empty(&version_problems(
            "v0.1.0.toml",
            &version_text("0.1.0", "2026-03-17"),
        ));
    }

    #[test]
    fn a_version_file_name_must_match_its_version() {
        let text = version_text("0.1.0", "2026-03-17");
        assert_empty(&version_problems("v0.1.0.toml", &text));
        for wrong in ["v0.1.1.toml", "0.1.0.toml", "v0.1.0.txt", "release.toml"] {
            assert_eq!(version_problems(wrong, &text).len(), 1, "{wrong}");
        }
    }

    #[test]
    fn a_version_must_be_semver() {
        assert_empty(&version_problems(
            "v1.0.0-beta.1.toml",
            &version_text("1.0.0-beta.1", "2026-01-01"),
        ));
        let problems = version_problems("v1.0.toml", &version_text("1.0", "2026-01-01"));
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("SemVer"));
        assert_eq!(
            version_problems("vv1.0.0.toml", &version_text("v1.0.0", "2026-01-01")).len(),
            1
        );
    }

    #[test]
    fn a_version_file_date_must_be_a_real_date() {
        assert_empty(&version_problems(
            "v1.0.0.toml",
            &version_text("1.0.0", "2024-02-29"),
        ));
        assert_eq!(
            version_problems("v1.0.0.toml", &version_text("1.0.0", "2026-02-29")).len(),
            1
        );
        assert_eq!(
            version_problems("v1.0.0.toml", &version_text("1.0.0", "12/14/2026")).len(),
            1
        );
    }

    #[test]
    fn highlights_must_not_be_empty() {
        let text =
            format!("version = \"1.0.0\"\ndate = \"2026-01-01\"\nhighlights = \"\"\n{ENTRY}");
        let problems = version_problems("v1.0.0.toml", &text);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("highlights"));
    }

    #[test]
    fn highlights_must_not_hold_internal_references() {
        let text = format!(
            "version = \"1.0.0\"\ndate = \"2026-01-01\"\nhighlights = \"Delivers Task 12.\"\n{ENTRY}"
        );
        let problems = version_problems("v1.0.0.toml", &text);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("highlights"));
    }

    #[test]
    fn highlights_must_not_hold_html_tags() {
        let text = format!(
            "version = \"1.0.0\"\ndate = \"2026-01-01\"\nhighlights = \"Adds <b>bold</b>.\"\n{ENTRY}"
        );
        let problems = version_problems("v1.0.0.toml", &text);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("highlights"));
        assert!(problems[0].contains("backticks"));
    }

    /// A version file whose `unfixed_advisories` is `list`, and whose one
    /// entry fixes `GHSA-cfgh-jmpq-rvwx`.
    fn version_with_unfixed(list: &str) -> String {
        format!(
            "version = \"1.0.0\"\ndate = \"2026-01-01\"\nhighlights = \"H.\"\n\
             unfixed_advisories = [{list}]\n{ENTRY}advisories = [\"GHSA-cfgh-jmpq-rvwx\"]\n"
        )
    }

    fn unfixed_problems(list: &str) -> Vec<String> {
        version_problems("v1.0.0.toml", &version_with_unfixed(list))
    }

    const UNFIXED: &str = "{ id = \"GHSA-8f32-mj37-fw6v\", reason = \"Still open.\" }";

    #[test]
    fn a_listed_unfixed_advisory_with_a_reason_passes() {
        assert_empty(&unfixed_problems(UNFIXED));
        assert_empty(&unfixed_problems(""));
    }

    #[test]
    fn each_rule_for_an_unfixed_advisory_names_the_id() {
        for (list, id, expected) in [
            (
                "{ id = \"CVE-2026-1\", reason = \"Open.\" }".to_owned(),
                "CVE-2026-1",
                "is not a GHSA id",
            ),
            (
                "{ id = \"GHSA-8f32-mj37-fw6v\", reason = \" \" }".to_owned(),
                "GHSA-8f32-mj37-fw6v",
                "is blank",
            ),
            (
                "{ id = \"GHSA-8f32-mj37-fw6v\", reason = \"See Task 12.\" }".to_owned(),
                "GHSA-8f32-mj37-fw6v",
                "internal planning document",
            ),
            (
                "{ id = \"GHSA-8f32-mj37-fw6v\", reason = \"Only <b>bold</b>.\" }".to_owned(),
                "GHSA-8f32-mj37-fw6v",
                "backticks",
            ),
            (
                format!("{UNFIXED}, {UNFIXED}"),
                "GHSA-8f32-mj37-fw6v",
                "more than once",
            ),
            (
                "{ id = \"GHSA-cfgh-jmpq-rvwx\", reason = \"Open.\" }".to_owned(),
                "GHSA-cfgh-jmpq-rvwx",
                "also in the `advisories`",
            ),
        ] {
            let problems = unfixed_problems(&list);
            assert_eq!(problems.len(), 1, "{list}: {problems:?}");
            assert!(problems[0].contains(id), "{problems:?}");
            assert!(problems[0].contains(expected), "{problems:?}");
        }
    }

    #[test]
    fn an_unfixed_advisory_needs_exactly_an_id_and_a_reason() {
        for list in [
            "{ id = \"GHSA-8f32-mj37-fw6v\" }",
            "{ reason = \"Open.\" }",
            "{ id = \"GHSA-8f32-mj37-fw6v\", reason = \"Open.\", note = \"x\" }",
        ] {
            assert_eq!(unfixed_problems(list).len(), 1, "{list}");
        }
    }

    #[test]
    fn a_version_needs_at_least_one_entry() {
        let text = "version = \"1.0.0\"\ndate = \"2026-01-01\"\nhighlights = \"H.\"\n";
        let problems = version_problems("v1.0.0.toml", text);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("at least one"));
    }

    #[test]
    fn entries_in_a_version_file_are_validated_and_numbered() {
        let text = format!(
            "{}[[entry]]\nkind = \"fixed\"\narea = \"cli\"\nsummary = \"No stop\"\n",
            version_text("1.0.0", "2026-01-01")
        );
        let problems = version_problems("v1.0.0.toml", &text);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].starts_with("entry 2:"), "{problems:?}");
    }

    #[test]
    fn a_version_file_with_an_unknown_key_or_missing_key_is_a_problem() {
        let extra = format!("{}colour = \"red\"\n", version_text("1.0.0", "2026-01-01"));
        // The unknown top-level key lands inside the last `[[entry]]` table.
        assert_eq!(version_problems("v1.0.0.toml", &extra).len(), 1);
        let missing = format!("version = \"1.0.0\"\nhighlights = \"H.\"\n{ENTRY}");
        assert_eq!(version_problems("v1.0.0.toml", &missing).len(), 1);
    }

    #[test]
    fn a_broken_version_file_reports_the_parse_error() {
        assert_eq!(
            version_problems("v1.0.0.toml", "not toml at all =").len(),
            1
        );
    }

    #[test]
    fn a_valid_fragment_passes() {
        assert_empty(&check_fragment_file(
            &fragment_file("fix-thing.toml", FRAGMENT),
            &patterns(),
        ));
    }

    #[test]
    fn a_fragment_with_a_bad_file_name_fails() {
        for bad in [
            "Fix.toml",
            "-fix.toml",
            "fix_thing.toml",
            "fix.txt",
            "fix.toml.orig",
        ] {
            let problems = check_fragment_file(&fragment_file(bad, FRAGMENT), &patterns());
            assert_eq!(problems.len(), 1, "{bad}");
            assert!(problems[0].message.contains("file name"), "{bad}");
        }
    }

    #[test]
    fn a_fragment_with_a_bad_entry_fails_with_its_path() {
        let problems = check_fragment_file(
            &fragment_file(
                "fix.toml",
                "kind = \"fixed\"\narea = \"terminal\"\nsummary = \"No stop\"\n",
            ),
            &patterns(),
        );
        assert_eq!(problems.len(), 1);
        assert_eq!(
            problems[0].to_string(),
            "changelog.d/fix.toml: `summary` must end with a full stop"
        );
    }

    #[test]
    fn a_fragment_with_unknown_keys_or_a_table_array_fails() {
        let unknown = format!("{FRAGMENT}colour = \"red\"\n");
        assert_eq!(
            check_fragment_file(&fragment_file("fix.toml", &unknown), &patterns()).len(),
            1
        );
        assert_eq!(
            check_fragment_file(&fragment_file("fix.toml", ENTRY), &patterns()).len(),
            1
        );
    }

    #[test]
    fn a_security_entry_without_an_advisory_or_a_reason_is_reported_in_either_file() {
        let security = "kind = \"security\"\narea = \"terminal\"\nsummary = \"Fixes it.\"\n";
        let fragments = [fragment_file("flaw.toml", security)];
        let problems = check_sources(&[], &fragments, &patterns());
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].path, "changelog.d/flaw.toml");
        assert!(problems[0].message.contains("`no_advisory`"));

        let text = format!(
            "{}[[entry]]\n{security}",
            version_text("1.0.0", "2026-01-01")
        );
        let problems = check_sources(&[version_file("v1.0.0.toml", &text)], &[], &patterns());
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].path, "changelog/v1.0.0.toml");
        assert!(problems[0].message.starts_with("entry 2:"), "{problems:?}");
        assert!(problems[0].message.contains("`no_advisory`"));
    }

    #[test]
    fn distinct_versions_pass_ordering() {
        let sources = [
            version_file("v0.1.0.toml", &version_text("0.1.0", "2026-03-17")),
            version_file("v0.1.1.toml", &version_text("0.1.1", "2026-03-18")),
        ];
        assert_empty(&check_sources(&sources, &[], &patterns()));
    }

    #[test]
    fn a_duplicate_version_is_a_problem() {
        let sources = [
            version_file("v0.1.0.toml", &version_text("0.1.0", "2026-03-17")),
            version_file("copy.toml", &version_text("0.1.0", "2026-03-17")),
        ];
        let problems = check_sources(&sources, &[], &patterns());
        assert!(
            problems
                .iter()
                .any(|problem| problem.message.contains("already declared")),
            "{problems:?}"
        );
    }

    #[test]
    fn dates_must_not_go_backwards_when_versions_are_sorted() {
        let sources = [
            version_file("v0.2.0.toml", &version_text("0.2.0", "2026-03-01")),
            version_file("v0.1.0.toml", &version_text("0.1.0", "2026-03-17")),
        ];
        let problems = check_sources(&sources, &[], &patterns());
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].path, "changelog/v0.2.0.toml");
        assert!(problems[0].message.contains("earlier"));
    }

    #[test]
    fn equal_dates_on_different_versions_are_allowed() {
        let sources = [
            version_file("v0.1.0.toml", &version_text("0.1.0", "2026-03-17")),
            version_file("v0.1.1.toml", &version_text("0.1.1", "2026-03-17")),
        ];
        assert_empty(&check_sources(&sources, &[], &patterns()));
    }

    #[test]
    fn versions_sort_by_semver_not_by_text() {
        // 0.10.0 sorts after 0.9.0 numerically, though not as text.
        let sources = [
            version_file("v0.9.0.toml", &version_text("0.9.0", "2026-03-01")),
            version_file("v0.10.0.toml", &version_text("0.10.0", "2026-04-01")),
        ];
        assert_empty(&check_sources(&sources, &[], &patterns()));
    }

    #[test]
    fn every_problem_is_collected_not_just_the_first() {
        let sources = [version_file(
            "wrong.toml",
            &version_text("0.1.0", "2026-02-30"),
        )];
        let fragments = [
            fragment_file("Bad.toml", FRAGMENT),
            fragment_file("ok.toml", "kind = \"fixed\"\n"),
        ];
        let problems = check_sources(&sources, &fragments, &patterns());
        assert_eq!(problems.len(), 4, "{problems:?}");
    }

    #[test]
    fn a_problem_prints_as_path_then_message() {
        assert_eq!(
            Problem::new("changelog.d/a.toml", "broken").to_string(),
            "changelog.d/a.toml: broken"
        );
    }

    #[test]
    fn a_missing_directory_is_empty_not_an_error() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let (files, problems) = read_directory(dir.path(), VERSIONS_DIR).unwrap();
        assert_empty(&files);
        assert_empty(&problems);
        assert_empty(&check_repository(dir.path()).unwrap());
    }

    #[test]
    fn directories_are_read_sorted_and_non_files_are_reported() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let fragments = dir.path().join(FRAGMENTS_DIR);
        fs::create_dir_all(fragments.join("nested")).unwrap();
        fs::write(fragments.join("b.toml"), FRAGMENT).unwrap();
        fs::write(fragments.join("a.toml"), FRAGMENT).unwrap();
        let (files, problems) = read_directory(dir.path(), FRAGMENTS_DIR).unwrap();
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["changelog.d/a.toml", "changelog.d/b.toml"]);
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].path, "changelog.d/nested");
    }

    #[test]
    fn a_non_utf8_file_is_reported() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let fragments = dir.path().join(FRAGMENTS_DIR);
        fs::create_dir_all(&fragments).unwrap();
        fs::write(fragments.join("a.toml"), [0xff, 0xfe, 0xfd]).unwrap();
        let (files, problems) = read_directory(dir.path(), FRAGMENTS_DIR).unwrap();
        assert_empty(&files);
        assert_eq!(problems.len(), 1);
    }

    #[test]
    fn a_repository_with_valid_files_passes_and_an_invalid_one_fails() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(VERSIONS_DIR)).unwrap();
        fs::create_dir_all(dir.path().join(FRAGMENTS_DIR)).unwrap();
        fs::write(
            dir.path().join(VERSIONS_DIR).join("v0.1.0.toml"),
            version_text("0.1.0", "2026-03-17"),
        )
        .unwrap();
        fs::write(dir.path().join(FRAGMENTS_DIR).join("fix.toml"), FRAGMENT).unwrap();
        assert_empty(&check_repository(dir.path()).unwrap());

        fs::write(
            dir.path().join(FRAGMENTS_DIR).join("Fix Two.toml"),
            FRAGMENT,
        )
        .unwrap();
        assert_eq!(check_repository(dir.path()).unwrap().len(), 1);
    }

    /// A repository laid out like the real one, with every kind of entry.
    fn fixture_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/changelog/fixtures/repo")
    }

    /// Copy the fixture repository, without its `CHANGELOG.md`, into `target`.
    fn copy_fixture_sources(target: &Path) {
        for dir in [VERSIONS_DIR, FRAGMENTS_DIR] {
            fs::create_dir_all(target.join(dir)).unwrap();
            for item in fs::read_dir(fixture_root().join(dir)).unwrap() {
                let path = item.unwrap().path();
                fs::copy(&path, target.join(dir).join(path.file_name().unwrap())).unwrap();
            }
        }
    }

    const FIXTURE_GOLDEN: &str = include_str!("fixtures/repo/CHANGELOG.md");
    const FIXTURE_NOTES_0_2_0: &str = include_str!("fixtures/repo/notes-0.2.0.txt");
    const FIXTURE_NOTES_UNRELEASED: &str = include_str!("fixtures/repo/notes-unreleased.txt");
    const EMPTY_GOLDEN: &str = include_str!("fixtures/empty/CHANGELOG.md");

    #[test]
    fn the_fixture_data_is_valid() {
        assert_empty(&check_repository(&fixture_root()).unwrap());
    }

    #[test]
    fn the_fixture_renders_to_the_golden_file() {
        assert_eq!(render_repository(&fixture_root()).unwrap(), FIXTURE_GOLDEN);
    }

    #[test]
    fn an_empty_repository_renders_the_header_and_notice_only() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        assert_eq!(render_repository(dir.path()).unwrap(), EMPTY_GOLDEN);
    }

    #[test]
    fn notes_print_one_version_with_or_without_the_v() {
        for selector in ["0.2.0", "v0.2.0"] {
            assert_eq!(
                format!("{}\n", notes(&fixture_root(), selector).unwrap()),
                FIXTURE_NOTES_0_2_0,
                "{selector}"
            );
        }
        assert!(notes(&fixture_root(), "0.1.0")
            .unwrap()
            .starts_with("The first release"));
    }

    #[test]
    fn notes_print_the_unreleased_changes() {
        assert_eq!(
            format!("{}\n", notes(&fixture_root(), UNRELEASED).unwrap()),
            FIXTURE_NOTES_UNRELEASED
        );
    }

    #[test]
    fn notes_are_the_body_of_their_section_in_the_golden_file() {
        let body = notes(&fixture_root(), "0.2.0").unwrap();
        assert!(FIXTURE_GOLDEN.contains(&format!("## 0.2.0 — 2026-04-01\n\n{body}\n\n## 0.1.0")));
    }

    #[test]
    fn the_committed_file_has_no_unreleased_section_though_fragments_exist() {
        assert!(!FIXTURE_GOLDEN.contains("Unreleased"));
        assert_ne!(notes(&fixture_root(), UNRELEASED).unwrap(), "");
    }

    #[test]
    fn notes_for_a_version_without_a_file_fail() {
        let error = notes(&fixture_root(), "9.9.9").unwrap_err().to_string();
        assert!(error.contains("9.9.9"), "{error}");
        assert!(notes(&fixture_root(), "v9.9.9").is_err());
    }

    #[test]
    fn notes_for_unreleased_without_fragments_are_empty() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        copy_fixture_sources(dir.path());
        fs::remove_dir_all(dir.path().join(FRAGMENTS_DIR)).unwrap();
        assert_eq!(notes(dir.path(), UNRELEASED).unwrap(), "");
        assert!(notes(dir.path(), "0.2.0").is_ok());
    }

    #[test]
    fn notes_refuse_files_that_do_not_parse() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        copy_fixture_sources(dir.path());
        fs::write(dir.path().join(FRAGMENTS_DIR).join("broken.toml"), "kind =").unwrap();
        let error = notes(dir.path(), "0.2.0").unwrap_err().to_string();
        assert!(error.contains("changelog.d/broken.toml"), "{error}");
    }

    #[test]
    fn render_writes_the_changelog_at_the_root() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        copy_fixture_sources(dir.path());
        write_changelog(dir.path()).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(CHANGELOG_FILE)).unwrap(),
            FIXTURE_GOLDEN
        );
    }

    #[test]
    fn check_passes_when_the_committed_changelog_is_fresh() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        copy_fixture_sources(dir.path());
        write_changelog(dir.path()).unwrap();
        assert_empty(&check_all(dir.path()).unwrap());
    }

    #[test]
    fn check_reports_a_stale_changelog() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        copy_fixture_sources(dir.path());
        write_changelog(dir.path()).unwrap();
        fs::write(
            dir.path().join(VERSIONS_DIR).join("v0.3.0.toml"),
            version_text("0.3.0", "2026-05-01"),
        )
        .unwrap();
        let problems = check_all(dir.path()).unwrap();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].path, CHANGELOG_FILE);
        assert!(problems[0].message.contains("out of date"));
        assert!(problems[0].message.contains("cargo xtask changelog render"));

        write_changelog(dir.path()).unwrap();
        assert_empty(&check_all(dir.path()).unwrap());
    }

    #[test]
    fn a_new_fragment_does_not_make_the_committed_changelog_stale() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        copy_fixture_sources(dir.path());
        write_changelog(dir.path()).unwrap();
        fs::write(
            dir.path().join(FRAGMENTS_DIR).join("d-new.toml"),
            "kind = \"added\"\narea = \"cli\"\nsummary = \"Adds a flag.\"\n",
        )
        .unwrap();
        assert_empty(&check_all(dir.path()).unwrap());
    }

    #[test]
    fn check_reports_a_changelog_that_was_edited_by_hand() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        copy_fixture_sources(dir.path());
        fs::write(
            dir.path().join(CHANGELOG_FILE),
            format!("{FIXTURE_GOLDEN}extra\n"),
        )
        .unwrap();
        let problems = check_all(dir.path()).unwrap();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].message.contains("out of date"));
    }

    #[test]
    fn check_reports_a_missing_changelog() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let problems = check_all(dir.path()).unwrap();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].path, CHANGELOG_FILE);
        assert!(problems[0].message.contains("missing"));
        assert!(problems[0].message.contains("cargo xtask changelog render"));
    }

    #[test]
    fn check_reports_data_problems_and_not_the_changelog_file() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        copy_fixture_sources(dir.path());
        fs::write(
            dir.path().join(FRAGMENTS_DIR).join("bad.toml"),
            "kind = \"added\"\narea = \"cli\"\nsummary = \"No stop\"\n",
        )
        .unwrap();
        let problems = check_all(dir.path()).unwrap();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].path, "changelog.d/bad.toml");
    }

    #[test]
    fn a_committed_file_matches_only_the_exact_render() {
        assert_eq!(committed_file_problem(Some("a\n"), "a\n"), None);
        assert!(committed_file_problem(Some("a\n"), "b\n").is_some());
        assert!(committed_file_problem(None, "a\n").is_some());
    }

    #[test]
    fn the_changelog_directories_in_this_repository_pass() {
        let problems = check_repository(workspace_root().unwrap()).unwrap();
        assert!(
            problems.is_empty(),
            "{}",
            problems
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}
