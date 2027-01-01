// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask advisories`: the changelog against the repository's security
//! advisories on GitHub.
//!
//! The version files are the only list of what a release fixes. While a release
//! is being prepared, `check` compares them with the published advisories;
//! [`mod@apply`] writes the released version to those it fixes. [`api`] talks
//! to GitHub, [`rules`] decides what is wrong and [`range`] reads a vulnerable
//! version range.

mod api;
mod apply;
mod range;
mod rules;

use std::{cmp::Ordering, path::Path};

use clap::Subcommand;
use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};
use semver::{Prerelease, Version};

use self::api::{AdvisoryApi, GhApi};
use crate::{
    changelog::{load_data, schema::ReleasedVersion},
    site_data::workspace_version,
};

/// What `cargo xtask advisories` can do.
#[derive(Clone, Debug, Subcommand)]
pub enum AdvisoriesAction {
    /// Check the published security advisories against the changelog
    ///
    /// Applies while a release is being prepared: the workspace version,
    /// without its pre-release part, is that of the newest file in
    /// `changelog/`. It then reads the published advisories with `gh`, prints
    /// each problem and exits non-zero when there is one. When the workspace is
    /// ahead of that file it makes no request and says so; when it is behind,
    /// that is an error. Nothing is changed.
    Check,

    /// Set the patched version on the advisories a release fixes
    ///
    /// VERSION is both the newest file in `changelog/` and the workspace
    /// version, and its GitHub release must be published. For each published
    /// advisory that file names, sets the `patched_versions` of its freminal
    /// vulnerability to VERSION with `gh`, then reads it back and fails if
    /// anything else changed. Nothing is written when one of those advisories
    /// has a problem. Other problems `check` would report fail the command
    /// after the writes.
    Apply {
        /// The released version, `0.14.0` or `v0.14.0`
        #[arg(value_name = "VERSION")]
        version: String,
    },
}

/// Run one advisories action.
pub fn run(action: &AdvisoriesAction) -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| eyre!("could not determine workspace root"))?;
    match action {
        AdvisoriesAction::Check => report(&check(root, &GhApi::new())?),
        AdvisoriesAction::Apply { version } => {
            apply::apply(root, &GhApi::new(), version)?.log();
            Ok(())
        }
    }
}

/// How the workspace version stands to the newest version file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Standing {
    /// The changelog is folded for it: a release is being prepared.
    AtNewestRelease,
    /// Work on a later version is in progress.
    Ahead,
    /// The changelog has a version the workspace has not reached.
    Behind,
}

/// Compare `workspace`, without its pre-release part, with `newest`.
fn standing(workspace: &Version, newest: &Version) -> Standing {
    let mut core = workspace.clone();
    core.pre = Prerelease::EMPTY;
    match core.cmp_precedence(newest) {
        Ordering::Equal => Standing::AtNewestRelease,
        Ordering::Greater => Standing::Ahead,
        Ordering::Less => Standing::Behind,
    }
}

/// What a check did.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Outcome {
    /// The workspace is ahead of the newest version file; nothing was asked of
    /// GitHub.
    NotChecked { workspace: Version, newest: Version },
    /// The advisories were read and compared.
    Checked {
        version: Version,
        advisories: usize,
        problems: Vec<String>,
    },
}

/// What the repository says about its releases.
struct Tree {
    /// Every version file.
    files: Vec<ReleasedVersion>,
    /// The version of the newest of them.
    newest: Version,
    /// The workspace version.
    workspace: Version,
}

fn read_tree(root: &Path) -> Result<Tree> {
    let files = load_data(root)?.versions;
    let mut newest: Option<Version> = None;
    for file in &files {
        let version = Version::parse(&file.version)
            .wrap_err_with(|| format!("version {:?} is not valid SemVer", file.version))?;
        if newest.as_ref().is_none_or(|current| version > *current) {
            newest = Some(version);
        }
    }
    let newest = newest.ok_or_else(|| eyre!("changelog/ holds no version file"))?;
    if !newest.pre.is_empty() {
        bail!(
            "the newest version file, changelog/v{newest}.toml, has a pre-release version; \
             a release has none"
        );
    }
    let text = workspace_version(root)?;
    let workspace = Version::parse(&text)
        .wrap_err_with(|| format!("the workspace version {text:?} is not valid SemVer"))?;
    Ok(Tree {
        files,
        newest,
        workspace,
    })
}

/// Check the repository at `root`, reading the advisories from `api` only when
/// a release is being prepared.
fn check(root: &Path, api: &dyn AdvisoryApi) -> Result<Outcome> {
    let Tree {
        files,
        newest,
        workspace,
    } = read_tree(root)?;

    match standing(&workspace, &newest) {
        Standing::Ahead => Ok(Outcome::NotChecked { workspace, newest }),
        Standing::Behind => bail!(
            "the workspace is at {workspace}, behind the newest version file v{newest}; \
             bump the version with `cargo xtask bump-version`"
        ),
        Standing::AtNewestRelease => {
            let published = api.published()?;
            Ok(Outcome::Checked {
                problems: rules::problems(&files, &published, &newest).into_all(),
                advisories: published.len(),
                version: newest,
            })
        }
    }
}

/// Print what a check found, failing when it found a problem.
fn report(outcome: &Outcome) -> Result<()> {
    match outcome {
        Outcome::NotChecked { workspace, newest } => {
            tracing::info!(
                "advisories: nothing checked and no request made: the workspace is at \
                 {workspace}, ahead of the newest version file v{newest}, so no release is \
                 being prepared"
            );
            Ok(())
        }
        Outcome::Checked {
            version,
            advisories,
            problems,
        } => {
            if problems.is_empty() {
                tracing::info!(
                    "advisories: checked {advisories} published advisories for v{version}: \
                     no problems found"
                );
                return Ok(());
            }
            for problem in problems {
                println!("{problem}");
            }
            bail!("advisories: {} problem(s) found", problems.len())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::{json, Value};

    use super::{api::Release, *};

    /// The two methods a check never calls.
    macro_rules! read_only {
        () => {
            fn advisory(&self, id: &str) -> Result<Value> {
                panic!("a check reads no single advisory: {id}");
            }

            fn set_vulnerabilities(&self, id: &str, _: &[Value]) -> Result<()> {
                panic!("a check writes nothing: {id}");
            }

            fn release_is_published(&self, tag: &str) -> Result<Release> {
                panic!("a check reads no release: {tag}");
            }
        };
    }

    /// An API that returns a fixed list.
    struct Listed(Vec<Value>);

    impl AdvisoryApi for Listed {
        fn published(&self) -> Result<Vec<Value>> {
            Ok(self.0.clone())
        }

        read_only!();
    }

    /// An API that must not be asked.
    struct Untouchable;

    impl AdvisoryApi for Untouchable {
        fn published(&self) -> Result<Vec<Value>> {
            panic!("no request may be made");
        }

        read_only!();
    }

    struct Failing;

    impl AdvisoryApi for Failing {
        fn published(&self) -> Result<Vec<Value>> {
            bail!("HTTP 502")
        }

        read_only!();
    }

    /// A repository at `workspace` with a version file for each of `versions`.
    fn repository(workspace: &str, versions: &[&str]) -> tempfile::TempDir {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        fs::write(
            dir.path().join("Cargo.toml"),
            format!("[workspace]\n\n[workspace.package]\nversion = \"{workspace}\"\n"),
        )
        .unwrap();
        fs::create_dir_all(dir.path().join("changelog")).unwrap();
        for version in versions {
            fs::write(
                dir.path().join(format!("changelog/v{version}.toml")),
                format!(
                    "version = \"{version}\"\ndate = \"2026-01-01\"\nhighlights = \"H.\"\n\
                     [[entry]]\nkind = \"added\"\narea = \"cli\"\nsummary = \"A.\"\n"
                ),
            )
            .unwrap();
        }
        dir
    }

    #[test]
    fn a_workspace_ahead_of_the_newest_file_makes_no_request() {
        for workspace in ["0.14.0-beta.1", "0.13.5", "1.0.0"] {
            let dir = repository(workspace, &["0.9.0", "0.13.4"]);
            assert_eq!(
                check(dir.path(), &Untouchable).unwrap(),
                Outcome::NotChecked {
                    workspace: Version::parse(workspace).unwrap(),
                    newest: Version::new(0, 13, 4),
                }
            );
        }
    }

    #[test]
    fn a_workspace_behind_the_newest_file_is_an_error_without_a_request() {
        let dir = repository("0.13.3", &["0.13.4"]);
        let error = check(dir.path(), &Untouchable).unwrap_err().to_string();
        assert!(error.contains("behind"), "{error}");
    }

    #[test]
    fn a_folded_changelog_is_checked_before_and_after_the_version_bump() {
        for workspace in ["0.14.0", "0.14.0-beta.3"] {
            // 0.10.0 is newer than 0.9.0, though not as text.
            let dir = repository(workspace, &["0.9.0", "0.14.0", "0.10.0"]);
            let api = Listed(vec![json!({ "ghsa_id": "GHSA-2222-2222-2222" })]);
            let Outcome::Checked {
                version,
                advisories,
                problems,
            } = check(dir.path(), &api).unwrap()
            else {
                panic!("expected a check");
            };
            assert_eq!(version, Version::new(0, 14, 0));
            assert_eq!(advisories, 1);
            assert_eq!(problems.len(), 1, "{problems:?}");
        }
    }

    #[test]
    fn a_pre_release_version_file_is_an_error_for_check_and_apply() {
        for workspace in ["1.0.0", "1.0.0-rc.1", "2.0.0"] {
            let dir = repository(workspace, &["0.9.0", "1.0.0-rc.1"]);
            for error in [
                check(dir.path(), &Untouchable).unwrap_err(),
                apply::apply(dir.path(), &Untouchable, "1.0.0-rc.1").unwrap_err(),
            ] {
                let error = error.to_string();
                assert!(error.contains("changelog/v1.0.0-rc.1.toml"), "{error}");
                assert!(error.contains("pre-release version"), "{error}");
            }
        }
    }

    #[test]
    fn a_list_that_cannot_be_read_fails_the_check() {
        let dir = repository("1.0.0", &["1.0.0"]);
        let error = check(dir.path(), &Failing).unwrap_err().to_string();
        assert!(error.contains("HTTP 502"), "{error}");
    }

    #[test]
    fn a_repository_without_versions_or_a_workspace_version_is_an_error() {
        let empty = repository("1.0.0", &[]);
        assert!(check(empty.path(), &Untouchable).is_err());
        let unversioned = repository("1.0.0", &["1.0.0"]);
        fs::write(unversioned.path().join("Cargo.toml"), "[workspace]\n").unwrap();
        let error = check(unversioned.path(), &Untouchable)
            .unwrap_err()
            .to_string();
        assert!(error.contains("no [workspace.package] version"), "{error}");
        let garbled = repository("soon", &["1.0.0"]);
        let error = check(garbled.path(), &Untouchable).unwrap_err().to_string();
        assert!(error.contains("is not valid SemVer"), "{error}");
    }

    #[test]
    fn only_problems_make_the_report_fail() {
        let checked = |problems: &[&str]| Outcome::Checked {
            version: Version::new(1, 0, 0),
            advisories: 2,
            problems: problems.iter().map(|&text| text.to_owned()).collect(),
        };
        assert!(report(&checked(&[])).is_ok());
        let error = report(&checked(&["a", "b"])).unwrap_err().to_string();
        assert!(error.contains("2 problem(s)"), "{error}");
        assert!(report(&Outcome::NotChecked {
            workspace: Version::new(1, 0, 1),
            newest: Version::new(1, 0, 0),
        })
        .is_ok());
    }
}
