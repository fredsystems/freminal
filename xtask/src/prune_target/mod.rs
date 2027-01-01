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
//! builds most CI jobs run and deletes nothing, so it writes whatever cargo writes: lock
//! files, timestamps, and on an out-of-date tree the units themselves. That is
//! not an oversight. Stable cargo has no option that reports the live units
//! without building them, and guessing them from modification times would delete
//! the wrong ones. On a tree that was just built it takes seconds.
//!
//! `--only-when-warm` guarantees that a run never turns into a full build: it
//! stops cargo at the first crate that has to be compiled, and deletes nothing.
//! (`cargo xtask` itself may still have to compile `xtask` before this starts.)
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
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use cargo_metadata::MetadataCommand;
use clap::Args;
use color_eyre::{
    eyre::{ensure, eyre, Context},
    Result,
};
use duct::cmd;

use self::commands::{is_available, live_commands, LiveCommand, Skipped, Toolchain};
use self::live_build::{ensure_no_live_build, BuildLock};
use self::units::{classify, delete, scan, NamedUnits, Unit, Verdict};
use crate::{
    cross_cargo_command, record_cmdline, rustdoc_env_denying_warnings,
    wayland_test::{kill_process_group, own_process_group},
    ExpressionExt as _, CROSS_CARGO_WINDOWS,
};

/// Arguments of `cargo xtask prune-target`.
#[derive(Clone, Debug, Args)]
pub struct PruneTargetArgs {
    /// Delete the superseded units instead of only reporting them
    #[arg(long)]
    pub delete: bool,

    /// Stop, deleting nothing, if cargo has to compile anything
    ///
    /// Guarantees that an unattended run never starts a full build, which takes
    /// minutes on a tree that is out of date. Cargo is stopped as soon as it
    /// has compiled one crate, and the run says that it declined. Such a tree
    /// is not being built in, so it is not gaining old units either.
    #[arg(long)]
    pub only_when_warm: bool,
}

/// What to do with the superseded units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Report,
    Delete,
}

/// What to do when cargo has to compile something to report the live units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColdTree {
    Build,
    Decline,
}

/// What one cargo command did.
#[derive(Clone, Debug, PartialEq, Eq)]
enum CargoRun {
    /// It finished and printed this JSON.
    Finished(String),
    /// It was stopped after compiling this crate; see [`ColdTree::Decline`].
    Stopped { compiled: String },
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Outcome {
    Reported,
    NothingToDelete,
    Deleted(usize),
    /// The tree was not up to date, and [`ColdTree::Decline`] was asked for.
    Declined {
        command: String,
        compiled: String,
    },
}

impl Outcome {
    /// The last thing printed. A run that declined must never read like one
    /// that found nothing to delete.
    fn message(&self) -> String {
        match self {
            Self::Reported => {
                "Nothing was deleted. Run again with --delete to delete the superseded units."
                    .to_owned()
            }
            Self::NothingToDelete => "Nothing to delete: no unit is superseded.".to_owned(),
            Self::Deleted(units) => format!("Deleted {units} units."),
            Self::Declined { command, compiled } => format!(
                "Declined: the tree is not up to date. Nothing was deleted, and the superseded \
                 units were not counted.\n`{command}` had to compile {compiled}, so cargo was \
                 stopped.\nRun without --only-when-warm to build everything first."
            ),
        }
    }
}

/// Run `cargo xtask prune-target`.
pub fn run(args: &PruneTargetArgs) -> Result<()> {
    // `main` prints only the outermost message, which would hide the cause.
    prune(args).map_err(|error| eyre!("{error:#}"))
}

fn prune(args: &PruneTargetArgs) -> Result<()> {
    let mode = if args.delete {
        Mode::Delete
    } else {
        Mode::Report
    };
    let cold_tree = if args.only_when_warm {
        ColdTree::Decline
    } else {
        ColdTree::Build
    };
    let (root, target) = locate_target()?;
    ensure_no_live_build(&root)?;

    let lockfile = root.join("Cargo.lock");
    let dependencies = fs::read(&lockfile).wrap_err("failed to read Cargo.lock")?;
    // The toolchain decides which generation is the live one.
    let version = cmd!("cargo", "--version").dir(&root).read()?;
    let (commands, skipped) = live_commands(is_available);
    println!("{}", describe_commands(&version, &commands, &skipped));

    let run_command = |command: &LiveCommand| run_cargo(command, &root, cold_tree);
    let outcome = match named_by(&commands, &target, run_command)? {
        Live::Declined { command, compiled } => Outcome::Declined { command, compiled },
        Live::Known(named) => {
            if cold_tree == ColdTree::Decline {
                println!("The tree is up to date: cargo compiled nothing.\n");
            }
            // A build may have started, or finished, during the commands above.
            let still_valid = || {
                ensure_no_live_build(&root)?;
                ensure!(
                    fs::read(&lockfile)? == dependencies,
                    "nothing was deleted: Cargo.lock changed during the run"
                );
                Ok(())
            };
            finish(&target, &named, mode, still_valid)?
        }
    };
    println!("{}", outcome.message());
    Ok(())
}

/// The live units, or why they are not known.
#[derive(Debug)]
enum Live {
    Known(NamedUnits),
    /// A command was stopped; see [`CargoRun::Stopped`].
    Declined {
        command: String,
        compiled: String,
    },
}

/// Run every command with `run` and collect the units they name. The first
/// failure ends the run: an incomplete set would make live units look old. For
/// the same reason a command that was stopped leaves no set at all.
fn named_by(
    commands: &[LiveCommand],
    target: &Path,
    run: impl Fn(&LiveCommand) -> Result<CargoRun>,
) -> Result<Live> {
    let mut named = NamedUnits::default();
    for command in commands {
        let result = run(command)
            .wrap_err_with(|| format!("nothing was deleted: `{}` failed", command.describe()))?;
        match result {
            CargoRun::Finished(json) => named.record(target, &json)?,
            CargoRun::Stopped { compiled } => {
                return Ok(Live::Declined {
                    command: command.describe(),
                    compiled,
                })
            }
        }
    }
    Ok(Live::Known(named))
}

/// Report the units and, in [`Mode::Delete`], delete the superseded ones.
///
/// `still_valid` is asked before a deletion, once no build can start any more,
/// whether `named` still describes the tree.
fn finish(
    target: &Path,
    named: &NamedUnits,
    mode: Mode,
    still_valid: impl FnOnce() -> Result<()>,
) -> Result<Outcome> {
    // Held until the deletion is done, so that no build can start during it.
    let _lock = match mode {
        Mode::Report => None,
        Mode::Delete => {
            let lock = BuildLock::take(&target.join("debug"))?;
            still_valid()?;
            Some(lock)
        }
    };
    let units = scan(target)?;
    let verdicts = classify(&units, named);
    println!("{}", report(&units, &verdicts));
    Ok(match mode {
        Mode::Report => Outcome::Reported,
        Mode::Delete => match delete_superseded(target, &units, &verdicts)? {
            0 => Outcome::NothingToDelete,
            deleted => Outcome::Deleted(deleted),
        },
    })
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

/// Run one command. Its progress and the compiler's messages stay on stderr.
fn run_cargo(command: &LiveCommand, root: &Path, cold_tree: ColdTree) -> Result<CargoRun> {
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
    let expression = expression.dir(root);
    match cold_tree {
        ColdTree::Build => {
            let output = expression.stdout_capture().run_with_trace()?;
            String::from_utf8(output.stdout)
                .map(CargoRun::Finished)
                .wrap_err("cargo printed something that is not UTF-8")
        }
        ColdTree::Decline => run_until_compiled(&expression),
    }
}

/// Run a cargo command, but stop it as soon as it has compiled something.
///
/// Waiting for it to end and looking afterwards would be too late: the long
/// build would already have run.
fn run_until_compiled(expression: &duct::Expression) -> Result<CargoRun> {
    let (traced, _) = record_cmdline(expression, |cmdline| {
        tracing::info!("running command: {cmdline:?}");
    });
    // `cargo clippy` runs a second cargo, which would carry on building if only
    // the first were stopped, so they get a process group to stop together. An
    // interrupt at the terminal does not reach that group, but it ends this
    // process, and cargo then fails at its next message for want of a reader.
    let reader = traced
        .before_spawn(|command| {
            own_process_group(command);
            Ok(())
        })
        .reader()?;
    let result = read_until_compiled(BufReader::new(&reader));
    // Whatever ended the reading, an error included, leaves no build behind. A
    // process that has already been waited for is not signalled: its id may
    // belong to another one by now.
    if !matches!(result, Ok(CargoRun::Finished(_))) && matches!(reader.try_wait(), Ok(None)) {
        for pid in reader.pids() {
            kill_process_group(pid);
        }
        reader.kill()?;
    }
    result
}

/// Read cargo's JSON up to its end, or up to the first artefact that was not
/// already up to date.
fn read_until_compiled(output: impl BufRead) -> Result<CargoRun> {
    let mut json = String::new();
    for line in output.lines() {
        let line = line?;
        if line.starts_with('{') {
            let message: serde_json::Value =
                serde_json::from_str(&line).wrap_err("cargo printed a malformed JSON message")?;
            if message["fresh"].as_bool() == Some(false) {
                let name = message["target"]["name"].as_str().unwrap_or("a crate");
                return Ok(CargoRun::Stopped {
                    compiled: name.to_owned(),
                });
            }
        }
        json.push_str(&line);
        json.push('\n');
    }
    Ok(CargoRun::Finished(json))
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
        let outcome = finish(&target, &named, Mode::Report, || Ok(())).unwrap();
        assert_eq!(outcome, Outcome::Reported);
        assert!(units.iter().all(|unit| unit.exists()));
    }

    #[test]
    fn deleting_removes_only_the_superseded_unit() {
        let (_dir, target, [live, old], named) = two_generations();
        let outcome = finish(&target, &named, Mode::Delete, || Ok(())).unwrap();
        assert_eq!(outcome, Outcome::Deleted(1));
        assert!(live.join("out/xtask").exists());
        assert!(!old.exists());
        // Again, with nothing left to delete.
        let outcome = finish(&target, &named, Mode::Delete, || Ok(())).unwrap();
        assert_eq!(outcome, Outcome::NothingToDelete);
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
        finish(&target, &named, Mode::Delete, || Ok(())).unwrap();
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
        assert!(finish(&target, &named, Mode::Delete, || Ok(())).is_err());
        assert!(units.iter().all(|unit| unit.exists()));
    }

    #[test]
    fn nothing_is_deleted_when_the_tree_changed_meanwhile() {
        let (_dir, target, units, named) = two_generations();
        let result = finish(&target, &named, Mode::Delete, || {
            color_eyre::eyre::bail!("Cargo.lock changed")
        });
        assert!(result.is_err());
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
            Ok(CargoRun::Finished(String::new()))
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("nothing was deleted"), "{error}");
        assert_eq!(ran.get(), 2);
    }

    /// Cargo's JSON for the live unit of [`two_generations`].
    fn artefact(live: &Path, fresh: bool) -> String {
        let json = serde_json::json!({
            "reason": "compiler-artifact", "target": {"name": "xtask"},
            "executable": live.join("out/xtask"), "fresh": fresh,
        });
        format!("{json}\n")
    }

    /// Every step of a `--delete --only-when-warm` run, with `output` standing
    /// in for what each cargo command prints.
    fn delete_when_warm(target: &Path, output: &str) -> Outcome {
        let (commands, _) = live_commands(|_| false);
        match named_by(&commands, target, |_| {
            read_until_compiled(output.as_bytes())
        })
        .unwrap()
        {
            Live::Known(named) => finish(target, &named, Mode::Delete, || Ok(())).unwrap(),
            Live::Declined { command, compiled } => Outcome::Declined { command, compiled },
        }
    }

    #[test]
    fn a_warm_tree_is_pruned_and_a_cold_one_is_declined() {
        let (_dir, target, [live, old], _) = two_generations();
        let outcome = delete_when_warm(&target, &artefact(&live, false));
        assert_eq!(
            outcome,
            Outcome::Declined {
                command: "cargo build -p xtask".to_owned(),
                compiled: "xtask".to_owned(),
            }
        );
        assert!(old.exists(), "a cold tree loses nothing");

        let outcome = delete_when_warm(&target, &artefact(&live, true));
        assert_eq!(outcome, Outcome::Deleted(1));
        assert!(!old.exists());
        assert!(live.exists());
    }

    #[test]
    fn nothing_after_the_first_compiled_artefact_is_read() {
        let output = format!(
            "{}{}not read: {{",
            artefact(Path::new("/a"), true),
            artefact(Path::new("/b"), false)
        );
        let mut rest = output.as_bytes();
        let result = read_until_compiled(&mut rest).unwrap();
        assert!(matches!(result, CargoRun::Stopped { .. }));
        assert_eq!(rest, b"not read: {");
    }

    #[test]
    fn declining_does_not_read_like_having_nothing_to_delete() {
        let declined = Outcome::Declined {
            command: "cargo build -p xtask".to_owned(),
            compiled: "serde".to_owned(),
        }
        .message();
        for part in [
            "Declined",
            "not up to date",
            "compile serde",
            "Nothing was deleted",
        ] {
            assert!(declined.contains(part), "{declined}");
        }
        let nothing = Outcome::NothingToDelete.message();
        assert!(nothing.contains("no unit is superseded"), "{nothing}");
        assert!(!nothing.contains("Declined"), "{nothing}");
    }

    /// A command that prints `line` and then keeps running, through a second
    /// process, is stopped at once, and so is that process.
    ///
    /// The second process holds the write end of a pipe, so the pipe ends when
    /// it does. That needs neither its id nor anyone to reap it.
    #[cfg(unix)]
    fn assert_stopped_with_everything_it_started(line: &str) -> Result<CargoRun> {
        use std::io::Read as _;
        let (mut pipe, held) = std::io::pipe().unwrap();
        let script = r#"sleep 60 & printf '%s\n' "$1"; wait"#;
        let started = std::time::Instant::now();
        let expression = cmd!("sh", "-c", script, "sh", line).stderr_file(held);
        let result = run_until_compiled(&expression);
        // It holds the write end as well.
        drop(expression);
        pipe.read_to_end(&mut Vec::new()).unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(50));
        result
    }

    #[cfg(unix)]
    #[test]
    fn a_command_is_stopped_with_everything_it_started() {
        let line = artefact(Path::new("/a"), false);
        let result = assert_stopped_with_everything_it_started(line.trim_end()).unwrap();
        assert!(matches!(result, CargoRun::Stopped { .. }));
    }

    #[cfg(unix)]
    #[test]
    fn a_command_whose_output_is_not_understood_is_stopped_too() {
        assert!(assert_stopped_with_everything_it_started("{broken").is_err());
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
