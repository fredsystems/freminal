// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which fuzz targets count the work the code under test does or link the GUI
//! crate, and what that needs of the build and of the process.
//!
//! A counted target reads LLVM's live profile counters from a mapped file (see
//! `fuzz/src/work.rs`). It panics unless it was built with [`BUILD_FLAGS`] and
//! started with [`PROFILE_ENV`] naming a file with `%p` and `%c` in it. Only
//! counted targets are built that way, under a target directory of their own so
//! the two kinds of build do not rebuild each other.
//!
//! A built binary travels as a [`FuzzBinary`], which carries how it was built,
//! and whoever starts it takes a [`CounterFile`] from it for the variable.

use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
};

use color_eyre::{eyre::Context, Result};
use tempfile::TempDir;

use super::sandbox::Sandbox;

/// The targets that count work: those whose harness starts the counter.
const COUNTED_TARGETS: [&str; 3] = ["consumer_work", "hint_targets", "terminal_state"];

/// The targets that link the GUI crate: those the fuzz crate's manifest builds
/// only with [`GUI_FEATURE`].
const GUI_TARGETS: [&str; 1] = ["consumer_work"];

/// The feature of the fuzz crate that links the GUI crate.
const GUI_FEATURE: &str = "gui";

/// The compiler flags a counted build needs.
const BUILD_FLAGS: [&str; 2] = [
    "-Cinstrument-coverage",
    "-Cllvm-args=-runtime-counter-relocation",
];

/// The integration test of the fuzz crate that counts work: each consumer of
/// terminal state over growing content.
pub(super) const SCALING_TEST: &str = "scaling";

/// The variable the profile runtime takes its file name from.
pub(super) const PROFILE_ENV: &str = "LLVM_PROFILE_FILE";

/// The counter file's name: `%p` is the process ID, `%c` asks for counters that
/// are kept up to date in the file while the process runs.
const COUNTER_FILE_NAME: &str = "freminal-work-%p%c.profraw";

/// [`COUNTER_FILE_NAME`] in `/tmp`, which bubblewrap replaces with a private
/// tmpfs that goes away with the process.
const TMP_COUNTER_FILE: &str = "/tmp/freminal-work-%p%c.profraw";

/// The start of the name of the private directory an unsandboxed run keeps its
/// counter files in.
const COUNTER_DIR_PREFIX: &str = "freminal-work-";

/// How a fuzz target is built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BuildKind {
    /// As `cargo fuzz build` builds it.
    Plain,
    /// With the counters a work assertion reads.
    Counted,
}

impl BuildKind {
    /// How `target` is built and run.
    pub(super) fn of(target: &str) -> Self {
        if COUNTED_TARGETS.contains(&target) {
            Self::Counted
        } else {
            Self::Plain
        }
    }

    /// The cargo target directory of this kind of build, relative to the
    /// workspace root, with `/` separators.
    pub(super) const fn target_dir(self) -> &'static str {
        match self {
            Self::Plain => "fuzz/target",
            Self::Counted => "fuzz/target/counted",
        }
    }

    /// [`Self::target_dir`] in the workspace at `root`, with the separators of
    /// the platform.
    pub(super) fn target_path(self, root: &Path) -> PathBuf {
        self.target_dir()
            .split('/')
            .fold(root.to_path_buf(), |path, component| path.join(component))
    }

    /// What goes in front of the binary's path in a command a person runs by
    /// hand.
    pub(super) fn command_prefix(self) -> String {
        match self {
            Self::Plain => String::new(),
            Self::Counted => format!("{PROFILE_ENV}='{TMP_COUNTER_FILE}' "),
        }
    }
}

/// What of the workspace a fuzz target links.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Linkage {
    /// The terminal's own crates, as every target does.
    Terminal,
    /// The GUI crate as well. It is large, so only the targets that call into
    /// it are built with it.
    Gui,
}

impl Linkage {
    /// What `target` links.
    pub(super) fn of(target: &str) -> Self {
        if GUI_TARGETS.contains(&target) {
            Self::Gui
        } else {
            Self::Terminal
        }
    }

    /// The arguments to `cargo` that make this linkage buildable.
    const fn feature_args(self) -> &'static [&'static str] {
        match self {
            Self::Terminal => &[],
            Self::Gui => &["--features", GUI_FEATURE],
        }
    }
}

/// One `cargo fuzz build` to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Build<'a> {
    /// The target to build, or every target when `None`.
    pub(super) target: Option<&'a str>,
    /// How to build it.
    pub(super) kind: BuildKind,
}

impl Build<'_> {
    /// The arguments to `cargo` for this build in the workspace at `root`.
    pub(super) fn cargo_args(&self, root: &Path) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec!["fuzz".into(), "build".into()];
        args.extend(self.target.map(OsString::from));
        if let Some(target) = self.target {
            args.extend(
                Linkage::of(target)
                    .feature_args()
                    .iter()
                    .map(OsString::from),
            );
        }
        if self.kind == BuildKind::Counted {
            args.push("--target-dir".into());
            args.push(self.kind.target_path(root).into_os_string());
        }
        args
    }

    /// The `RUSTFLAGS` to build with, given the caller's: `None` leaves the
    /// environment as it is, otherwise the caller's flags are kept and the
    /// counting flags follow them.
    pub(super) fn rustflags(&self, existing: Option<&OsStr>) -> Option<OsString> {
        if self.kind == BuildKind::Plain {
            return None;
        }
        let ours = BUILD_FLAGS.join(" ");
        Some(match existing {
            Some(previous) if !previous.is_empty() => {
                let mut flags = previous.to_owned();
                flags.push(" ");
                flags.push(ours);
                flags
            }
            _ => ours.into(),
        })
    }
}

/// The builds that make `requested` runnable, or every one of `targets` when
/// `requested` is `None`.
///
/// Asking for every target builds them all plain and then, by name, each one
/// that is counted or links the GUI: the counted build is the one that gets
/// run, and the build of every target passes over those whose feature is off.
pub(super) fn builds<'a>(targets: &'a [String], requested: Option<&'a str>) -> Vec<Build<'a>> {
    requested.map_or_else(
        || {
            let by_name = targets
                .iter()
                .map(String::as_str)
                .filter(|target| {
                    BuildKind::of(target) != BuildKind::Plain
                        || Linkage::of(target) != Linkage::Terminal
                })
                .map(|target| Build {
                    target: Some(target),
                    kind: BuildKind::of(target),
                });
            std::iter::once(Build {
                target: None,
                kind: BuildKind::Plain,
            })
            .chain(by_name)
            .collect()
        },
        |target| {
            vec![Build {
                target: Some(target),
                kind: BuildKind::of(target),
            }]
        },
    )
}

/// The arguments to `cargo`, run in `fuzz/`, that build and run
/// [`SCALING_TEST`] for `host_triple` in the workspace at `root`.
///
/// It is built as a counted target is, but released without sanitizers, and in
/// its own directory under the counted one, because its flags differ and each
/// build would replace the other's artifacts. `--target` keeps the counting
/// flags off build scripts and procedural macros, which would otherwise write
/// counter files of their own.
pub(super) fn scaling_test_args(root: &Path, host_triple: &str) -> Vec<OsString> {
    let directory = BuildKind::Counted.target_path(root).join(SCALING_TEST);
    vec![
        "test".into(),
        "--release".into(),
        "--target".into(),
        host_triple.into(),
        "--target-dir".into(),
        directory.into_os_string(),
        "--test".into(),
        SCALING_TEST.into(),
    ]
}

/// A built fuzz binary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FuzzBinary {
    /// Where it is.
    pub(super) path: PathBuf,
    /// How it was built, which decides what it has to be started with.
    pub(super) build: BuildKind,
}

/// Where the processes of one run of a binary keep their counters.
///
/// Holds the private directory of an unsandboxed counted run, and removes it
/// when dropped, so it goes away however the run ends. A counted target removes
/// its own file once open, but libFuzzer's fork-mode and merge parents never
/// open theirs.
#[derive(Debug)]
pub(super) struct CounterFile {
    /// The value of [`PROFILE_ENV`], when the binary is counted.
    pattern: Option<OsString>,
    /// The directory to remove.
    directory: Option<TempDir>,
}

impl CounterFile {
    /// Prepare for running a binary of kind `build` under `sandbox`.
    pub(super) fn prepare(build: BuildKind, sandbox: Sandbox) -> Result<Self> {
        Self::prepare_in(build, sandbox, &std::env::temp_dir())
    }

    /// [`Self::prepare`] with the system temporary directory given.
    fn prepare_in(build: BuildKind, sandbox: Sandbox, temp: &Path) -> Result<Self> {
        let (pattern, directory) = match (build, sandbox) {
            (BuildKind::Plain, _) => (None, None),
            (BuildKind::Counted, Sandbox::Bwrap) => (Some(TMP_COUNTER_FILE.into()), None),
            (BuildKind::Counted, Sandbox::None) => {
                let directory = private_dir(temp).wrap_err_with(|| {
                    format!(
                        "failed to create a directory for the work counters in {}",
                        temp.display()
                    )
                })?;
                let pattern = directory.path().join(COUNTER_FILE_NAME).into_os_string();
                (Some(pattern), Some(directory))
            }
        };
        Ok(Self { pattern, directory })
    }

    /// What to add to the process's environment, replacing inherited values.
    pub(super) fn env(&self) -> Option<(&'static str, OsString)> {
        self.pattern
            .as_ref()
            .map(|pattern| (PROFILE_ENV, pattern.clone()))
    }
}

impl Drop for CounterFile {
    fn drop(&mut self) {
        if let Some(directory) = self.directory.take() {
            let path = directory.path().to_owned();
            if let Err(err) = directory.close() {
                tracing::warn!("could not remove {}: {err}", path.display());
            }
        }
    }
}

/// A new directory in `parent` that only this user can use.
fn private_dir(parent: &Path) -> io::Result<TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(COUNTER_DIR_PREFIX);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder.tempdir_in(parent)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// The `fuzz/` directory of the tree being tested.
    fn fuzz_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../fuzz")
    }

    /// `components` under `root` as an argument. An argument is compared as
    /// text, so a literal with `/` in it would be wrong on Windows.
    fn path_arg(root: &Path, components: &[&str]) -> OsString {
        let mut path = root.to_path_buf();
        path.extend(components);
        path.into_os_string()
    }

    #[test]
    fn the_table_lists_exactly_the_harnesses_that_start_the_counter() {
        let mut counting: Vec<String> = fs::read_dir(fuzz_dir().join("fuzz_targets"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
            .filter(|path| {
                fs::read_to_string(path)
                    .unwrap()
                    .contains("Counting::start")
            })
            .map(|path| path.file_stem().unwrap().to_str().unwrap().to_owned())
            .collect();
        counting.sort();
        let mut listed = COUNTED_TARGETS.map(str::to_owned).to_vec();
        listed.sort();
        assert_eq!(counting, listed);
    }

    #[test]
    fn the_flags_and_the_variable_are_the_ones_the_harness_names() {
        let work = fs::read_to_string(fuzz_dir().join("src/work.rs")).unwrap();
        for literal in BUILD_FLAGS.into_iter().chain([PROFILE_ENV]) {
            assert!(work.contains(&format!("\"{literal}\"")), "{literal}");
        }
    }

    #[test]
    fn the_scaling_test_is_built_counted_in_a_directory_of_its_own() {
        let root = Path::new("/repo");
        assert_eq!(
            scaling_test_args(root, "x86_64-unknown-linux-gnu"),
            [
                OsString::from("test"),
                "--release".into(),
                "--target".into(),
                "x86_64-unknown-linux-gnu".into(),
                "--target-dir".into(),
                path_arg(root, &["fuzz", "target", "counted", "scaling"]),
                "--test".into(),
                "scaling".into(),
            ]
        );
    }

    #[test]
    fn the_scaling_test_is_declared_without_a_test_harness() {
        // The counters belong to the process, so no harness thread may run.
        let manifest = fs::read_to_string(fuzz_dir().join("Cargo.toml")).unwrap();
        let entry = manifest
            .split("[[")
            .find(|entry| entry.starts_with("test]]"))
            .unwrap();
        for line in [
            format!("name = \"{SCALING_TEST}\""),
            "harness = false".to_owned(),
        ] {
            assert!(entry.lines().any(|found| found == line), "{line}: {entry}");
        }
    }

    #[test]
    fn the_two_counter_file_names_agree() {
        assert_eq!(TMP_COUNTER_FILE, format!("/tmp/{COUNTER_FILE_NAME}"));
        assert!(COUNTER_FILE_NAME.starts_with(COUNTER_DIR_PREFIX));
    }

    #[test]
    fn only_listed_targets_are_counted() {
        assert_eq!(BuildKind::of("terminal_state"), BuildKind::Counted);
        for target in ["ansi_parser", "terminal_state_host_media", "terminal"] {
            assert_eq!(BuildKind::of(target), BuildKind::Plain, "{target}");
        }
    }

    #[test]
    fn every_target_is_built_plain_then_each_counted_one_again() {
        let targets = ["ansi_parser", "terminal_state"].map(str::to_owned);
        let plain_all = Build {
            target: None,
            kind: BuildKind::Plain,
        };
        let counted = Build {
            target: Some("terminal_state"),
            kind: BuildKind::Counted,
        };
        assert_eq!(builds(&targets, None), [plain_all, counted]);
        assert_eq!(builds(&targets, Some("terminal_state")), [counted]);
        assert_eq!(
            builds(&targets, Some("ansi_parser")),
            [Build {
                target: Some("ansi_parser"),
                kind: BuildKind::Plain,
            }]
        );
    }

    #[test]
    fn only_a_counted_build_gets_a_target_directory_of_its_own() {
        let root = Path::new("/repo");
        let plain = Build {
            target: None,
            kind: BuildKind::Plain,
        };
        assert_eq!(plain.cargo_args(root), ["fuzz", "build"]);
        let counted = Build {
            target: Some("terminal_state"),
            kind: BuildKind::Counted,
        };
        assert_eq!(
            counted.cargo_args(root),
            [
                OsString::from("fuzz"),
                "build".into(),
                "terminal_state".into(),
                "--target-dir".into(),
                path_arg(root, &["fuzz", "target", "counted"]),
            ]
        );
    }

    #[test]
    fn a_gui_target_is_built_with_the_feature() {
        let root = Path::new("/repo");
        let build = Build {
            target: Some("consumer_work"),
            kind: BuildKind::of("consumer_work"),
        };
        assert_eq!(
            build.cargo_args(root),
            [
                OsString::from("fuzz"),
                "build".into(),
                "consumer_work".into(),
                "--features".into(),
                "gui".into(),
                "--target-dir".into(),
                path_arg(root, &["fuzz", "target", "counted"]),
            ]
        );
        let targets = ["ansi_parser", "consumer_work"].map(str::to_owned);
        assert_eq!(builds(&targets, None)[1..], [build]);
        assert_eq!(builds(&targets, Some("consumer_work")), [build]);
        assert_eq!(Linkage::of("terminal_state"), Linkage::Terminal);
    }

    #[test]
    fn the_gui_targets_are_those_the_manifest_requires_the_feature_for() {
        let manifest = fs::read_to_string(fuzz_dir().join("Cargo.toml")).unwrap();
        let required = format!("required-features = [\"{GUI_FEATURE}\"]");
        let mut declared: Vec<&str> = manifest
            .split("[[")
            .filter(|entry| entry.starts_with("bin]]"))
            .filter(|entry| entry.lines().any(|line| line == required))
            .map(|entry| {
                entry
                    .lines()
                    .find_map(|line| line.strip_prefix("name = \""))
                    .and_then(|name| name.strip_suffix('"'))
                    .unwrap()
            })
            .collect();
        declared.sort_unstable();
        assert_eq!(declared, GUI_TARGETS);
    }

    #[test]
    fn counting_flags_follow_the_callers_and_never_replace_them() {
        let counted = Build {
            target: Some("terminal_state"),
            kind: BuildKind::Counted,
        };
        let ours = "-Cinstrument-coverage -Cllvm-args=-runtime-counter-relocation";
        for none in [None, Some(OsStr::new(""))] {
            assert_eq!(counted.rustflags(none), Some(ours.into()));
        }
        assert_eq!(
            counted.rustflags(Some(OsStr::new("-Dwarnings -Cdebuginfo=1"))),
            Some(format!("-Dwarnings -Cdebuginfo=1 {ours}").into())
        );
        let plain = Build {
            target: None,
            kind: BuildKind::Plain,
        };
        assert_eq!(plain.rustflags(None), None);
        assert_eq!(plain.rustflags(Some(OsStr::new("-Dwarnings"))), None);
    }

    #[test]
    fn a_plain_binary_is_given_nothing() {
        let temp = freminal_common::test_temp::tempdir().unwrap();
        for sandbox in [Sandbox::Bwrap, Sandbox::None] {
            let counter = CounterFile::prepare_in(BuildKind::Plain, sandbox, temp.path()).unwrap();
            assert_eq!(counter.env(), None);
        }
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
        assert_eq!(BuildKind::Plain.command_prefix(), "");
    }

    #[test]
    fn under_bubblewrap_the_counter_file_is_in_the_private_tmp() {
        let temp = freminal_common::test_temp::tempdir().unwrap();
        let counter =
            CounterFile::prepare_in(BuildKind::Counted, Sandbox::Bwrap, temp.path()).unwrap();
        assert_eq!(
            counter.env(),
            Some((PROFILE_ENV, "/tmp/freminal-work-%p%c.profraw".into()))
        );
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    }

    #[test]
    fn without_a_sandbox_the_counter_files_get_a_directory_that_is_removed() {
        let temp = freminal_common::test_temp::tempdir().unwrap();
        let counter =
            CounterFile::prepare_in(BuildKind::Counted, Sandbox::None, temp.path()).unwrap();
        let (name, value) = counter.env().unwrap();
        assert_eq!(name, PROFILE_ENV);
        let pattern = PathBuf::from(value);
        assert_eq!(pattern.file_name().unwrap(), COUNTER_FILE_NAME);
        let directory = pattern.parent().unwrap().to_owned();
        assert_eq!(directory.parent().unwrap(), temp.path());
        assert!(directory.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&directory).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        // A file left by a process that never opened its counters.
        fs::write(directory.join("freminal-work-1.profraw"), "x").unwrap();
        drop(counter);
        assert!(!directory.exists());
    }

    #[test]
    fn a_directory_that_cannot_be_created_is_an_error() {
        let temp = freminal_common::test_temp::tempdir().unwrap();
        let missing = temp.path().join("missing");
        let err = CounterFile::prepare_in(BuildKind::Counted, Sandbox::None, &missing).unwrap_err();
        assert!(err.to_string().contains("work counters"), "{err}");
    }
}
