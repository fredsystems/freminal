// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask test-wayland`: run the live Wayland tests ([`LIVE_TESTS`], in
//! `freminal-windowing/tests/`) against a headless sway.
//!
//! They need a real compositor. What the clipboard test guards (serving a
//! selection while the event loop is idle, and the compositor's
//! selection-serial check) exists only between a real client and a real
//! compositor, and winit's key events, which the keypad test needs, cannot be
//! built any other way. This command provides one that
//! can never be confused with the developer's own session:
//!
//! * sway gets a **private** `XDG_RUNTIME_DIR` in a fresh temporary directory
//!   and creates its own Wayland socket there;
//! * every variable that could point a process at another session (`DISPLAY`,
//!   `HYPRLAND_INSTANCE_SIGNATURE`, `SWAYSOCK`, the inherited `WAYLAND_DISPLAY`
//!   and `XDG_RUNTIME_DIR`) is removed or overridden for sway and for the test;
//! * before the test starts, [`check_private_socket`] refuses to continue unless
//!   the `WAYLAND_DISPLAY` about to be used resolves to a socket inside that
//!   private directory;
//! * sway is killed and the directory removed on every exit path, including a
//!   failed or panicking run.
//!
//! The command must run inside the `wayland-test` dev shell, which puts sway,
//! `wtype` and `wl-clipboard` on `PATH`.
//!
//! # Coverage
//!
//! With `--coverage` ([`CoverageMode::On`]) the same flow is instrumented by
//! `cargo llvm-cov`, which the dev shell also provides, and ends with an lcov
//! report of the live run in `target/lcov-wayland.info`:
//!
//! 0. a report left by an earlier invocation is deleted first, so a failed or
//!    interrupted run cannot leave a stale one looking current;
//! 1. the build step is `cargo llvm-cov test --no-report` on the test binary;
//! 2. `cargo llvm-cov clean --profraw-only` discards every profile written so
//!    far (the build's own, and any left by an earlier invocation), so the
//!    report describes this live run and nothing else;
//! 3. sway starts, the test runs under `cargo llvm-cov test --no-report`, and
//!    sway is stopped;
//! 4. only after a passing run, `cargo llvm-cov report --lcov` writes the report.
//!
//! See [`test_command`] and [`CLEAN_PROFILES_ARGS`] for why the flags are what
//! they are. Without the switch nothing above happens and the commands are the
//! plain `cargo test` ones.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};

/// The programs the test needs, all provided by the `wayland-test` dev shell.
const REQUIRED_TOOLS: [&str; 4] = ["sway", "wtype", "wl-copy", "wl-paste"];

/// Variables that could point a process at some other session. They are
/// removed from the environment of sway and of everything the test starts.
const FOREIGN_SESSION_VARS: [&str; 6] = [
    "DISPLAY",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "I3SOCK",
    "WAYLAND_SOCKET",
    "WAYLAND_DISPLAY",
];

/// Name of the variable that gates the test; its value is the private runtime
/// directory. Must match `GATE` in `tests/wayland_session/mod.rs`.
const GATE: &str = "FREMINAL_WAYLAND_TEST";

/// The test targets run against the private sway, one after the other.
const LIVE_TESTS: [&str; 2] = ["wayland_clipboard", "wayland_keypad"];

/// How long sway has to create its socket.
const SOCKET_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the compile step may take.
pub const BUILD_TIMEOUT: Duration = Duration::from_mins(45);

/// How long the test binary may run. Its own waits add up to well under this.
pub const TEST_TIMEOUT: Duration = Duration::from_mins(5);

/// How long `cargo llvm-cov clean --profraw-only` may take. It deletes a few
/// dozen small files and compiles nothing; a minute is far beyond its cost and
/// only stops a hung cargo.
pub const CLEAN_TIMEOUT: Duration = Duration::from_mins(1);

/// How long `cargo llvm-cov report` may take. It merges the profiles of one
/// short test run and exports lcov for the handful of binaries the test build
/// produced, which takes a few seconds; five minutes is the same bound the live
/// test itself gets ([`TEST_TIMEOUT`]) and leaves ample room on a slow or
/// loaded runner while still stopping a hung `llvm-profdata`.
pub const REPORT_TIMEOUT: Duration = Duration::from_mins(5);

/// Where the lcov report of the live run is written, relative to the
/// workspace root (like `target/lcov.info` for `cargo xtask coverage`). It is
/// always joined to the workspace root ([`workspace_root`]) before use, so it
/// does not depend on the directory the command was started in.
/// The lcov report of the live run, relative to the workspace root, one path
/// component at a time so the joined path uses the platform's separator.
const LCOV_PATH: [&str; 2] = ["target", "lcov-wayland.info"];

/// The arguments of `cargo` that discard the profiles written so far.
///
/// `cargo llvm-cov test --no-report` implies `--no-clean` and never removes
/// anything, so profiles pile up across invocations (and the build step leaves
/// its own, from build scripts and the skipped test run). Left in place they
/// would be merged into the report. `--profraw-only` removes just the profiles
/// and leaves the instrumented build alone, so the run step that follows does
/// not recompile.
const CLEAN_PROFILES_ARGS: [&str; 3] = ["llvm-cov", "clean", "--profraw-only"];

/// Whether the live test is measured with `cargo llvm-cov`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoverageMode {
    /// Plain `cargo test`.
    Off,
    /// Instrumented build and run, and an lcov report afterwards.
    On,
}

/// The two invocations of the test binary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TestStep {
    /// Compile it, before sway exists.
    Build,
    /// Run it, against the private sway.
    Run,
}

/// One stage of the command, in the order [`phases`] gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Delete the report of an earlier invocation.
    DiscardOldReport,
    /// Compile the test.
    Build,
    /// Discard the coverage profiles written so far.
    CleanProfiles,
    /// Run the test against the private sway, which is stopped afterwards.
    Run,
    /// Write the lcov report; reached only if [`Phase::Run`] passed.
    Report,
}

/// The stages for `coverage`, in order. The command stops at the first one
/// that fails, so the report exists only after a passing run, and without
/// coverage nothing but the build and the run happens.
pub const fn phases(coverage: CoverageMode) -> &'static [Phase] {
    match coverage {
        CoverageMode::Off => &[Phase::Build, Phase::Run],
        CoverageMode::On => &[
            Phase::DiscardOldReport,
            Phase::Build,
            Phase::CleanProfiles,
            Phase::Run,
            Phase::Report,
        ],
    }
}

/// The compositor configuration: nothing but defaults.
///
/// No key bindings, no bar, no `exec`: the compositor runs nothing of its own,
/// and the only input is what the test's `wtype` sends. The output size is
/// fixed so the window geometry does not depend on a default.
const SWAY_CONFIG: &str = "\
# Generated by `cargo xtask test-wayland`; deleted with its directory.
default_border none
output * resolution 1280x720
";

/// The environment sway is started with, on top of the inherited one with the
/// [`FOREIGN_SESSION_VARS`] removed.
///
/// * `WLR_BACKENDS=headless`: no display, no input devices, no GPU.
/// * `WLR_HEADLESS_OUTPUTS=1`: exactly one virtual output, so windows have
///   somewhere to be placed.
/// * `WLR_RENDERER=pixman`: sway's own compositing is software-only and needs
///   no render node, so it works in a container. The test window's EGL
///   (Mesa's llvmpipe, selected by the dev shell) reaches sway through
///   `wl_shm`, which the pixman renderer serves. If a runner needs `gles2`
///   instead, change it here; nothing else depends on it.
/// * `WLR_LIBINPUT_NO_DEVICES=1`: do not fail for lack of input devices.
/// * `XDG_RUNTIME_DIR`: the private directory.
fn sway_environment(runtime_dir: &Path) -> Vec<(&'static str, OsString)> {
    vec![
        ("WLR_BACKENDS", "headless".into()),
        ("WLR_HEADLESS_OUTPUTS", "1".into()),
        ("WLR_RENDERER", "pixman".into()),
        ("WLR_LIBINPUT_NO_DEVICES", "1".into()),
        ("XDG_RUNTIME_DIR", runtime_dir.as_os_str().to_owned()),
    ]
}

/// The first existing `tool` on `path`, as `which` would find it.
fn find_on_path(tool: &str, path: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path)
        .map(|dir| dir.join(tool))
        .find(|candidate| candidate.is_file())
}

/// The members of `tools` that are not on `path`.
pub fn missing_tools<'a>(tools: &[&'a str], path: &OsStr) -> Vec<&'a str> {
    tools
        .iter()
        .copied()
        .filter(|tool| find_on_path(tool, path).is_none())
        .collect()
}

/// Fails, naming the dev shell, unless every required tool is on `PATH`.
fn require_tools() -> Result<()> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let missing = missing_tools(&REQUIRED_TOOLS, &path);
    if missing.is_empty() {
        return Ok(());
    }
    bail!(
        "`cargo xtask test-wayland` must run inside the `wayland-test` dev shell, which \
         provides sway, wtype and wl-clipboard; missing from PATH: {}. Run it as \
         `nix develop .#wayland-test --command cargo xtask test-wayland`.",
        missing.join(", ")
    )
}

/// The name of the Wayland socket in `dir`, if there is one: `wayland-<n>`,
/// not its `.lock` file.
fn find_wayland_socket(dir: &Path) -> Option<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| {
            name.strip_prefix("wayland-")
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    names.sort();
    names.into_iter().next()
}

/// Refuses unless `display` is a bare socket name that resolves, as a Wayland
/// client resolves it, to a socket inside `runtime_dir`, and `runtime_dir`
/// is not the runtime directory this process inherited.
///
/// This is the guard that keeps the test off the developer's own session: it
/// checks the exact values the test and its clients are about to receive, after
/// symlinks are resolved, rather than trusting how they were built.
fn check_private_socket(
    runtime_dir: &Path,
    display: &str,
    inherited_runtime_dir: Option<&OsStr>,
) -> Result<()> {
    if display.is_empty() || display.contains('/') || display.contains("..") {
        bail!("refusing to run: WAYLAND_DISPLAY {display:?} is not a bare socket name");
    }
    let private = runtime_dir
        .canonicalize()
        .with_context(|| format!("resolving {}", runtime_dir.display()))?;
    if let Some(inherited) = inherited_runtime_dir.filter(|dir| !dir.is_empty()) {
        // An inherited directory that does not resolve cannot be ours.
        if let Ok(inherited) = Path::new(inherited).canonicalize() {
            if inherited == private {
                bail!(
                    "refusing to run: the private runtime directory {} is the inherited \
                     XDG_RUNTIME_DIR",
                    private.display()
                );
            }
        }
    }
    let socket = private.join(display);
    let resolved = socket.canonicalize().with_context(|| {
        format!(
            "refusing to run: WAYLAND_DISPLAY {display:?} does not resolve inside {}",
            private.display()
        )
    })?;
    if !resolved.starts_with(&private) {
        bail!(
            "refusing to run: WAYLAND_DISPLAY {display:?} resolves to {}, outside the private \
             runtime directory {}",
            resolved.display(),
            private.display()
        );
    }
    if !is_socket(&resolved) {
        bail!("refusing to run: {} is not a socket", resolved.display());
    }
    Ok(())
}

#[cfg(unix)]
fn is_socket(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    fs::metadata(path).is_ok_and(|meta| meta.file_type().is_socket())
}

#[cfg(not(unix))]
const fn is_socket(_path: &Path) -> bool {
    false
}

/// Makes `dir` accessible to its owner only, as Wayland requires of a runtime
/// directory.
#[cfg(unix)]
fn make_private(dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .with_context(|| format!("restricting {}", dir.display()))
}

#[cfg(not(unix))]
fn make_private(_dir: &Path) -> Result<()> {
    bail!("`cargo xtask test-wayland` needs a Unix host: sway does not run elsewhere")
}

/// A running sway, killed when dropped (also while unwinding).
struct Sway {
    child: Child,
    log: PathBuf,
}

impl Drop for Sway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Sway {
    /// The last `lines` lines of sway's log, for a failure message.
    fn log_tail(&self, lines: usize) -> String {
        let text = fs::read_to_string(&self.log).unwrap_or_default();
        let all: Vec<&str> = text.lines().collect();
        all[all.len().saturating_sub(lines)..].join("\n")
    }
}

/// Makes `command` the leader of a new process group, so that everything it
/// starts (cargo, then the test binary) can be killed together.
#[cfg(unix)]
pub fn own_process_group(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(not(unix))]
pub const fn own_process_group(_command: &mut Command) {}

/// Kills `child` and, where it leads its own process group (see
/// [`own_process_group`]), every process in that group, then reaps `child`.
///
/// Killing only `child` would leave the grandchildren (the test binary cargo
/// started, or a rustc) running after the timeout, still holding the private
/// session. The group is killed through the shell's `kill` builtin, which is
/// on every Unix host and needs no `unsafe` signal call; the pid is passed as a
/// positional parameter, never spliced into the script. The script uses the
/// POSIX `kill -s KILL -- -pgid` form: dash (`/bin/sh` on Debian and Ubuntu)
/// rejects `kill -KILL -- -pgid`, so that form signals nothing there.
pub fn kill_process_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        let mut kill = Command::new("sh");
        kill.args(["-c", "kill -s KILL -- \"-$1\"", "sh"])
            .arg(child.id().to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // A second Ctrl-C must not stop it before it has done its work.
        own_process_group(&mut kill);
        let _ = kill.status();
    }
    // Also the direct child, for a host without process groups or a group that
    // could not be signalled.
    let _ = child.kill();
    let _ = child.wait();
}

/// A flag that SIGINT, SIGTERM or SIGHUP sets for the rest of the process.
///
/// `cargo` and the test run in their own process group (see
/// [`own_process_group`]), so a Ctrl-C at the terminal, or closing it, no longer reaches them;
/// this process receives it instead, and every wait polls the flag and tears
/// the group down. Registered before the first child starts. The handlers
/// only set the flag (`signal_hook::flag`), so no `unsafe` is needed, and they
/// are not removed: the process exits when the command ends.
#[cfg(unix)]
pub fn install_interrupt_flag() -> Result<Arc<AtomicBool>> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let flag = Arc::new(AtomicBool::new(false));
    for signal in [SIGHUP, SIGINT, SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&flag))
            .with_context(|| format!("handling signal {signal}"))?;
    }
    Ok(flag)
}

#[cfg(not(unix))]
pub fn install_interrupt_flag() -> Result<Arc<AtomicBool>> {
    bail!("`cargo xtask test-wayland` needs a Unix host: sway does not run elsewhere")
}

/// Waits for `child` for at most `timeout`; on expiry, or as soon as
/// `interrupted` is set, kills it and its whole process group (see
/// [`kill_process_tree`]) and fails.
pub fn wait_with_timeout(
    child: &mut Child,
    what: &str,
    timeout: Duration,
    interrupted: &AtomicBool,
) -> Result<ExitStatus> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if interrupted.load(Ordering::Relaxed) {
            kill_process_tree(child);
            bail!("{what} was interrupted; killed it");
        }
        if started.elapsed() >= timeout {
            kill_process_tree(child);
            bail!("{what} did not finish within {timeout:?}; killed it");
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// The `cargo` command for one step of the live test. It leads its own
/// process group, so a timeout can kill the test binary along with cargo.
///
/// The run step gets its session variables from the caller, which removes the
/// [`FOREIGN_SESSION_VARS`] and sets the private ones. The build step has no
/// private session, so it has the gate ([`GATE`]) and every foreign session
/// variable removed here: with coverage it executes the test binary (see
/// below), and an inherited gate (exported while debugging, say) would
/// otherwise make that run drive the live test against the caller's own
/// session.
///
/// Without coverage this is `cargo test`, and the build step adds `--no-run`.
///
/// With coverage both steps are `cargo llvm-cov test --no-report` on the same
/// package and test target, and the build step does **not** add `--no-run`:
/// `cargo llvm-cov test` rejects it, and its no-subcommand form conflicts with
/// `--no-report`. Instead the build step runs the binary without the gate
/// variable, which makes it print why it skipped and exit successfully, so it
/// only compiles. `--no-report` already implies `--no-clean` (and rejects it
/// when given), so the run step reuses the build step's instrumented artifacts
/// without recompiling; the stale profiles that leaves behind are removed by
/// [`clean_profiles_command`]. The report needs no package or target
/// selection, see [`report_command`].
///
/// The clipboard test's second client is its own binary and inherits
/// `LLVM_PROFILE_FILE`; the `%p` in cargo-llvm-cov's pattern gives each
/// process its own profile file.
///
/// Every cargo command of this module is started in the workspace `root`
/// ([`root_command`]): `cargo llvm-cov` selects its packages from the directory
/// it is started in, so a command started inside a member would measure, or
/// report, only that member.
fn test_command(coverage: CoverageMode, step: TestStep, root: &Path) -> Command {
    let mut command = root_command(root);
    match coverage {
        CoverageMode::Off => command.arg("test"),
        CoverageMode::On => command.args(["llvm-cov", "test", "--no-report"]),
    };
    command.args(["-p", "freminal-windowing"]);
    for test in LIVE_TESTS {
        command.args(["--test", test]);
    }
    if step == TestStep::Run {
        // A failure of one test must not hide the result of the next.
        command.arg("--no-fail-fast");
    }
    if step == TestStep::Build {
        if coverage == CoverageMode::Off {
            command.arg("--no-run");
        }
        command.env_remove(GATE);
        for var in FOREIGN_SESSION_VARS {
            command.env_remove(var);
        }
    }
    own_process_group(&mut command);
    command
}

/// A `cargo` command started in the workspace `root`.
pub fn root_command(root: &Path) -> Command {
    let mut command = Command::new("cargo");
    command.current_dir(root);
    command
}

/// The command that discards every profile written so far, see
/// [`CLEAN_PROFILES_ARGS`].
pub fn clean_profiles_command(root: &Path) -> Command {
    let mut command = root_command(root);
    command.args(CLEAN_PROFILES_ARGS);
    own_process_group(&mut command);
    command
}

/// The workspace root, found from this crate's manifest directory.
pub fn workspace_root() -> Result<&'static Path> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| eyre!("could not determine workspace root"))
}

/// Where the report of the live run is written, under `root`.
fn lcov_path(root: &Path) -> PathBuf {
    LCOV_PATH
        .iter()
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

/// The command that writes the lcov report of the live run to
/// the path [`lcov_path`] gives for `root`.
///
/// It is started in `root`, because without a package selection `cargo
/// llvm-cov report` takes the package of the directory it is started in, and
/// from inside a member it writes an empty report. Given that, it finds the
/// instrumented binaries and the profiles in the coverage target directory by
/// itself and takes none of the package or test selection the test steps take.
fn report_command(root: &Path) -> Command {
    report_command_to(root, &lcov_path(root))
}

/// [`report_command`] writing to `output`, for a live test whose report has a
/// file of its own (`test-x11`).
pub fn report_command_to(root: &Path, output: &Path) -> Command {
    let mut command = root_command(root);
    command
        .args(["llvm-cov", "report", "--lcov", "--output-path"])
        .arg(output);
    own_process_group(&mut command);
    command
}

/// Deletes the report of an earlier invocation, so that a failed or interrupted
/// run cannot leave a stale one looking current. Absent is fine.
fn discard_old_report(root: &Path) -> Result<()> {
    discard_report(&lcov_path(root))
}

/// [`discard_old_report`] for the report at `path`.
pub fn discard_report(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("removing {}", path.display())),
    }
}

/// Fails unless the report at `path` is non-empty and holds at least one source
/// file record (`SF:`), so that an empty report can never pass for a result.
pub fn check_report(path: &Path) -> Result<()> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    if !text.lines().any(|line| line.starts_with("SF:")) {
        bail!(
            "the coverage report {} is empty or lists no source file",
            path.display()
        );
    }
    Ok(())
}

/// Runs `command` to completion, bounded by `timeout`, and fails unless it
/// succeeds.
pub fn run_bounded(
    mut command: Command,
    what: &str,
    timeout: Duration,
    interrupted: &AtomicBool,
) -> Result<()> {
    let mut child = command
        .spawn()
        .with_context(|| format!("starting {what}"))?;
    let status = wait_with_timeout(&mut child, what, timeout, interrupted)?;
    if !status.success() {
        bail!("{what} failed ({status})");
    }
    Ok(())
}

/// Starts sway on `runtime_dir` and waits, bounded, for its socket. Returns the
/// running compositor and the socket's name.
fn start_sway(dir: &Path, runtime_dir: &Path, interrupted: &AtomicBool) -> Result<(Sway, String)> {
    let config = dir.join("sway.conf");
    fs::write(&config, SWAY_CONFIG).with_context(|| format!("writing {}", config.display()))?;
    let log = dir.join("sway.log");
    let log_file = File::create(&log).with_context(|| format!("creating {}", log.display()))?;

    let mut command = Command::new("sway");
    command
        .arg("--debug")
        .arg("--config")
        .arg(&config)
        .stdin(Stdio::null())
        .stdout(log_file.try_clone()?)
        .stderr(log_file);
    for var in FOREIGN_SESSION_VARS {
        command.env_remove(var);
    }
    for (name, value) in sway_environment(runtime_dir) {
        command.env(name, value);
    }
    let child = command.spawn().context("starting sway")?;
    let mut sway = Sway { child, log };

    let started = Instant::now();
    loop {
        if let Some(status) = sway.child.try_wait()? {
            bail!(
                "sway exited early ({status}). Last of its log:\n{}",
                sway.log_tail(40)
            );
        }
        if interrupted.load(Ordering::Relaxed) {
            bail!("interrupted while waiting for sway's Wayland socket");
        }
        if let Some(display) = find_wayland_socket(runtime_dir) {
            return Ok((sway, display));
        }
        if started.elapsed() >= SOCKET_TIMEOUT {
            bail!(
                "sway created no Wayland socket in {} within {SOCKET_TIMEOUT:?}. Last of its \
                 log:\n{}",
                runtime_dir.display(),
                sway.log_tail(40)
            );
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Run the live Wayland tests on a headless sway.
///
/// See the module documentation for what is isolated and why.
///
/// With [`CoverageMode::On`] the build and the run are instrumented and a
/// passing run is followed by an lcov report at [`LCOV_PATH`]. The stages
/// are those of [`phases`].
pub fn test_wayland(coverage: CoverageMode) -> Result<()> {
    require_tools()?;
    // Before any child starts: from here on a Ctrl-C or SIGTERM is a flag the
    // waits poll, not the end of this process with children left behind.
    let interrupted = install_interrupt_flag()?;
    let root = workspace_root()?;

    for phase in phases(coverage) {
        match phase {
            Phase::DiscardOldReport => discard_old_report(root)?,
            Phase::Build => build_test(coverage, root, &interrupted)?,
            Phase::CleanProfiles => {
                // Every time, so that no profile from an earlier invocation
                // (or from the build step) reaches this run's report.
                run_bounded(
                    clean_profiles_command(root),
                    "discarding old coverage profiles",
                    CLEAN_TIMEOUT,
                    &interrupted,
                )?;
            }
            Phase::Run => run_live_test(coverage, root, &interrupted)?,
            Phase::Report => {
                run_bounded(
                    report_command(root),
                    "writing the coverage report",
                    REPORT_TIMEOUT,
                    &interrupted,
                )?;
                check_report(&lcov_path(root))?;
            }
        }
    }
    Ok(())
}

/// Compiles the test, bounded by [`BUILD_TIMEOUT`].
///
/// This comes first, so that sway does not sit idle through a cold compile and
/// the build never sees the private session. The build command removes the
/// gate and the foreign session variables, so even where it runs the binary
/// (coverage) it can only skip.
fn build_test(coverage: CoverageMode, root: &Path, interrupted: &AtomicBool) -> Result<()> {
    let mut build = test_command(coverage, TestStep::Build, root);
    let mut child = build.spawn().context("building the live Wayland tests")?;
    let status = wait_with_timeout(&mut child, "building the test", BUILD_TIMEOUT, interrupted)?;
    if !status.success() {
        bail!("building the live Wayland tests failed ({status})");
    }
    Ok(())
}

/// Runs the test against a private sway, bounded by [`TEST_TIMEOUT`]. Sway is
/// stopped, and its directory removed, before this returns.
fn run_live_test(coverage: CoverageMode, root: &Path, interrupted: &AtomicBool) -> Result<()> {
    let temp = tempfile::Builder::new()
        .prefix("freminal-wayland-test-")
        .tempdir()
        .context("creating the temporary directory")?;
    let runtime_dir = temp.path().join("run");
    fs::create_dir(&runtime_dir).context("creating the private runtime directory")?;
    make_private(&runtime_dir)?;

    // `sway` is declared after `temp`, so it is killed before the directory
    // is removed.
    let (sway, socket_name) = start_sway(temp.path(), &runtime_dir, interrupted)?;
    tracing::info!("sway is serving {socket_name} in {}", runtime_dir.display());

    check_private_socket(
        &runtime_dir,
        &socket_name,
        std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
    )?;

    let mut test = test_command(coverage, TestStep::Run, root);
    for var in FOREIGN_SESSION_VARS {
        test.env_remove(var);
    }
    test.env("XDG_RUNTIME_DIR", &runtime_dir)
        .env("WAYLAND_DISPLAY", &socket_name)
        .env("WINIT_UNIX_BACKEND", "wayland")
        .env(GATE, &runtime_dir)
        .stdin(Stdio::null());
    let mut child = test.spawn().context("running the live Wayland tests")?;
    let outcome = wait_with_timeout(
        &mut child,
        "the live Wayland tests",
        TEST_TIMEOUT,
        interrupted,
    );

    match outcome {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => {
            eprintln!("--- sway log (tail) ---\n{}", sway.log_tail(60));
            Err(eyre!("a live Wayland test failed ({status})"))
        }
        Err(error) => {
            eprintln!("--- sway log (tail) ---\n{}", sway.log_tail(60));
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        check_private_socket, check_report, clean_profiles_command, discard_old_report,
        find_on_path, find_wayland_socket, lcov_path, missing_tools, phases, report_command,
        sway_environment, test_command, workspace_root, CoverageMode, Phase, TestStep,
        FOREIGN_SESSION_VARS, GATE, SWAY_CONFIG,
    };
    #[cfg(unix)]
    use super::{install_interrupt_flag, own_process_group, wait_with_timeout};
    use std::ffi::OsString;
    use std::fs;
    use std::path::Path;
    use std::process::Command;
    #[cfg(unix)]
    use std::sync::atomic::{AtomicBool, Ordering};

    fn path_of(dirs: &[&Path]) -> OsString {
        std::env::join_paths(dirs).unwrap_or_default()
    }

    /// A workspace root that need not exist: the builders only record it.
    fn root() -> &'static Path {
        Path::new("/work/freminal")
    }

    /// The program and arguments of `command`, as strings.
    fn argv(command: &Command) -> Vec<String> {
        std::iter::once(command.get_program())
            .chain(command.get_args())
            .map(|part| part.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn without_coverage_the_steps_are_plain_cargo_test() {
        assert_eq!(
            argv(&test_command(CoverageMode::Off, TestStep::Build, root())),
            [
                "cargo",
                "test",
                "-p",
                "freminal-windowing",
                "--test",
                "wayland_clipboard",
                "--test",
                "wayland_keypad",
                "--no-run"
            ]
        );
        assert_eq!(
            argv(&test_command(CoverageMode::Off, TestStep::Run, root())),
            [
                "cargo",
                "test",
                "-p",
                "freminal-windowing",
                "--test",
                "wayland_clipboard",
                "--test",
                "wayland_keypad",
                "--no-fail-fast"
            ]
        );
    }

    #[test]
    fn with_coverage_both_steps_go_through_llvm_cov_without_report_or_clean_flags() {
        // `--no-run` is rejected by `cargo llvm-cov test`, and `--no-clean` by
        // `--no-report`, which implies it: neither may appear.
        let expected = [
            "cargo",
            "llvm-cov",
            "test",
            "--no-report",
            "-p",
            "freminal-windowing",
            "--test",
            "wayland_clipboard",
            "--test",
            "wayland_keypad",
        ];
        assert_eq!(
            argv(&test_command(CoverageMode::On, TestStep::Build, root())),
            expected
        );
        assert_eq!(
            argv(&test_command(CoverageMode::On, TestStep::Run, root())),
            [&expected[..], &["--no-fail-fast"]].concat()
        );
    }

    #[test]
    fn the_build_step_cannot_reach_a_session_in_either_mode() {
        for coverage in [CoverageMode::Off, CoverageMode::On] {
            let build = test_command(coverage, TestStep::Build, root());
            let removed: Vec<String> = build
                .get_envs()
                .filter(|(_, value)| value.is_none())
                .map(|(key, _)| key.to_string_lossy().into_owned())
                .collect();
            assert!(
                removed.iter().any(|key| key == GATE),
                "{coverage:?}: the gate must be removed from the build step"
            );
            for var in FOREIGN_SESSION_VARS {
                assert!(
                    removed.iter().any(|key| key == var),
                    "{coverage:?}: {var} must be removed from the build step"
                );
            }
            // Nothing is set for it: only removals.
            assert!(build.get_envs().all(|(_, value)| value.is_none()));
        }
    }

    #[test]
    fn the_run_step_command_leaves_the_environment_to_its_caller() {
        // The caller sets the private session variables itself, after this.
        for coverage in [CoverageMode::Off, CoverageMode::On] {
            assert_eq!(
                test_command(coverage, TestStep::Run, root())
                    .get_envs()
                    .count(),
                0
            );
        }
    }

    #[test]
    fn profiles_are_cleaned_and_the_report_is_written_to_the_wayland_lcov_file() {
        assert_eq!(
            argv(&clean_profiles_command(root())),
            ["cargo", "llvm-cov", "clean", "--profraw-only"]
        );
        let root = root();
        let expected = root.join("target").join("lcov-wayland.info");
        assert_eq!(
            argv(&report_command(root)),
            [
                "cargo",
                "llvm-cov",
                "report",
                "--lcov",
                "--output-path",
                &expected.to_string_lossy()
            ]
        );
        assert_eq!(lcov_path(root), expected);
    }

    #[test]
    fn every_cargo_command_starts_in_the_workspace_root() {
        // `cargo llvm-cov` picks its packages from the directory it starts in,
        // so none of these may depend on where the xtask itself was started.
        let mut commands = vec![clean_profiles_command(root()), report_command(root())];
        for coverage in [CoverageMode::Off, CoverageMode::On] {
            for step in [TestStep::Build, TestStep::Run] {
                commands.push(test_command(coverage, step, root()));
            }
        }
        for command in &commands {
            assert_eq!(
                command.get_current_dir(),
                Some(root()),
                "{:?}",
                argv(command)
            );
        }
    }

    #[test]
    fn an_empty_or_missing_report_is_an_error_naming_the_path() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("lcov-wayland.info");

        let missing = check_report(&path).unwrap_err();
        assert!(
            missing.to_string().contains("lcov-wayland.info"),
            "{missing}"
        );

        fs::write(&path, "").unwrap();
        let empty = check_report(&path).unwrap_err();
        assert!(empty.to_string().contains("lcov-wayland.info"), "{empty}");

        // Non-empty but with no source file record is still no result.
        fs::write(&path, "TN:\nend_of_record\n").unwrap();
        assert!(check_report(&path).is_err());
    }

    #[test]
    fn a_report_with_a_source_file_record_passes() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("lcov-wayland.info");
        fs::write(&path, "TN:\nSF:/work/a.rs\nLF:1\nLH:1\nend_of_record\n").unwrap();

        check_report(&path).unwrap();
    }

    #[test]
    fn the_workspace_root_is_the_directory_holding_the_workspace_manifest() {
        let root = workspace_root().unwrap();
        assert!(root.join("xtask").join("Cargo.toml").is_file());
        assert!(root.join("Cargo.toml").is_file());
    }

    #[test]
    fn a_report_left_by_an_earlier_run_is_deleted_and_absence_is_fine() {
        let root = freminal_common::test_temp::tempdir().unwrap();
        let path = lcov_path(root.path());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "stale").unwrap();

        discard_old_report(root.path()).unwrap();
        assert!(!path.exists());
        // Already gone: not an error.
        discard_old_report(root.path()).unwrap();
    }

    #[test]
    fn a_report_that_cannot_be_deleted_is_an_error_naming_it() {
        // A directory where the file should be: removing it as a file fails
        // with something other than NotFound.
        let root = freminal_common::test_temp::tempdir().unwrap();
        let path = lcov_path(root.path());
        fs::create_dir_all(&path).unwrap();

        let error = discard_old_report(root.path()).unwrap_err();
        assert!(error.to_string().contains("lcov-wayland.info"), "{error}");
    }

    #[test]
    fn coverage_adds_the_discard_clean_and_report_stages_around_build_and_run() {
        assert_eq!(
            phases(CoverageMode::Off),
            [Phase::Build, Phase::Run].as_slice()
        );
        assert_eq!(
            phases(CoverageMode::On),
            [
                Phase::DiscardOldReport,
                Phase::Build,
                Phase::CleanProfiles,
                Phase::Run,
                Phase::Report
            ]
            .as_slice()
        );
    }

    #[test]
    fn find_on_path_finds_a_file_in_a_listed_directory_only() {
        let listed = freminal_common::test_temp::tempdir().unwrap();
        let other = freminal_common::test_temp::tempdir().unwrap();
        fs::write(listed.path().join("sway"), "").unwrap();
        fs::write(other.path().join("wtype"), "").unwrap();
        let path = path_of(&[listed.path()]);

        assert_eq!(
            find_on_path("sway", &path),
            Some(listed.path().join("sway"))
        );
        assert_eq!(find_on_path("wtype", &path), None);
    }

    #[test]
    fn missing_tools_lists_what_is_absent_in_order() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        fs::write(dir.path().join("sway"), "").unwrap();
        fs::write(dir.path().join("wl-paste"), "").unwrap();
        let path = path_of(&[dir.path()]);

        assert_eq!(
            missing_tools(&["sway", "wtype", "wl-copy", "wl-paste"], &path),
            vec!["wtype", "wl-copy"]
        );
        assert_eq!(missing_tools(&["sway"], &path), Vec::<&str>::new());
    }

    #[test]
    fn sway_runs_headless_in_the_private_runtime_directory() {
        let dir = Path::new("/tmp/private-run");
        let env = sway_environment(dir);
        let get = |name: &str| {
            env.iter()
                .find(|(var, _)| *var == name)
                .map(|(_, value)| value.clone())
        };

        assert_eq!(get("WLR_BACKENDS"), Some("headless".into()));
        assert_eq!(get("WLR_LIBINPUT_NO_DEVICES"), Some("1".into()));
        assert_eq!(get("WLR_RENDERER"), Some("pixman".into()));
        assert_eq!(get("XDG_RUNTIME_DIR"), Some(dir.as_os_str().to_owned()));
        // Nothing that could point sway at another session is set for it.
        for var in FOREIGN_SESSION_VARS {
            assert_eq!(get(var), None, "{var} must not be set for sway");
        }
    }

    #[test]
    fn every_foreign_session_variable_is_scrubbed() {
        for var in [
            "DISPLAY",
            "HYPRLAND_INSTANCE_SIGNATURE",
            "SWAYSOCK",
            "WAYLAND_DISPLAY",
            "WAYLAND_SOCKET",
        ] {
            assert!(
                FOREIGN_SESSION_VARS.contains(&var),
                "{var} must be removed from sway's and the test's environment"
            );
        }
    }

    #[test]
    fn the_sway_config_runs_nothing_and_binds_nothing() {
        assert!(!SWAY_CONFIG.contains("exec"));
        assert!(!SWAY_CONFIG.contains("bindsym"));
        assert!(!SWAY_CONFIG.contains("bar"));
    }

    #[test]
    fn find_wayland_socket_ignores_the_lock_file_and_other_names() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        assert_eq!(find_wayland_socket(dir.path()), None);

        fs::write(dir.path().join("wayland-1.lock"), "").unwrap();
        fs::write(dir.path().join("wayland-"), "").unwrap();
        fs::write(dir.path().join("sway-ipc.1000.1.sock"), "").unwrap();
        assert_eq!(find_wayland_socket(dir.path()), None);

        fs::write(dir.path().join("wayland-1"), "").unwrap();
        assert_eq!(
            find_wayland_socket(dir.path()),
            Some("wayland-1".to_owned())
        );
    }

    #[test]
    fn the_guard_refuses_names_that_are_not_bare() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        for display in ["", "/run/user/1000/wayland-1", "../wayland-1", "a/b"] {
            assert!(
                check_private_socket(dir.path(), display, None).is_err(),
                "{display:?} must be refused"
            );
        }
    }

    #[test]
    fn the_guard_refuses_a_name_with_no_socket_behind_it() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        assert!(check_private_socket(dir.path(), "wayland-1", None).is_err());
        // A regular file is not a socket.
        fs::write(dir.path().join("wayland-1"), "").unwrap();
        assert!(check_private_socket(dir.path(), "wayland-1", None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_guard_accepts_a_socket_inside_the_private_directory() {
        use std::os::unix::net::UnixListener;
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let _listener = UnixListener::bind(dir.path().join("wayland-1")).unwrap();

        assert!(check_private_socket(dir.path(), "wayland-1", None).is_ok());
        // An unrelated inherited runtime directory is fine.
        let elsewhere = freminal_common::test_temp::tempdir().unwrap();
        assert!(
            check_private_socket(dir.path(), "wayland-1", Some(elsewhere.path().as_os_str()))
                .is_ok()
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_guard_refuses_the_inherited_runtime_directory() {
        use std::os::unix::net::UnixListener;
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let _listener = UnixListener::bind(dir.path().join("wayland-1")).unwrap();

        assert!(
            check_private_socket(dir.path(), "wayland-1", Some(dir.path().as_os_str())).is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_guard_refuses_a_symlink_that_leaves_the_private_directory() {
        use std::os::unix::net::UnixListener;
        let private = freminal_common::test_temp::tempdir().unwrap();
        let foreign = freminal_common::test_temp::tempdir().unwrap();
        let _listener = UnixListener::bind(foreign.path().join("wayland-0")).unwrap();
        std::os::unix::fs::symlink(
            foreign.path().join("wayland-0"),
            private.path().join("wayland-1"),
        )
        .unwrap();

        assert!(check_private_socket(private.path(), "wayland-1", None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_timeout_kills_the_grandchildren_as_well_as_the_child() {
        use std::io::Read;
        use std::process::{Command, Stdio};
        use std::sync::mpsc;
        use std::time::Duration;

        // The shell starts a long `sleep` that inherits the stdout pipe. The
        // pipe stays open for as long as any process in the tree is alive.
        let mut command = Command::new("sh");
        command
            .args(["-c", "sleep 60 & wait"])
            .stdout(Stdio::piped());
        own_process_group(&mut command);
        let mut child = command.spawn().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (closed, pipe_closed) = mpsc::channel();
        std::thread::spawn(move || {
            let mut sink = Vec::new();
            let _ = stdout.read_to_end(&mut sink);
            let _ = closed.send(());
        });

        let error = wait_with_timeout(
            &mut child,
            "the sleeper",
            Duration::from_millis(300),
            &AtomicBool::new(false),
        )
        .unwrap_err();

        assert!(error.to_string().contains("did not finish"), "{error}");
        assert!(
            pipe_closed.recv_timeout(Duration::from_secs(20)).is_ok(),
            "a process in the group outlived the timeout"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_child_that_finishes_in_time_is_left_alone() {
        use std::process::Command;
        use std::time::Duration;

        let mut command = Command::new("sh");
        command.args(["-c", "exit 3"]);
        own_process_group(&mut command);
        let mut child = command.spawn().unwrap();

        let status = wait_with_timeout(
            &mut child,
            "the shell",
            Duration::from_secs(30),
            &AtomicBool::new(false),
        )
        .unwrap();

        assert_eq!(status.code(), Some(3));
    }

    #[cfg(unix)]
    #[test]
    fn an_interrupt_kills_the_whole_group_without_waiting_for_the_timeout() {
        use std::io::Read;
        use std::process::{Command, Stdio};
        use std::sync::mpsc;
        use std::time::Duration;

        let mut command = Command::new("sh");
        command
            .args(["-c", "sleep 60 & wait"])
            .stdout(Stdio::piped());
        own_process_group(&mut command);
        let mut child = command.spawn().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (closed, pipe_closed) = mpsc::channel();
        std::thread::spawn(move || {
            let mut sink = Vec::new();
            let _ = stdout.read_to_end(&mut sink);
            let _ = closed.send(());
        });
        let interrupted = AtomicBool::new(false);

        let error = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                interrupted.store(true, Ordering::Relaxed);
            });
            // A timeout far beyond the test's own limit: only the flag ends it.
            wait_with_timeout(
                &mut child,
                "the sleeper",
                Duration::from_secs(600),
                &interrupted,
            )
            .unwrap_err()
        });

        assert!(error.to_string().contains("interrupted"), "{error}");
        assert!(
            pipe_closed.recv_timeout(Duration::from_secs(20)).is_ok(),
            "a process in the group outlived the interrupt"
        );
    }

    #[cfg(unix)]
    #[test]
    fn sigint_sigterm_and_sighup_set_the_interrupt_flag() {
        use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
        use std::time::{Duration, Instant};

        for signal in [SIGHUP, SIGINT, SIGTERM] {
            let flag = install_interrupt_flag().unwrap();
            assert!(!flag.load(Ordering::Relaxed));

            signal_hook::low_level::raise(signal).unwrap();

            let started = Instant::now();
            while !flag.load(Ordering::Relaxed) {
                assert!(
                    started.elapsed() < Duration::from_secs(10),
                    "signal {signal} did not set the flag"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}
