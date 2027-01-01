// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask prune-target`: delete superseded build units from `target/`.
//!
//! Cargo never collects `target/`. Every change of toolchain, dependency or
//! workspace version builds a new generation of units beside the old one, and
//! `cargo clean` cannot remove only the old ones.
//!
//! **Without `--delete` this still writes to `target/`.** It runs the same
//! builds the CI jobs run and deletes nothing, so it writes whatever cargo writes: lock
//! files, timestamps, and on an out-of-date tree the units themselves. That is
//! not an oversight. Stable cargo has no option that reports the live units
//! without building them, and guessing them from modification times would delete
//! the wrong ones. On a tree that was just built it takes seconds.
//!
//! A unit is deleted only when it belongs to a crate of this workspace and
//! cargo named a different unit of the same kind in this run. Everything else
//! is kept, including whatever cargo's output does not account for. A unit left
//! by a command outside the set can count as superseded; that costs a rebuild.

mod commands;
mod live_build;
mod units;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use cargo_metadata::MetadataCommand;
use clap::Args;
use color_eyre::{
    eyre::{ensure, Context},
    Result,
};
use duct::cmd;

use self::commands::{is_available, live_commands, LiveCommand, Skipped, Toolchain};
use self::live_build::{ensure_no_live_build, BuildLock};
use self::units::{classify, delete, scan, NamedUnits, Unit, Verdict};
use crate::{
    cross_cargo_command, rustdoc_env_denying_warnings, ExpressionExt as _, CROSS_CARGO_WINDOWS,
};

/// Arguments of `cargo xtask prune-target`.
#[derive(Clone, Debug, Args)]
pub struct PruneTargetArgs {
    /// Delete the superseded units instead of only reporting them
    #[arg(long)]
    pub delete: bool,
}

/// What to do with the superseded units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Report,
    Delete,
}

/// Run `cargo xtask prune-target`.
pub fn run(args: &PruneTargetArgs) -> Result<()> {
    let mode = if args.delete {
        Mode::Delete
    } else {
        Mode::Report
    };
    let (root, target) = locate_target()?;
    ensure_no_live_build(&root)?;

    let lockfile = root.join("Cargo.lock");
    let dependencies = fs::read(&lockfile).wrap_err("failed to read Cargo.lock")?;
    // The toolchain decides which generation is the live one.
    let version = cmd!("cargo", "--version").dir(&root).read()?;
    let (commands, skipped) = live_commands(is_available);
    println!("{}", describe_commands(&version, &commands, &skipped));
    let named = named_by(&commands, &target, |command| cargo_json(command, &root))?;

    if mode == Mode::Delete {
        // A build may have started, or finished, during the commands above.
        ensure_no_live_build(&root)?;
        ensure!(
            fs::read(&lockfile)? == dependencies,
            "nothing was deleted: Cargo.lock changed during the run"
        );
    }
    finish(&target, &named, mode)
}

/// Run every command with `run` and collect the units they name. The first
/// failure ends the run: an incomplete set would make live units look old.
fn named_by(
    commands: &[LiveCommand],
    target: &Path,
    run: impl Fn(&LiveCommand) -> Result<String>,
) -> Result<NamedUnits> {
    let mut named = NamedUnits::default();
    for command in commands {
        let json = run(command)
            .wrap_err_with(|| format!("nothing was deleted: `{}` failed", command.describe()))?;
        named.record(target, &json)?;
    }
    Ok(named)
}

/// Report the units and, in [`Mode::Delete`], delete the superseded ones.
fn finish(target: &Path, named: &NamedUnits, mode: Mode) -> Result<()> {
    // Held until the deletion is done, so that no build can start during it.
    let _lock = match mode {
        Mode::Report => None,
        Mode::Delete => Some(BuildLock::take(&target.join("debug"))?),
    };
    let units = scan(target)?;
    let verdicts = classify(&units, named);
    println!("{}", report(&units, &verdicts));
    match mode {
        Mode::Report => {
            println!(
                "Nothing was deleted. Run again with --delete to delete the superseded units."
            );
        }
        Mode::Delete => {
            let deleted = delete_superseded(target, &units, &verdicts)?;
            println!("Deleted {deleted} units.");
        }
    }
    Ok(())
}

/// The workspace root and its `target/`, both free of symbolic links.
///
/// Only `<root>/target` is accepted. With `CARGO_TARGET_DIR` or a configured
/// directory cargo would build somewhere else, perhaps in a directory shared
/// with other checkouts, so that is refused.
fn locate_target() -> Result<(PathBuf, PathBuf)> {
    let metadata = MetadataCommand::new()
        .no_deps()
        .exec()
        .wrap_err("cargo metadata failed")?;
    let root = metadata.workspace_root.as_std_path().canonicalize()?;
    let target = checked_target(&root, metadata.target_directory.as_std_path())?;
    Ok((root, target))
}

fn checked_target(root: &Path, configured: &Path) -> Result<PathBuf> {
    let expected = root.join("target");
    let real = configured
        .canonicalize()
        .wrap_err_with(|| format!("no build directory at {}", configured.display()))?;
    ensure!(
        real == expected,
        "the build directory is {}, not {}; only a worktree's own target/ is pruned",
        real.display(),
        expected.display()
    );
    Ok(expected)
}

/// Run one command and return the JSON it printed. Its progress and the
/// compiler's messages stay on stderr.
fn cargo_json(command: &LiveCommand, root: &Path) -> Result<String> {
    let expression = match command.toolchain {
        Toolchain::Default => cmd("cargo", &command.args),
        Toolchain::Rustdoc => {
            let (variable, flags) = rustdoc_env_denying_warnings(
                std::env::var("CARGO_ENCODED_RUSTDOCFLAGS").ok().as_deref(),
                std::env::var("RUSTDOCFLAGS").ok().as_deref(),
            );
            cmd("cargo", &command.args).env(variable, flags)
        }
        Toolchain::Windows => {
            let cargo = std::env::var(CROSS_CARGO_WINDOWS)?;
            cross_cargo_command(CROSS_CARGO_WINDOWS, &cargo, command.args.clone())?
        }
    };
    let output = expression.dir(root).stdout_capture().run_with_trace()?;
    String::from_utf8(output.stdout).wrap_err("cargo printed something that is not UTF-8")
}

/// Delete every superseded unit and return how many there were.
fn delete_superseded(target: &Path, units: &[Unit], verdicts: &[Verdict]) -> Result<usize> {
    let mut deleted = 0;
    for (unit, verdict) in units.iter().zip(verdicts) {
        if *verdict == Verdict::Superseded {
            delete(target, &unit.id)
                .wrap_err_with(|| format!("stopped after deleting {deleted} units"))?;
            deleted += 1;
        }
    }
    Ok(deleted)
}

/// The commands that define "live" in this run, and the ones left out.
fn describe_commands(version: &str, commands: &[LiveCommand], skipped: &[Skipped]) -> String {
    let mut text = format!("Live means built by one of these commands with {version}:\n");
    for command in commands {
        let _ = writeln!(text, "  {}", command.describe());
    }
    for Skipped { what, missing } in skipped {
        let _ = writeln!(text, "  (skipped {what}: {missing} is not available here)");
    }
    text.push_str(
        "Units left by other commands, such as an editor's `cargo check` or a skipped group,\n\
         can count as superseded. Deleting one costs a rebuild.\n",
    );
    text
}

/// Units and bytes of one verdict.
#[derive(Clone, Copy, Debug, Default)]
struct Tally {
    units: usize,
    bytes: u64,
}

impl Tally {
    const fn add(&mut self, bytes: u64) {
        self.units += 1;
        self.bytes += bytes;
    }
}

/// The verdicts of one crate, or of all of them.
#[derive(Clone, Copy, Debug, Default)]
struct Row {
    superseded: Tally,
    live: Tally,
    unmatched: Tally,
}

impl Row {
    const fn add(&mut self, verdict: Verdict, bytes: u64) {
        match verdict {
            Verdict::Superseded => self.superseded.add(bytes),
            Verdict::Named => self.live.add(bytes),
            Verdict::Unmatched => self.unmatched.add(bytes),
        }
    }
}

/// A table of superseded against kept units, by crate, with the totals last.
fn report(units: &[Unit], verdicts: &[Verdict]) -> String {
    let mut rows: BTreeMap<&str, Row> = BTreeMap::new();
    let mut total = Row::default();
    for (unit, verdict) in units.iter().zip(verdicts) {
        rows.entry(&unit.id.krate)
            .or_default()
            .add(*verdict, unit.bytes);
        total.add(*verdict, unit.bytes);
    }
    let mut text = format!(
        "{:<28}{:>20}{:>20}{:>20}\n",
        "", "superseded", "live", "kept, not matched"
    );
    for (name, row) in rows.into_iter().chain([("total", total)]) {
        let _ = writeln!(
            text,
            "{name:<28}{}{}{}",
            cell(row.superseded),
            cell(row.live),
            cell(row.unmatched)
        );
    }
    text
}

fn cell(tally: Tally) -> String {
    format!("{:>8}{:>12}", tally.units, human_size(tally.bytes))
}

/// A size in decimal units with one digit after the point.
fn human_size(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1_000_000_000, "GB"), (1_000_000, "MB"), (1_000, "kB")];
    for (size, name) in UNITS {
        if bytes >= size {
            return format!("{}.{} {name}", bytes / size, bytes % size / (size / 10));
        }
    }
    format!("{bytes} B")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_quickly() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1_999), "1.9 kB");
        assert_eq!(human_size(126_000_000), "126.0 MB");
        assert_eq!(human_size(214_400_000_000), "214.4 GB");
    }

    #[test]
    fn only_the_worktrees_own_target_is_accepted() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("target/notes")).unwrap();
        assert_eq!(
            checked_target(&root, &root.join("target")).unwrap(),
            root.join("target")
        );
        for other in ["target/notes", "", "missing"] {
            assert!(checked_target(&root, &root.join(other)).is_err(), "{other}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_target_is_refused() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir(root.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere"), root.join("target")).unwrap();
        assert!(checked_target(&root, &root.join("target")).is_err());
    }

    /// A `target/` with a named unit, an old generation of it and cargo's lock.
    fn two_generations() -> (tempfile::TempDir, PathBuf, [PathBuf; 2], NamedUnits) {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let target = dir.path().canonicalize().unwrap().join("target");
        let units = ["aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb"]
            .map(|hash| target.join("debug/build/xtask").join(hash));
        for unit in &units {
            fs::create_dir_all(unit.join("fingerprint")).unwrap();
            fs::create_dir_all(unit.join("out")).unwrap();
            fs::write(unit.join("out/xtask"), "x").unwrap();
            fs::write(
                unit.join("fingerprint/bin-xtask.json"),
                r#"{"features":"[]","profile":1,"target":2,"path":3,"compile_kind":0}"#,
            )
            .unwrap();
        }
        fs::write(target.join("debug/.cargo-lock"), "").unwrap();
        let mut named = NamedUnits::default();
        let json = serde_json::json!({ "executable": units[0].join("out/xtask") });
        named.record(&target, &json.to_string()).unwrap();
        (dir, target, units, named)
    }

    #[test]
    fn reporting_deletes_nothing() {
        let (_dir, target, units, named) = two_generations();
        finish(&target, &named, Mode::Report).unwrap();
        assert!(units.iter().all(|unit| unit.exists()));
    }

    #[test]
    fn deleting_removes_only_the_superseded_unit() {
        let (_dir, target, [live, old], named) = two_generations();
        finish(&target, &named, Mode::Delete).unwrap();
        assert!(live.join("out/xtask").exists());
        assert!(!old.exists());
    }

    #[test]
    fn a_directory_that_is_not_cargos_survives_a_delete() {
        let (_dir, target, [_, old], named) = two_generations();
        let unit = "debug/build/xtask/bbbbbbbbbbbbbbbb";
        let kept = [
            target.join("notes/plan.txt"),
            // Shaped like the unit that is deleted, but not where cargo puts it.
            target.join("notes").join(unit).join("out/xtask"),
            target.join("debug/build/notes/plan.txt"),
            target.join("debug/build/xtask/notes/plan.txt"),
        ];
        for file in &kept {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "keep").unwrap();
        }
        finish(&target, &named, Mode::Delete).unwrap();
        assert!(!old.exists(), "the superseded unit is deleted");
        for file in &kept {
            assert_eq!(fs::read_to_string(file).unwrap(), "keep");
        }
    }

    #[test]
    fn nothing_is_deleted_while_a_build_holds_the_lock() {
        let (_dir, target, units, named) = two_generations();
        let build = fs::File::open(target.join("debug/.cargo-lock")).unwrap();
        build.lock().unwrap();
        assert!(finish(&target, &named, Mode::Delete).is_err());
        assert!(units.iter().all(|unit| unit.exists()));
    }

    #[test]
    fn a_failing_command_ends_the_run() {
        let (commands, _) = live_commands(|_| false);
        let ran = std::cell::Cell::new(0);
        let result = named_by(&commands, Path::new("/t"), |_| {
            ran.set(ran.get() + 1);
            if ran.get() == 2 {
                color_eyre::eyre::bail!("does not compile");
            }
            Ok(String::new())
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("nothing was deleted"), "{error}");
        assert_eq!(ran.get(), 2);
    }

    #[test]
    fn the_command_set_is_printed_with_what_was_skipped() {
        let (commands, skipped) = live_commands(|_| false);
        let text = describe_commands("cargo 1.2.3", &commands, &skipped);
        assert!(text.contains("cargo 1.2.3"), "{text}");
        assert!(text.contains("  cargo build -p xtask\n"), "{text}");
        assert!(text.contains("skipped the Windows check"), "{text}");
    }
}
