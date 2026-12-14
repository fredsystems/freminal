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
//! touches the disk.

mod schema;

use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
};

use clap::Subcommand;
use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};

use schema::{
    date_problem, entry_problems, internal_reference_problems, Fragment, Patterns, ReleasedVersion,
};

/// The directory of released versions, relative to the workspace root.
const VERSIONS_DIR: &str = "changelog";

/// The directory of unreleased fragments, relative to the workspace root.
const FRAGMENTS_DIR: &str = "changelog.d";

/// What `cargo xtask changelog` can do.
#[derive(Clone, Copy, Debug, Subcommand)]
pub enum ChangelogAction {
    /// Validate every file in `changelog/` and `changelog.d/`
    ///
    /// Prints each problem as `<path>: <message>` and exits non-zero when
    /// there is one. A missing directory counts as empty.
    Check,
}

/// Run one changelog action.
pub fn run(action: ChangelogAction) -> Result<()> {
    match action {
        ChangelogAction::Check => check(),
    }
}

/// A problem found in one file.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Problem {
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

/// `cargo xtask changelog check`.
fn check() -> Result<()> {
    let problems = check_repository(workspace_root()?)?;
    if problems.is_empty() {
        tracing::info!("changelog: no problems found");
        return Ok(());
    }
    for problem in &problems {
        println!("{problem}");
    }
    bail!("changelog: {} problem(s) found", problems.len())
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
    messages.extend(internal_reference_problems(
        "highlights",
        &released.highlights,
        patterns,
    ));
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
        let dir = tempfile::tempdir().unwrap();
        let (files, problems) = read_directory(dir.path(), VERSIONS_DIR).unwrap();
        assert_empty(&files);
        assert_empty(&problems);
        assert_empty(&check_repository(dir.path()).unwrap());
    }

    #[test]
    fn directories_are_read_sorted_and_non_files_are_reported() {
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
        let fragments = dir.path().join(FRAGMENTS_DIR);
        fs::create_dir_all(&fragments).unwrap();
        fs::write(fragments.join("a.toml"), [0xff, 0xfe, 0xfd]).unwrap();
        let (files, problems) = read_directory(dir.path(), FRAGMENTS_DIR).unwrap();
        assert_empty(&files);
        assert_eq!(problems.len(), 1);
    }

    #[test]
    fn a_repository_with_valid_files_passes_and_an_invalid_one_fails() {
        let dir = tempfile::tempdir().unwrap();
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

    #[test]
    fn the_repositorys_own_changelog_directories_pass() {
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
