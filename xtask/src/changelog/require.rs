// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The pull-request gate: a change to the product carries a fragment.
//!
//! `cargo xtask changelog require-fragment --base <REV>` lists what a branch
//! changed relative to `<REV>` and fails when a product path changed and no
//! file was added to `changelog.d/`.
//!
//! The decision is a pure function, [`fragment_requirement`], over the
//! `(status, path)` pairs [`parse_name_status`] reads from
//! `git diff --name-status`. [`require_fragment`] is the thin layer that runs
//! git and reports the result.

use std::path::Path;

use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};
use duct::cmd;

use super::FRAGMENTS_DIR;

/// The directories under which a change is visible to a user.
const PRODUCT_PREFIXES: &[&str] = &[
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
    /// A product path changed and this fragment was added.
    Satisfied {
        /// The path of an added fragment.
        fragment: String,
    },
    /// A product path changed and no fragment was added.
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
/// A product path changed in any way requires a fragment. Only an *added*
/// fragment satisfies it: editing or deleting an old one records nothing about
/// this change.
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
        .find(|(status, path)| *status == ChangeStatus::Added && is_fragment_path(path))
        .map_or(Requirement::Missing { product_paths }, |(_, path)| {
            Requirement::Satisfied {
                fragment: (*path).to_owned(),
            }
        })
}

/// Parse the output of `git diff --name-status --no-renames`: one
/// `<status>\t<path>` per line.
///
/// With renames off, git reports a rename as a deletion and an addition, so
/// there is never a second path on a line.
pub fn parse_name_status(output: &str) -> Result<Vec<(ChangeStatus, String)>> {
    let mut changes = Vec::new();
    for line in output.lines().filter(|line| !line.is_empty()) {
        let (status, path) = line
            .split_once('\t')
            .ok_or_else(|| eyre!("unexpected line in the git diff output: {line:?}"))?;
        let status = match status {
            "A" => ChangeStatus::Added,
            "M" | "T" => ChangeStatus::Modified,
            "D" => ChangeStatus::Deleted,
            other => bail!("unexpected change status {other:?} in the git diff output: {line:?}"),
        };
        changes.push((status, path.to_owned()));
    }
    Ok(changes)
}

/// The message for a change to the product with no fragment.
fn missing_message(product_paths: &[String]) -> String {
    let mut message = String::from(
        "this change touches the product but adds no changelog fragment.\nChanged product paths:\n",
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
        "/ (see the `freminal-changelog` skill), or, if users cannot notice this change, \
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
        "-c",
        "core.quotepath=off",
        "diff",
        "--name-status",
        "--no-renames",
        range.as_str()
    )
    .dir(root)
    .read()
    .wrap_err_with(|| format!("`git diff {range}` failed"))?;

    let changes = parse_name_status(&output)?;
    let borrowed: Vec<(ChangeStatus, &str)> = changes
        .iter()
        .map(|(status, path)| (*status, path.as_str()))
        .collect();
    match fragment_requirement(&borrowed) {
        Requirement::NotRequired => {
            println!("changelog: no product path changed relative to {base}; no fragment needed");
            Ok(())
        }
        Requirement::Satisfied { fragment } => {
            println!("changelog: product paths changed and {fragment} was added");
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
                fragment: FRAGMENT.to_owned()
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
            (Added, "Documents/PLAN_VERSION_130_2.md"),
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

    #[test]
    fn a_modified_fragment_does_not_satisfy() {
        let changes = [(Modified, PRODUCT), (Modified, FRAGMENT)];
        assert_eq!(fragment_requirement(&changes), missing(&[PRODUCT]));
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
                fragment: "changelog.d/new-name.toml".to_owned()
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
            assert_eq!(
                fragment_requirement(&[(Modified, PRODUCT), (Added, path)]),
                missing(&[PRODUCT]),
                "{path}"
            );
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
    fn parses_every_status_with_a_tab_separator() {
        let output =
            "A\tchangelog.d/new.toml\nM\tfreminal/src/main.rs\nD\tres/old.ti\nT\tres/link\n";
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
        assert_eq!(parse_name_status("\n").unwrap(), Vec::new());
    }

    #[test]
    fn parsing_keeps_spaces_in_a_path() {
        assert_eq!(
            parse_name_status("M\tres/a file.txt").unwrap(),
            vec![(Modified, "res/a file.txt".to_owned())]
        );
    }

    #[test]
    fn parsing_rejects_a_line_without_a_tab() {
        assert!(parse_name_status("M freminal/src/main.rs").is_err());
    }

    #[test]
    fn parsing_rejects_a_status_it_does_not_know() {
        assert!(parse_name_status("R100\told.rs\tnew.rs").is_err());
        assert!(parse_name_status("U\tfile.rs").is_err());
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
    }

    #[test]
    fn the_failure_message_does_not_count_when_all_paths_fit() {
        let paths: Vec<String> = (0..10).map(|n| format!("res/file{n}.ti")).collect();
        let message = missing_message(&paths);
        assert!(message.contains("res/file9.ti"));
        assert!(!message.contains("more"));
    }

    #[test]
    fn a_base_that_looks_like_an_option_is_refused() {
        let error = require_fragment(Path::new("."), "--output=x").unwrap_err();
        assert!(error.to_string().contains("--base"), "{error}");
    }
}
