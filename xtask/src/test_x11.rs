// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask test-x11`: run the live X11 clipboard test under a virtual
//! display.
//!
//! The test (`freminal-clipboard/tests/x11_clipboard.rs`) needs an X server,
//! because the behaviour it guards (the selection owner thread, INCR transfers,
//! the read limits and the manager handoff) exists only between real X clients.
//! `xvfb-run -a` provides a private server on a free display number, so nothing
//! here can reach the developer's own session, and tears it down afterwards.
//! The test gates itself on `FREMINAL_X11_TEST=1` and skips otherwise, so
//! `cargo xtask test` stays green without a display.
//!
//! The command must run in a dev shell that has `xvfb-run` on `PATH`
//! (`gl-pixel` or `wayland-test`).
//!
//! # Coverage
//!
//! With `--coverage` ([`CoverageMode::On`]) the test is instrumented by
//! `cargo llvm-cov`, in the same stages as `test-wayland --coverage` (the
//! stages, the profile cleaning and the report command are that module's), and
//! the run ends with an lcov report in `target/lcov-x11.info`. The build runs
//! first, outside the virtual display and without the gate, so the test only
//! skips; the run then executes the instrumented binary under `xvfb-run`. The
//! report is written only after a passing run.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

use color_eyre::{
    eyre::{bail, Context},
    Result,
};

use crate::wayland_test::{
    check_report, clean_profiles_command, discard_report, install_interrupt_flag, missing_tools,
    own_process_group, phases, report_command_to, root_command, run_bounded, wait_with_timeout,
    workspace_root, CoverageMode, Phase, BUILD_TIMEOUT, CLEAN_TIMEOUT, REPORT_TIMEOUT,
    TEST_TIMEOUT,
};

/// The package and test target of the live test.
const PACKAGE: &str = "freminal-clipboard";
const TEST_TARGET: &str = "x11_clipboard";

/// The lcov report of the live run, relative to the workspace root, one path
/// component at a time.
const LCOV_PATH: [&str; 2] = ["target", "lcov-x11.info"];

/// The program that provides the virtual display.
const XVFB_RUN: &str = "xvfb-run";

/// The variable that makes the live test run. Must match the gate in
/// `x11_clipboard.rs`, which requires exactly `1`.
const GATE: &str = "FREMINAL_X11_TEST";

/// The arguments of `xvfb-run`: a free display number (`-a`), then the test
/// command with the gate set, so the gate is only ever visible to the test.
fn xvfb_run_args() -> Vec<String> {
    let mut args: Vec<String> = ["-a", "env"].map(str::to_owned).into();
    args.push(format!("{GATE}=1"));
    args.extend(
        [
            "cargo",
            "nextest",
            "run",
            "-p",
            "freminal-clipboard",
            "--test",
            "x11_clipboard",
        ]
        .map(str::to_owned),
    );
    args
}

/// The `xvfb-run` command, started in the workspace `root`. With coverage it
/// runs the already built instrumented test (`cargo llvm-cov test
/// --no-report`), which does not recompile.
fn test_command(coverage: CoverageMode, root: &Path) -> Command {
    let mut command = Command::new(XVFB_RUN);
    match coverage {
        CoverageMode::Off => command.args(xvfb_run_args()),
        CoverageMode::On => command.args(["-a", "env"]).arg(format!("{GATE}=1")).args([
            "cargo",
            "llvm-cov",
            "test",
            "--no-report",
            "-p",
            PACKAGE,
            "--test",
            TEST_TARGET,
        ]),
    };
    command.current_dir(root);
    own_process_group(&mut command);
    command
}

/// The instrumented build of the test, run without the gate and outside any
/// display so the test only skips (`cargo llvm-cov test` has no `--no-run`).
fn build_command(root: &Path) -> Command {
    let mut command = root_command(root);
    command
        .args([
            "llvm-cov",
            "test",
            "--no-report",
            "-p",
            PACKAGE,
            "--test",
            TEST_TARGET,
        ])
        .env_remove(GATE);
    own_process_group(&mut command);
    command
}

/// Where the report of the live run is written, under `root`.
fn lcov_path(root: &Path) -> PathBuf {
    LCOV_PATH
        .iter()
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

/// Fails, naming the dev shells, unless `xvfb-run` is on `PATH`.
fn require_xvfb_run() -> Result<()> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    if missing_tools(&[XVFB_RUN], &path).is_empty() {
        return Ok(());
    }
    bail!(
        "`cargo xtask test-x11` needs `{XVFB_RUN}` on PATH, which the `gl-pixel` and \
         `wayland-test` dev shells provide. Run it as \
         `nix develop .#gl-pixel --command cargo xtask test-x11`."
    )
}

/// The stages of one run, in order.
///
/// These are the stages `test-wayland` uses, except that without coverage the
/// build stage is dropped: its only purpose is the instrumented build, and the
/// plain run (nextest) builds the test itself, so running it would compile the
/// test a second time under `cargo llvm-cov`.
fn stages(coverage: CoverageMode) -> Vec<Phase> {
    phases(coverage)
        .iter()
        .copied()
        .filter(|phase| coverage == CoverageMode::On || *phase != Phase::Build)
        .collect()
}

/// Run the live X11 clipboard test under `xvfb-run`.
///
/// Fails if `xvfb-run` is missing, or if the test run fails. With
/// [`CoverageMode::On`] the build and the run are instrumented and a passing
/// run is followed by an lcov report at [`LCOV_PATH`].
pub fn test_x11(coverage: CoverageMode) -> Result<()> {
    require_xvfb_run()?;
    let interrupted = install_interrupt_flag()?;
    let root = workspace_root()?;
    let report = lcov_path(root);

    for phase in stages(coverage) {
        match phase {
            Phase::DiscardOldReport => discard_report(&report)?,
            Phase::Build => {
                run_bounded(
                    build_command(root),
                    "building the x11_clipboard test",
                    BUILD_TIMEOUT,
                    &interrupted,
                )?;
            }
            Phase::CleanProfiles => run_bounded(
                clean_profiles_command(root),
                "discarding old coverage profiles",
                CLEAN_TIMEOUT,
                &interrupted,
            )?,
            Phase::Run => run_live_test(coverage, root, &interrupted)?,
            Phase::Report => {
                run_bounded(
                    report_command_to(root, &report),
                    "writing the coverage report",
                    REPORT_TIMEOUT,
                    &interrupted,
                )?;
                check_report(&report)?;
            }
        }
    }
    Ok(())
}

/// Runs the test under `xvfb-run`. Without coverage nextest builds it inside
/// the run, so the run is bounded by the build allowance as well as the test's.
fn run_live_test(coverage: CoverageMode, root: &Path, interrupted: &AtomicBool) -> Result<()> {
    let timeout = match coverage {
        CoverageMode::Off => BUILD_TIMEOUT + TEST_TIMEOUT,
        CoverageMode::On => TEST_TIMEOUT,
    };
    let mut child = test_command(coverage, root)
        .spawn()
        .with_context(|| format!("starting {XVFB_RUN}"))?;
    let status = wait_with_timeout(&mut child, "the x11_clipboard test", timeout, interrupted)?;
    if !status.success() {
        bail!("the x11_clipboard test failed ({status})");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        build_command, lcov_path, stages, test_command, xvfb_run_args, CoverageMode, GATE, XVFB_RUN,
    };
    use std::path::Path;

    #[test]
    fn the_test_runs_under_a_free_display_with_the_gate_set() {
        let args = xvfb_run_args();
        assert_eq!(args.first().map(String::as_str), Some("-a"));
        assert!(args.contains(&"FREMINAL_X11_TEST=1".to_owned()));
        assert!(args.windows(2).any(|w| w == ["--test", "x11_clipboard"]));
        assert!(args.windows(2).any(|w| w == ["-p", "freminal-clipboard"]));
    }

    #[test]
    fn the_command_is_xvfb_run_started_in_the_workspace_root() {
        let root = Path::new("/work/freminal");
        let command = test_command(CoverageMode::Off, root);
        assert_eq!(command.get_program(), XVFB_RUN);
        assert_eq!(command.get_current_dir(), Some(root));
    }

    fn argv(command: &std::process::Command) -> Vec<String> {
        command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn with_coverage_the_run_is_the_instrumented_test_under_the_gate() {
        let command = test_command(CoverageMode::On, Path::new("/work/freminal"));
        assert_eq!(
            argv(&command),
            [
                "-a",
                "env",
                "FREMINAL_X11_TEST=1",
                "cargo",
                "llvm-cov",
                "test",
                "--no-report",
                "-p",
                "freminal-clipboard",
                "--test",
                "x11_clipboard"
            ]
        );
    }

    #[test]
    fn the_coverage_build_is_ungated_and_never_cleans() {
        let command = build_command(Path::new("/work/freminal"));
        assert_eq!(
            argv(&command),
            [
                "llvm-cov",
                "test",
                "--no-report",
                "-p",
                "freminal-clipboard",
                "--test",
                "x11_clipboard"
            ]
        );
        let gate = command
            .get_envs()
            .find(|(name, _)| *name == GATE)
            .map(|(_, value)| value);
        assert_eq!(gate, Some(None), "the gate is removed, not set");
    }

    #[test]
    fn without_coverage_only_the_run_happens_and_no_llvm_cov_command_is_built() {
        use crate::wayland_test::Phase;
        assert_eq!(stages(CoverageMode::Off), [Phase::Run]);
        let plain = argv(&test_command(
            CoverageMode::Off,
            Path::new("/work/freminal"),
        ));
        assert!(
            !plain.iter().any(|arg| arg.contains("llvm-cov")),
            "{plain:?}"
        );
        assert!(plain.contains(&"nextest".to_owned()));
    }

    #[test]
    fn with_coverage_the_build_comes_before_the_run_and_the_report_last() {
        use crate::wayland_test::Phase;
        assert_eq!(
            stages(CoverageMode::On),
            [
                Phase::DiscardOldReport,
                Phase::Build,
                Phase::CleanProfiles,
                Phase::Run,
                Phase::Report
            ]
        );
    }

    #[test]
    fn the_report_has_a_file_of_its_own_under_the_workspace_root() {
        let root = Path::new("/work/freminal");
        assert_eq!(lcov_path(root), root.join("target").join("lcov-x11.info"));
    }
}
