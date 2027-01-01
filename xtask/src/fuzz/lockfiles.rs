// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The fuzz crate's lockfile must not leave the workspace's.
//!
//! `fuzz/` is its own workspace with its own `Cargo.lock`, so nothing in Cargo
//! keeps the two at the same versions, and the fuzz targets would test code
//! freminal does not ship. A package has drifted when the fuzz crate locks a
//! version the workspace does not, while the workspace locks one that Cargo
//! treats as compatible with it. A version compatible with none of the
//! workspace's is something only the fuzz crate needs, and is left alone.

use std::{fmt, fs, path::Path};

use semver::Version;
use serde::Deserialize;

/// What this check reads of a lockfile.
#[derive(Deserialize)]
struct Lockfile {
    package: Vec<Package>,
}

/// One `[[package]]` entry.
#[derive(Deserialize)]
struct Package {
    name: String,
    version: Version,
    /// Absent for a crate taken from a path.
    source: Option<String>,
}

/// Where the fuzz crate takes a package from, which decides how it is updated.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Origin {
    /// A registry: the version is chosen in the lockfile.
    Registry,
    /// A directory of this repository: the version is that of its manifest.
    Path,
}

/// A package the two lockfiles hold at compatible but different versions.
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Drift {
    name: String,
    /// The version the fuzz crate locks.
    fuzz: Version,
    /// The highest compatible version the workspace locks.
    workspace: Version,
    origin: Origin,
}

/// The command, run from the repository root, that ends this drift.
impl fmt::Display for Drift {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            name,
            fuzz,
            workspace,
            origin,
        } = self;
        write!(
            f,
            "cargo update --manifest-path fuzz/Cargo.toml -p {name}@{fuzz}"
        )?;
        match origin {
            Origin::Registry => write!(f, " --precise {workspace}"),
            // Cargo takes a path crate's version from its manifest, and
            // ignores one it is told.
            Origin::Path => Ok(()),
        }
    }
}

/// The part of a version that Cargo's default requirement holds fixed: two
/// versions are compatible when this is equal.
const fn compatibility(version: &Version) -> (u64, u64, u64) {
    match (version.major, version.minor) {
        (0, 0) => (0, 0, version.patch),
        (0, minor) => (0, minor, 0),
        (major, _) => (major, 0, 0),
    }
}

fn packages(lockfile: &str) -> Vec<Package> {
    toml::from_str::<Lockfile>(lockfile)
        .expect("a Cargo lockfile")
        .package
}

/// Every package of the fuzz crate's lockfile that has drifted from the
/// workspace's, by name and then version.
fn drift(workspace: &str, fuzz: &str) -> Vec<Drift> {
    let workspace = packages(workspace);
    let mut drifted: Vec<Drift> = packages(fuzz)
        .into_iter()
        .filter_map(|locked| {
            let compatible: Vec<&Version> = workspace
                .iter()
                .filter(|package| {
                    package.name == locked.name
                        && compatibility(&package.version) == compatibility(&locked.version)
                })
                .map(|package| &package.version)
                .collect();
            if compatible.contains(&&locked.version) {
                return None;
            }
            Some(Drift {
                workspace: compatible.into_iter().max()?.clone(),
                origin: if locked.source.is_some() {
                    Origin::Registry
                } else {
                    Origin::Path
                },
                name: locked.name,
                fuzz: locked.version,
            })
        })
        .collect();
    drifted.sort();
    drifted
}

/// What a failing run says: the commands, and what to do about them.
///
/// Any one update reads every manifest again, so one command serves all the
/// path crates; it comes first, where no other has done its work already.
fn message(drifted: &[Drift]) -> String {
    let (paths, registry): (Vec<&Drift>, Vec<&Drift>) = drifted
        .iter()
        .partition(|drift| drift.origin == Origin::Path);
    let commands: Vec<String> = paths
        .first()
        .into_iter()
        .chain(&registry)
        .map(ToString::to_string)
        .collect();
    let commands = commands.join("\n");
    let path_note = if paths.is_empty() {
        String::new()
    } else {
        let names: Vec<&str> = paths.iter().map(|drift| drift.name.as_str()).collect();
        format!(
            "The first command brings every path crate up to date: {}.\n",
            names.join(", ")
        )
    };
    format!(
        "fuzz/Cargo.lock has drifted from Cargo.lock, so the fuzz targets would test versions \
         freminal does not ship. From the repository root:\n\n{commands}\n\n{path_note}\
         A command that matches no package was already carried out by one before it.\n\
         If Cargo refuses a version, something only the fuzz crate uses needs the newer one, so \
         move the workspace to it instead.\n\
         A pull request that updates a crate both lockfiles hold must update both, Renovate's \
         included."
    )
}

#[test]
fn the_fuzz_lockfile_has_not_drifted_from_the_workspace_one() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask sits in the repository root");
    let read = |file: &str| {
        let path = root.join(file);
        fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
    };
    let drifted = drift(&read("Cargo.lock"), &read("fuzz/Cargo.lock"));
    assert!(drifted.is_empty(), "{}", message(&drifted));
}

#[cfg(test)]
mod tests {
    use super::{drift, message};

    /// A lockfile holding registry packages, given as `name version`.
    fn lockfile(packages: &[&str]) -> String {
        let entries: Vec<String> = packages
            .iter()
            .map(|package| {
                let entry = path_entry(package);
                format!("{entry}source = \"registry+https://example.invalid/index\"\n")
            })
            .collect();
        entries.concat()
    }

    /// The entry of a path crate, given as `name version`.
    fn path_entry(package: &str) -> String {
        let (name, version) = package.split_once(' ').expect("name and version");
        format!("[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n")
    }

    fn commands(workspace: &[&str], fuzz: &[&str]) -> Vec<String> {
        drift(&lockfile(workspace), &lockfile(fuzz))
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    fn command(package: &str, precise: &str) -> String {
        format!("cargo update --manifest-path fuzz/Cargo.toml -p {package} --precise {precise}")
    }

    #[test]
    fn matching_versions_and_packages_of_one_side_only_are_quiet() {
        assert_eq!(
            commands(&["a 1.2.3", "only-here 1.0.0"], &["a 1.2.3", "b 2.0.0"]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_compatible_version_the_workspace_lacks_is_drift_either_way_round() {
        assert_eq!(
            commands(&["b 2.0.0", "a 1.2.3"], &["b 2.1.0", "a 1.2.2"]),
            [command("a@1.2.2", "1.2.3"), command("b@2.1.0", "2.0.0")]
        );
    }

    #[test]
    fn only_the_drifted_one_of_several_versions_is_named() {
        assert_eq!(
            commands(
                &["windows-sys 0.52.0", "windows-sys 0.61.2"],
                &["windows-sys 0.52.0", "windows-sys 0.61.3"],
            ),
            [command("windows-sys@0.61.3", "0.61.2")]
        );
    }

    #[test]
    fn a_version_compatible_with_none_of_the_workspaces_is_left_alone() {
        assert_eq!(
            commands(
                &["major 1.0.0", "minor 0.2.0", "patch 0.0.2"],
                &["major 2.0.0", "minor 0.3.0", "patch 0.0.3"],
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn below_one_the_first_nonzero_part_decides_compatibility() {
        assert_eq!(
            commands(
                &["minor 0.2.0", "patch 0.0.2+new"],
                &["minor 0.2.9", "patch 0.0.2"]
            ),
            [
                command("minor@0.2.9", "0.2.0"),
                command("patch@0.0.2", "0.0.2+new"),
            ]
        );
    }

    #[test]
    fn a_pre_release_of_the_same_series_is_drift() {
        assert_eq!(
            commands(&["a 1.2.0"], &["a 1.2.0-rc.1"]),
            [command("a@1.2.0-rc.1", "1.2.0")]
        );
    }

    #[test]
    fn of_two_compatible_workspace_versions_the_highest_is_the_target() {
        assert_eq!(
            commands(&["a 1.10.0", "a 1.9.0"], &["a 1.2.0"]),
            [command("a@1.2.0", "1.10.0")]
        );
    }

    #[test]
    fn a_path_crate_is_updated_without_naming_a_version() {
        let drifted = drift(
            &path_entry("freminal-common 0.14.0-beta.2"),
            &path_entry("freminal-common 0.14.0-beta.1"),
        );
        let commands: Vec<String> = drifted.iter().map(ToString::to_string).collect();
        assert_eq!(
            commands,
            ["cargo update --manifest-path fuzz/Cargo.toml -p freminal-common@0.14.0-beta.1"]
        );
    }

    #[test]
    fn one_command_comes_first_for_all_the_path_crates() {
        let workspace = [path_entry("y 0.2.1"), path_entry("z 0.2.1")].concat();
        let fuzz = [path_entry("y 0.2.0"), path_entry("z 0.2.0")].concat();
        let text = message(&drift(
            &(workspace + &lockfile(&["a 1.1.0"])),
            &(fuzz + &lockfile(&["a 1.0.0"])),
        ));
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("cargo "))
            .collect();
        assert_eq!(
            lines,
            [
                "cargo update --manifest-path fuzz/Cargo.toml -p y@0.2.0".to_owned(),
                command("a@1.0.0", "1.1.0"),
            ]
        );
        assert!(
            text.contains("every path crate up to date: y, z."),
            "{text}"
        );
    }

    #[test]
    fn the_message_holds_each_command_on_a_line_of_its_own() {
        let drifted = drift(
            &lockfile(&["a 1.1.0", "b 1.1.0"]),
            &lockfile(&["a 1.0.0", "b 1.0.0"]),
        );
        let text = message(&drifted);
        for package in ["a@1.0.0", "b@1.0.0"] {
            let wanted = command(package, "1.1.0");
            assert!(text.lines().any(|line| line == wanted), "{text}");
        }
    }
}
