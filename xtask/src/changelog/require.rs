// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The pull-request gate: a change to the product carries a fragment.
//!
//! `cargo xtask changelog require-fragment --base <REV>` lists what a branch
//! changed relative to `<REV>` and fails when a product path changed and no
//! fragment in `changelog.d/` was added or edited.
//!
//! The decision is a pure function, [`fragment_requirement`], over the
//! `(status, path)` pairs [`parse_name_status`] reads from
//! `git diff -z --name-status`. [`require_fragment`] is the thin layer that runs
//! git and reports the result.

use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    path::Path,
};

use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};
use duct::cmd;

use super::FRAGMENTS_DIR;

/// The directories under which a change is visible to a user.
const PRODUCT_PREFIXES: &[&str] = &[
    "filedescriptor/src/",
    "freminal/src/",
    "freminal-buffer/src/",
    "freminal-clipboard/src/",
    "freminal-common/src/",
    "freminal-notify/src/",
    "freminal-terminal-emulator/src/",
    "freminal-windowing/src/",
    "portable-pty/src/",
    "res/",
    "shell-integration/",
];

/// The single files, outside those directories, that are visible to a user.
const PRODUCT_FILES: &[&str] = &[
    "config_example.toml",
    "nix/home-manager-module.nix",
    "nix/nixos-module.nix",
];

/// Variables that point git at a repository other than the one in its
/// working directory. Git exports them to hooks, so a command run from a hook
/// (or a test run by one) that inherits them reads or writes the hook's
/// repository instead of the one it was given.
const GIT_REPOSITORY_VARIABLES: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_DIR",
    "GIT_INDEX_FILE",
    "GIT_NAMESPACE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_WORK_TREE",
];

/// The environment for a git command that must act on the repository in its
/// working directory: `vars` without [`GIT_REPOSITORY_VARIABLES`].
fn git_environment(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> HashMap<OsString, OsString> {
    vars.into_iter()
        .filter(|(name, _)| {
            !GIT_REPOSITORY_VARIABLES
                .iter()
                .any(|variable| name.as_os_str() == OsStr::new(variable))
        })
        .collect()
}

/// The most product paths a failure message lists.
const MAX_LISTED_PATHS: usize = 10;

/// How git says a path changed, reduced to what the gate cares about.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChangeStatus {
    /// The path is new (`A`).
    Added,
    /// The path's content or mode changed (`M`, `T`).
    Modified,
    /// The path is gone (`D`).
    Deleted,
}

/// What a set of changes demands of the changelog.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Requirement {
    /// No product path changed, so no fragment is needed.
    NotRequired,
    /// A product path changed and this fragment was added or edited.
    Satisfied {
        /// The path of an added or edited fragment.
        fragment: String,
        /// Which of the two it was.
        status: ChangeStatus,
    },
    /// A product path changed and no fragment was added or edited.
    Missing {
        /// Every product path that changed, in the order given.
        product_paths: Vec<String>,
    },
}

/// Whether `path` is a product path.
fn is_product_path(path: &str) -> bool {
    PRODUCT_PREFIXES
        .iter()
        .any(|prefix| path.starts_with(prefix))
        || PRODUCT_FILES.contains(&path)
}

/// Whether `path` is a fragment file: a `.toml` file directly in
/// `changelog.d/`.
fn is_fragment_path(path: &str) -> bool {
    path.strip_prefix(FRAGMENTS_DIR)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|name| {
            !name.contains('/')
                && Path::new(name)
                    .extension()
                    .is_some_and(|extension| extension == "toml")
        })
}

/// What `changes` demand of the changelog.
///
/// A product path changed in any way requires a fragment. An added fragment
/// satisfies it, and so does an edited one: a change to a feature no release
/// has yet is described in the fragment that feature already has. Deleting a
/// fragment records nothing.
pub fn fragment_requirement(changes: &[(ChangeStatus, &str)]) -> Requirement {
    let product_paths: Vec<String> = changes
        .iter()
        .filter(|(_, path)| is_product_path(path))
        .map(|(_, path)| (*path).to_owned())
        .collect();
    if product_paths.is_empty() {
        return Requirement::NotRequired;
    }
    changes
        .iter()
        .find(|(status, path)| {
            matches!(status, ChangeStatus::Added | ChangeStatus::Modified) && is_fragment_path(path)
        })
        .map_or(Requirement::Missing { product_paths }, |(status, path)| {
            Requirement::Satisfied {
                fragment: (*path).to_owned(),
                status: *status,
            }
        })
}

/// Parse the output of `git diff -z --name-status --no-renames`: a status, a
/// NUL, a path and a NUL for each changed file.
///
/// With `-z` git writes a path as it is, with no quoting or escaping, so a path
/// holding a tab, a quote, a backslash or a space reaches this parser intact.
/// With renames off, git reports a rename as a deletion and an addition, so
/// there is never a second path in a record.
pub fn parse_name_status(output: &str) -> Result<Vec<(ChangeStatus, String)>> {
    let records = output.strip_suffix('\0').unwrap_or(output);
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let mut changes = Vec::new();
    let mut fields = records.split('\0');
    while let Some(status) = fields.next() {
        let path = fields
            .next()
            .filter(|path| !path.is_empty())
            .ok_or_else(|| eyre!("the git diff output ends after the status {status:?}"))?;
        let status = match status {
            "A" => ChangeStatus::Added,
            "M" | "T" => ChangeStatus::Modified,
            "D" => ChangeStatus::Deleted,
            other => {
                bail!("unexpected change status {other:?} for {path:?} in the git diff output")
            }
        };
        changes.push((status, path.to_owned()));
    }
    Ok(changes)
}

/// The message for a change to the product with no fragment.
fn missing_message(product_paths: &[String]) -> String {
    let mut message = String::from(
        "this change touches the product but neither adds nor edits a changelog fragment.\n\
         Changed product paths:\n",
    );
    for path in product_paths.iter().take(MAX_LISTED_PATHS) {
        message.push_str("  ");
        message.push_str(path);
        message.push('\n');
    }
    if product_paths.len() > MAX_LISTED_PATHS {
        message.push_str("  ... and ");
        message.push_str(&(product_paths.len() - MAX_LISTED_PATHS).to_string());
        message.push_str(" more\n");
    }
    message.push_str("Add a fragment in ");
    message.push_str(FRAGMENTS_DIR);
    message.push_str(
        "/, or, if this change is to a feature that is not released yet, edit the fragment that \
         feature has (see the `freminal-changelog` skill). If users of the last release cannot notice this change, \
         apply the `no-changelog` label to the pull request and re-run this job.",
    );
    message
}

/// `cargo xtask changelog require-fragment --base <base>`, run from `root`.
pub fn require_fragment(root: &Path, base: &str) -> Result<()> {
    if base.starts_with('-') {
        bail!("--base must be a revision, not {base:?}");
    }
    let range = format!("{base}...HEAD");
    let output = cmd!(
        "git",
        "diff",
        "-z",
        "--name-status",
        "--no-renames",
        range.as_str()
    )
    .dir(root)
    .full_env(git_environment(std::env::vars_os()))
    .stdout_capture()
    .run()
    .wrap_err_with(|| format!("`git diff {range}` failed"))?;

    let changes = parse_name_status(&String::from_utf8_lossy(&output.stdout))?;
    let borrowed: Vec<(ChangeStatus, &str)> = changes
        .iter()
        .map(|(status, path)| (*status, path.as_str()))
        .collect();
    match fragment_requirement(&borrowed) {
        Requirement::NotRequired => {
            println!("changelog: no product path changed relative to {base}; no fragment needed");
            Ok(())
        }
        Requirement::Satisfied { fragment, status } => {
            let how = match status {
                ChangeStatus::Added => "added",
                ChangeStatus::Modified => "edited",
                ChangeStatus::Deleted => "deleted",
            };
            println!("changelog: product paths changed and {fragment} was {how}");
            Ok(())
        }
        Requirement::Missing { product_paths } => bail!("{}", missing_message(&product_paths)),
    }
}

#[cfg(test)]
mod tests {
    use super::ChangeStatus::{Added, Deleted, Modified};
    use super::*;

    const PRODUCT: &str = "freminal-buffer/src/buffer.rs";
    const FRAGMENT: &str = "changelog.d/fix-thing.toml";

    fn missing(paths: &[&str]) -> Requirement {
        Requirement::Missing {
            product_paths: paths.iter().map(|path| (*path).to_owned()).collect(),
        }
    }

    #[test]
    fn product_change_with_an_added_fragment_is_satisfied() {
        let changes = [(Modified, PRODUCT), (Added, FRAGMENT)];
        assert_eq!(
            fragment_requirement(&changes),
            Requirement::Satisfied {
                fragment: FRAGMENT.to_owned(),
                status: Added,
            }
        );
    }

    #[test]
    fn product_change_without_a_fragment_is_missing() {
        let changes = [(Modified, PRODUCT)];
        assert_eq!(fragment_requirement(&changes), missing(&[PRODUCT]));
    }

    #[test]
    fn every_status_of_a_product_path_requires_a_fragment() {
        for status in [Added, Modified, Deleted] {
            assert_eq!(
                fragment_requirement(&[(status, PRODUCT)]),
                missing(&[PRODUCT]),
                "{status:?}"
            );
        }
    }

    #[test]
    fn non_product_changes_need_no_fragment() {
        let changes = [
            (Modified, "xtask/src/main.rs"),
            (Added, "Documents/PLAN_VERSION_999_9.md"),
            (Modified, ".github/workflows/ci.yml"),
            (Modified, "freminal/Cargo.toml"),
            (Modified, "README.md"),
        ];
        assert_eq!(fragment_requirement(&changes), Requirement::NotRequired);
    }

    #[test]
    fn no_changes_need_no_fragment() {
        assert_eq!(fragment_requirement(&[]), Requirement::NotRequired);
    }

    #[test]
    fn a_fragment_alone_needs_no_fragment() {
        let changes = [(Added, FRAGMENT)];
        assert_eq!(fragment_requirement(&changes), Requirement::NotRequired);
    }

    /// A fix to a feature no release has yet goes into that feature's own
    /// fragment, and the branch adds none.
    #[test]
    fn product_change_with_an_edited_fragment_is_satisfied() {
        let changes = [(Modified, PRODUCT), (Modified, FRAGMENT)];
        assert_eq!(
            fragment_requirement(&changes),
            Requirement::Satisfied {
                fragment: FRAGMENT.to_owned(),
                status: Modified,
            }
        );
    }

    #[test]
    fn a_deleted_fragment_does_not_satisfy() {
        let changes = [(Modified, PRODUCT), (Deleted, FRAGMENT)];
        assert_eq!(fragment_requirement(&changes), missing(&[PRODUCT]));
    }

    #[test]
    fn a_renamed_product_file_is_a_deletion_and_an_addition() {
        let changes = [
            (Deleted, "freminal-common/src/old.rs"),
            (Added, "freminal-common/src/new.rs"),
        ];
        assert_eq!(
            fragment_requirement(&changes),
            missing(&["freminal-common/src/old.rs", "freminal-common/src/new.rs"])
        );
    }

    #[test]
    fn a_renamed_fragment_counts_through_its_added_half() {
        let changes = [
            (Modified, PRODUCT),
            (Deleted, "changelog.d/old-name.toml"),
            (Added, "changelog.d/new-name.toml"),
        ];
        assert_eq!(
            fragment_requirement(&changes),
            Requirement::Satisfied {
                fragment: "changelog.d/new-name.toml".to_owned(),
                status: Added,
            }
        );
    }

    #[test]
    fn every_product_prefix_is_a_product_path() {
        for prefix in PRODUCT_PREFIXES {
            let path = format!("{prefix}nested/file.txt");
            assert_eq!(
                fragment_requirement(&[(Modified, path.as_str())]),
                missing(&[path.as_str()]),
                "{prefix}"
            );
        }
    }

    #[test]
    fn every_exact_product_file_is_a_product_path() {
        for file in PRODUCT_FILES {
            assert_eq!(
                fragment_requirement(&[(Modified, file)]),
                missing(&[file]),
                "{file}"
            );
        }
    }

    #[test]
    fn a_path_that_only_resembles_a_product_path_is_not_one() {
        let changes = [
            (Modified, "freminal/Cargo.toml"),
            (Modified, "freminal/tests/pty.rs"),
            (Modified, "freminal-common-extra/src/lib.rs"),
            (Modified, "nix/package.nix"),
            (Modified, "config_example.toml.bak"),
            (Modified, "docs/res/logo.png"),
        ];
        assert_eq!(fragment_requirement(&changes), Requirement::NotRequired);
    }

    #[test]
    fn only_a_toml_file_directly_in_the_fragment_directory_counts() {
        for path in [
            "changelog.d/README.md",
            "changelog.d/.gitkeep",
            "changelog.d/nested/fix.toml",
            "changelog/v0.13.1.toml",
            "other/changelog.d/fix.toml",
            "changelog.d",
        ] {
            for status in [Added, Modified] {
                assert_eq!(
                    fragment_requirement(&[(Modified, PRODUCT), (status, path)]),
                    missing(&[PRODUCT]),
                    "{status:?} {path}"
                );
            }
        }
    }

    #[test]
    fn missing_paths_keep_the_order_given() {
        let changes = [
            (Modified, "res/b.ti"),
            (Modified, "README.md"),
            (Modified, "config_example.toml"),
        ];
        assert_eq!(
            fragment_requirement(&changes),
            missing(&["res/b.ti", "config_example.toml"])
        );
    }

    #[test]
    fn parses_every_status_from_nul_separated_records() {
        let output =
            "A\0changelog.d/new.toml\0M\0freminal/src/main.rs\0D\0res/old.ti\0T\0res/link\0";
        assert_eq!(
            parse_name_status(output).unwrap(),
            vec![
                (Added, "changelog.d/new.toml".to_owned()),
                (Modified, "freminal/src/main.rs".to_owned()),
                (Deleted, "res/old.ti".to_owned()),
                (Modified, "res/link".to_owned()),
            ]
        );
    }

    #[test]
    fn parsing_empty_output_gives_no_changes() {
        assert_eq!(parse_name_status("").unwrap(), Vec::new());
    }

    #[test]
    fn parsing_keeps_a_tab_a_quote_a_backslash_and_a_space_in_a_path() {
        for path in [
            "res/tab\there.txt",
            "res/say \"hi\".txt",
            "res/back\\slash.txt",
            "res/a file.txt",
            "res/all \t\" \\ of them.txt",
            "res/newline\nname.txt",
        ] {
            assert_eq!(
                parse_name_status(&format!("M\0{path}\0")).unwrap(),
                vec![(Modified, path.to_owned())],
                "{path:?}"
            );
        }
    }

    #[test]
    fn parsing_does_not_need_the_final_terminator() {
        assert_eq!(
            parse_name_status("M\0res/a").unwrap(),
            vec![(Modified, "res/a".to_owned())]
        );
    }

    #[test]
    fn parsing_rejects_a_status_without_a_path() {
        assert!(parse_name_status("M\0").is_err());
        assert!(parse_name_status("M\0res/a\0A\0").is_err());
        assert!(parse_name_status("M").is_err());
    }

    #[test]
    fn parsing_rejects_a_status_it_does_not_know() {
        assert!(parse_name_status("R100\0old.rs\0").is_err());
        assert!(parse_name_status("U\0file.rs\0").is_err());
        assert!(parse_name_status("\0file.rs\0").is_err());
    }

    #[test]
    fn the_failure_message_lists_ten_paths_and_counts_the_rest() {
        let paths: Vec<String> = (0..13).map(|n| format!("res/file{n}.ti")).collect();
        let message = missing_message(&paths);
        assert!(message.contains("res/file9.ti"));
        assert!(!message.contains("res/file10.ti"));
        assert!(message.contains("... and 3 more"));
        assert!(message.contains("freminal-changelog"));
        assert!(message.contains("no-changelog"));
        assert!(message.contains("neither adds nor edits a changelog fragment"));
        assert!(message.contains("edit the fragment"));
    }

    #[test]
    fn the_failure_message_does_not_count_when_all_paths_fit() {
        let paths: Vec<String> = (0..10).map(|n| format!("res/file{n}.ti")).collect();
        let message = missing_message(&paths);
        assert!(message.contains("res/file9.ti"));
        assert!(!message.contains("more"));
    }

    #[test]
    fn the_git_environment_drops_every_repository_variable_and_keeps_the_rest() {
        let mut vars: Vec<(OsString, OsString)> = GIT_REPOSITORY_VARIABLES
            .iter()
            .map(|name| (OsString::from(name), OsString::from("/elsewhere")))
            .collect();
        vars.push((OsString::from("PATH"), OsString::from("/bin")));
        vars.push((
            OsString::from("GIT_CONFIG_GLOBAL"),
            OsString::from("/dev/null"),
        ));
        let environment = git_environment(vars);
        for name in GIT_REPOSITORY_VARIABLES {
            assert!(!environment.contains_key(OsStr::new(name)), "{name}");
        }
        assert_eq!(
            environment.get(OsStr::new("PATH")),
            Some(&OsString::from("/bin"))
        );
        assert!(environment.contains_key(OsStr::new("GIT_CONFIG_GLOBAL")));
    }

    #[test]
    fn a_base_that_looks_like_an_option_is_refused() {
        let error = require_fragment(Path::new("."), "--output=x").unwrap_err();
        assert!(error.to_string().contains("--base"), "{error}");
    }

    /// The whole environment a test git runs in: `vars` without any `GIT_*`
    /// variable, plus no user or system configuration and a fixed identity.
    /// It is the only environment handed to git: `full_env` replaces whatever
    /// was set before it, so nothing may be added with `env` afterwards.
    #[cfg(unix)]
    fn test_git_environment(
        vars: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> HashMap<OsString, OsString> {
        let mut environment: HashMap<OsString, OsString> = vars
            .into_iter()
            .filter(|(name, _)| !name.to_string_lossy().starts_with("GIT_"))
            .collect();
        for (name, value) in [
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_CONFIG_SYSTEM", "/dev/null"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_AUTHOR_NAME", "test"),
            ("GIT_AUTHOR_EMAIL", "test@example.com"),
            ("GIT_COMMITTER_NAME", "test"),
            ("GIT_COMMITTER_EMAIL", "test@example.com"),
        ] {
            environment.insert(OsString::from(name), OsString::from(value));
        }
        environment
    }

    #[cfg(unix)]
    #[test]
    fn the_test_git_environment_has_an_identity_and_no_inherited_git_variable() {
        let environment = test_git_environment([
            (OsString::from("GIT_DIR"), OsString::from("/elsewhere")),
            (
                OsString::from("GIT_INDEX_FILE"),
                OsString::from("/elsewhere"),
            ),
            (
                OsString::from("GIT_AUTHOR_NAME"),
                OsString::from("someone else"),
            ),
            (OsString::from("PATH"), OsString::from("/bin")),
        ]);
        assert!(!environment.contains_key(OsStr::new("GIT_DIR")));
        assert!(!environment.contains_key(OsStr::new("GIT_INDEX_FILE")));
        assert_eq!(
            environment.get(OsStr::new("PATH")),
            Some(&OsString::from("/bin"))
        );
        for (name, value) in [
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_CONFIG_SYSTEM", "/dev/null"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_AUTHOR_NAME", "test"),
            ("GIT_AUTHOR_EMAIL", "test@example.com"),
            ("GIT_COMMITTER_NAME", "test"),
            ("GIT_COMMITTER_EMAIL", "test@example.com"),
        ] {
            assert_eq!(
                environment.get(OsStr::new(name)),
                Some(&OsString::from(value)),
                "{name}"
            );
        }
    }

    /// Run git in `dir` with no user configuration, so the test needs neither
    /// an identity nor the machine's hooks and signing settings. Every
    /// inherited `GIT_*` variable is dropped: under a commit hook git exports
    /// `GIT_DIR` and `GIT_INDEX_FILE`, and a `git init` that inherits them
    /// re-initialises the hook's repository instead of `dir`.
    #[cfg(unix)]
    fn git(dir: &Path, args: &[&str]) {
        cmd("git", args)
            .dir(dir)
            .full_env(test_git_environment(std::env::vars_os()))
            .stdout_null()
            .run()
            .unwrap_or_else(|error| panic!("git {args:?} failed: {error}"));
    }

    /// A repository with one commit, tagged `base`, then a commit that adds
    /// `files` (each written with the text `x`).
    #[cfg(unix)]
    fn repository_with_added(files: &[&str]) -> tempfile::TempDir {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        std::fs::write(dir.path().join("README.md"), "x").unwrap();
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-q", "-m", "base"]);
        git(dir.path(), &["tag", "base"]);
        for file in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-q", "-m", "change"]);
        dir
    }

    /// The names are legal on Unix only: Windows forbids a tab and a quote.
    #[cfg(unix)]
    const ODD_NAME: &str = "res/odd \t\"name\" \\ here.ti";

    #[cfg(unix)]
    #[test]
    fn real_git_reports_a_product_path_with_an_odd_name_exactly() {
        let dir = repository_with_added(&[ODD_NAME]);
        let error = require_fragment(dir.path(), "base").unwrap_err();
        let message = error.to_string();
        assert!(message.contains(ODD_NAME), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn real_git_accepts_an_added_fragment_next_to_an_odd_product_name() {
        let dir = repository_with_added(&[ODD_NAME, "changelog.d/fix.toml"]);
        require_fragment(dir.path(), "base").unwrap();
    }

    /// A branch that changes the product and, in `changelog.d/`, only does
    /// `change` to a fragment its base already has.
    #[cfg(unix)]
    fn repository_changing_its_fragment(change: impl Fn(&Path)) -> tempfile::TempDir {
        let dir = repository_with_added(&[PRODUCT, FRAGMENT]);
        git(dir.path(), &["tag", "-f", "base"]);
        std::fs::write(dir.path().join(PRODUCT), "changed").unwrap();
        change(&dir.path().join(FRAGMENT));
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-q", "-m", "follow-up"]);
        dir
    }

    #[cfg(unix)]
    #[test]
    fn real_git_accepts_an_edit_to_a_fragment_the_base_has() {
        let dir =
            repository_changing_its_fragment(|fragment| std::fs::write(fragment, "new").unwrap());
        require_fragment(dir.path(), "base").unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn real_git_refuses_a_deleted_fragment_and_one_left_alone() {
        let deleted =
            repository_changing_its_fragment(|fragment| std::fs::remove_file(fragment).unwrap());
        let left_alone = repository_changing_its_fragment(|_| ());
        for (fragment, dir) in [("deleted", deleted), ("left alone", left_alone)] {
            let refused = require_fragment(dir.path(), "base")
                .is_err_and(|error| error.to_string().contains(PRODUCT));
            assert!(refused, "a fragment that is {fragment}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn real_git_needs_no_fragment_for_a_change_outside_the_product() {
        let dir = repository_with_added(&["docs/odd \"name\".md"]);
        require_fragment(dir.path(), "base").unwrap();
    }
}
