// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `changelog.json`: every released version and the unreleased changes.
//!
//! Read with the loader behind `cargo xtask changelog`, so the site shows
//! exactly what `CHANGELOG.md` is rendered from. Each entry is copied field by
//! field into the output types: a field added to the changelog schema is not
//! published until it is added here on purpose.

use std::{cmp::Reverse, path::Path};

use color_eyre::{
    eyre::{bail, Context},
    Result,
};

use super::output;
use crate::changelog::{
    check_all, load_data,
    schema::{Entry, Fragment, ReleasedVersion},
};

/// The changelog under `root`: released versions newest first, then the
/// fragments, which are the unreleased changes, in file-name order.
///
/// # Errors
///
/// Fails, naming every problem, when the changelog does not pass `cargo xtask
/// changelog check`: the site never publishes what the repository rejects.
pub(super) fn changelog(root: &Path) -> Result<output::Changelog> {
    let problems = check_all(root).wrap_err("failed to check the changelog")?;
    if !problems.is_empty() {
        bail!(
            "the changelog does not pass `cargo xtask changelog check`; \
             fix it before building site-data:\n{}",
            problems
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    let data = load_data(root).wrap_err("failed to read the changelog for site-data")?;
    Ok(output::Changelog {
        released: newest_first(&data.versions)
            .into_iter()
            .map(released)
            .collect(),
        unreleased: by_file_name(&data.fragments)
            .into_iter()
            .map(|fragment| entry(&fragment.entry))
            .collect(),
    })
}

/// Versions with the newest first by `SemVer`, as in `CHANGELOG.md`. A version
/// that is not valid `SemVer`, which `changelog check` rejects, sorts last.
fn newest_first(versions: &[ReleasedVersion]) -> Vec<&ReleasedVersion> {
    let mut sorted: Vec<&ReleasedVersion> = versions.iter().collect();
    sorted.sort_by_cached_key(|version| {
        Reverse((
            semver::Version::parse(&version.version).ok(),
            version.version.clone(),
        ))
    });
    sorted
}

/// The fragments in file-name order.
fn by_file_name(fragments: &[Fragment]) -> Vec<&Fragment> {
    let mut sorted: Vec<&Fragment> = fragments.iter().collect();
    sorted.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    sorted
}

/// One released version as its published shape.
fn released(version: &ReleasedVersion) -> output::ReleasedVersion {
    output::ReleasedVersion {
        version: version.version.clone(),
        date: version.date.clone(),
        highlights: version.highlights.clone(),
        entries: version.entry.iter().map(entry).collect(),
    }
}

/// One entry as its published shape. Kinds, areas and platforms are written as
/// they are spelt in the changelog files.
fn entry(entry: &Entry) -> output::ChangelogEntry {
    output::ChangelogEntry {
        kind: entry.kind.slug().to_owned(),
        area: entry.area.slug().to_owned(),
        summary: entry.summary.clone(),
        details: entry.details.clone(),
        migration: entry.migration.clone(),
        platforms: entry
            .platforms
            .iter()
            .map(|platform| platform.slug().to_owned())
            .collect(),
        prs: entry.prs.clone(),
        issues: entry.issues.clone(),
        advisories: entry.advisories.clone(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::changelog::render_repository;

    /// The changelog fixture the `changelog` command's own tests use: two
    /// released versions (0.1.0, 0.2.0) and three fragments.
    fn fixture_root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/changelog/fixtures/repo")
    }

    /// A root holding the given version files and fragments.
    fn root_with(versions: &[(&str, &str)], fragments: &[(&str, &str)]) -> tempfile::TempDir {
        let root = freminal_common::test_temp::tempdir().unwrap();
        fs::create_dir(root.path().join("changelog")).unwrap();
        fs::create_dir(root.path().join("changelog.d")).unwrap();
        for (name, text) in versions {
            fs::write(root.path().join("changelog").join(name), text).unwrap();
        }
        for (name, text) in fragments {
            fs::write(root.path().join("changelog.d").join(name), text).unwrap();
        }
        // The committed `CHANGELOG.md` must match the data for the export's
        // `changelog check` to pass. Data that does not render is left without
        // one: those tests expect to fail earlier.
        if let Ok(rendered) = render_repository(root.path()) {
            fs::write(root.path().join("CHANGELOG.md"), rendered).unwrap();
        }
        root
    }

    fn version_file(version: &str) -> String {
        format!(
            "version = \"{version}\"\ndate = \"2026-01-01\"\nhighlights = \"About {version}.\"\n\
             [[entry]]\nkind = \"fixed\"\narea = \"terminal\"\nsummary = \"Fixed in {version}.\"\n"
        )
    }

    #[test]
    fn the_newest_released_version_is_first() {
        let changelog = changelog(&fixture_root()).unwrap();

        let versions: Vec<&str> = changelog
            .released
            .iter()
            .map(|version| version.version.as_str())
            .collect();
        assert_eq!(versions, ["0.2.0", "0.1.0"]);
    }

    #[test]
    fn versions_are_ordered_by_semver_not_by_text() {
        let root = root_with(
            &[
                ("v0.9.0.toml", &version_file("0.9.0")),
                ("v0.10.0.toml", &version_file("0.10.0")),
                ("v0.10.0-beta.1.toml", &version_file("0.10.0-beta.1")),
            ],
            &[],
        );

        let changelog = changelog(root.path()).unwrap();

        let versions: Vec<&str> = changelog
            .released
            .iter()
            .map(|version| version.version.as_str())
            .collect();
        assert_eq!(versions, ["0.10.0", "0.10.0-beta.1", "0.9.0"]);
    }

    #[test]
    fn the_real_changelog_starts_with_its_highest_version() {
        let root = super::super::workspace_root().unwrap();

        let changelog = changelog(root).unwrap();

        let highest = changelog
            .released
            .iter()
            .filter_map(|version| semver::Version::parse(&version.version).ok())
            .max()
            .unwrap();
        assert_eq!(changelog.released[0].version, highest.to_string());
        assert!(changelog.released.len() > 1);
    }

    #[test]
    fn a_released_entry_is_mapped_field_by_field() {
        let changelog = changelog(&fixture_root()).unwrap();

        let v0_2_0 = &changelog.released[0];
        assert_eq!(v0_2_0.date, "2026-04-01");
        assert!(v0_2_0
            .highlights
            .starts_with("The second release is about pictures"));
        let images = &v0_2_0.entries[0];
        assert_eq!(images.kind, "added");
        assert_eq!(images.area, "graphics");
        assert_eq!(images.summary, "Inline images scale to the cell grid.");
        assert!(images.details.as_deref().unwrap().contains("aspect ratio"));
        assert_eq!(images.migration, None);
        assert_eq!(images.platforms.len(), 0);
        assert_eq!(images.prs, [10, 11]);
        assert_eq!(images.issues, [4]);
        assert_eq!(images.advisories.len(), 0);
        let option_as_alt = &v0_2_0.entries[1];
        assert_eq!(option_as_alt.platforms, ["macos"]);
        assert_eq!(option_as_alt.details, None);
    }

    #[test]
    fn a_fragment_appears_under_unreleased_in_file_name_order() {
        let changelog = changelog(&fixture_root()).unwrap();

        let areas: Vec<&str> = changelog
            .unreleased
            .iter()
            .map(|entry| entry.area.as_str())
            .collect();
        // a-graphics, b-reverse-wrap, c-breaking.
        assert_eq!(areas, ["graphics", "terminal", "ui"]);
        let breaking = &changelog.unreleased[2];
        assert_eq!(breaking.kind, "changed");
        assert!(breaking
            .migration
            .as_deref()
            .unwrap()
            .contains("tab_bar_position"));
        assert_eq!(breaking.prs, [626]);
    }

    #[test]
    fn multi_word_areas_and_all_platforms_use_their_file_spelling() {
        let fragment = "kind = \"fixed\"\narea = \"tabs-and-panes\"\nsummary = \"A.\"\n\
                        platforms = [\"linux\", \"macos\", \"windows\"]\n\
                        advisories = [\"GHSA-2222-3333-4444\"]\n";
        let root = root_with(&[], &[("only.toml", fragment)]);

        let changelog = changelog(root.path()).unwrap();

        let only = &changelog.unreleased[0];
        assert_eq!(only.area, "tabs-and-panes");
        assert_eq!(only.platforms, ["linux", "macos", "windows"]);
        assert_eq!(only.advisories, ["GHSA-2222-3333-4444"]);
        assert_eq!(changelog.released.len(), 0);
    }

    #[test]
    fn a_fragment_that_breaks_the_published_text_rules_fails_the_export_naming_the_file() {
        let fragment = "kind = \"fixed\"\narea = \"terminal\"\nsummary = \"See Task 123.\"\n";
        let root = root_with(&[], &[("internal.toml", fragment)]);

        let error = changelog(root.path()).unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("changelog check"), "{message}");
        assert!(message.contains("changelog.d/internal.toml"), "{message}");
        assert!(message.contains("internal planning document"), "{message}");
    }

    #[test]
    fn an_out_of_date_changelog_file_fails_the_export() {
        let root = root_with(&[("v1.0.0.toml", &version_file("1.0.0"))], &[]);
        fs::write(root.path().join("CHANGELOG.md"), "stale\n").unwrap();

        let message = format!("{:#}", changelog(root.path()).unwrap_err());

        assert!(message.contains("CHANGELOG.md"), "{message}");
    }

    #[test]
    fn a_file_that_does_not_parse_is_an_error() {
        let root = root_with(&[], &[("bad.toml", "kind = \"nonsense\"\n")]);

        let error = changelog(root.path()).unwrap_err();

        assert!(format!("{error:#}").contains("bad.toml"), "{error:#}");
    }
}
