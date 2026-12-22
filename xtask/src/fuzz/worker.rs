// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Keeping the output of failed libFuzzer fork-mode jobs.
//!
//! # Why this exists
//!
//! With `-fork=N -ignore_crashes=1` (`--on-crash keep-going`) libFuzzer starts
//! each job as `<argv[0]> <flags> <job corpus> >LOG 2>&1` through `popen`,
//! copies only the log lines containing `ERROR:` or `runtime error:` to its own
//! output, then deletes the log. A Rust panic message and its backtrace contain
//! neither string, so a crash found by a fork job arrives as a bare
//! `deadly signal` line and the cause is lost.
//!
//! libFuzzer cannot be told to keep those logs, but it runs the parent's own
//! `argv[0]` for every job. So under keep-going the fuzz binary is started with
//! `argv[0]` set to this executable (see [`WorkerSetup`]); every job then
//! lands in [`worker_main`], which runs the real binary with the same
//! arguments and output, waits, and keeps the tail of the job log when the job
//! did not end cleanly. After the run [`finish`] names each kept log after the
//! artifact it records.
//!
//! libFuzzer re-running `argv[0]` for fork jobs is an implementation detail,
//! not a documented interface. Every worker invocation therefore appends one
//! byte to a counter file, and a run in which nothing was counted is reported
//! (see [`jobs_warning`]) instead of silently keeping no logs.
//!
//! # Safe fallback
//!
//! Whenever the trick cannot be set up, or the worker cannot start the real
//! binary, the job runs exactly as it would without the worker: the parent runs
//! the binary directly, and the worker replaces itself with it (`exec`).

use std::{
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::Write,
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd},
        unix::{
            fs::FileExt,
            process::{CommandExt, ExitStatusExt},
        },
    },
    process::{Command, Stdio},
};

use color_eyre::{eyre::Context, Result};

use super::{artifacts::finding_kind, sandbox::Sandbox};

/// The environment variable naming the real fuzz binary a worker runs.
///
/// Its presence is what makes `xtask` act as a worker instead of a build tool.
pub(super) const BINARY_ENV: &str = "FREMINAL_FUZZ_WORKER_BINARY";

/// The environment variable naming the directory a worker keeps logs in and
/// counts its invocations in.
pub(super) const LOG_DIR_ENV: &str = "FREMINAL_FUZZ_WORKER_LOG_DIR";

/// The directory, inside a target's artifacts directory, holding kept logs.
const LOG_DIR_NAME: &str = "worker-logs";

/// The job counter inside the log directory: every worker invocation appends
/// one byte (`O_APPEND`, so concurrent workers never overwrite each other), so
/// the file's length is the number of fork jobs that ran through a worker.
const JOBS_FILE: &str = ".jobs";

/// The file in a target's artifacts directory that records the job count of the
/// last keep-going run: a decimal number and a newline.
const COUNT_FILE: &str = "fork-worker-jobs";

/// The most `*.log` files the log directory may hold before a worker stops
/// keeping more.
///
/// A pathological run (every job failing at start) would otherwise write one
/// log per job, hundreds in seconds. The check is made by each worker on its
/// own, so concurrent workers can overshoot it by the number of jobs.
#[cfg(unix)]
const MAX_KEPT_LOGS: usize = 64;

/// The most bytes a worker keeps of one job log: the **tail**, because a panic
/// and its backtrace come last.
#[cfg(unix)]
const MAX_LOG_BYTES: u64 = 256 * 1024;

/// The marker libFuzzer prints, after the `artifact_prefix` text on the same
/// line, when it saves a finding: `Test unit written to <path>`.
const WRITTEN_MARKER: &str = "Test unit written to ";

/// How to start a keep-going run so that every fork job runs through a worker.
#[derive(Debug)]
pub(super) struct WorkerSetup {
    /// The `xtask` executable, used as the fuzz process's `argv[0]`.
    pub(super) exe: PathBuf,
    /// The directory kept logs and the job counter live in.
    pub(super) log_dir: PathBuf,
}

impl WorkerSetup {
    /// The environment a worker needs to find the real binary and the log
    /// directory.
    pub(super) fn env(&self, binary: &Path) -> Vec<(&'static str, std::ffi::OsString)> {
        vec![
            (BINARY_ENV, binary.as_os_str().to_owned()),
            (LOG_DIR_ENV, self.log_dir.as_os_str().to_owned()),
        ]
    }
}

/// The log directory of the target whose artifacts directory is `artifacts`.
pub(super) fn log_dir_of(artifacts: &Path) -> PathBuf {
    artifacts.join(LOG_DIR_NAME)
}

/// Remove `path`, treating "not there" as success.
fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// The `xtask` executable the fuzz process should present as its `argv[0]`.
///
/// Under bubblewrap the executable must be visible inside the sandbox, whose
/// `/tmp` is a private tmpfs.
#[cfg(unix)]
fn worker_exe(sandbox: Sandbox) -> Result<PathBuf> {
    use super::sandbox::ensure_inputs_visible;
    let exe = std::env::current_exe()
        .and_then(fs::canonicalize)
        .wrap_err("could not locate the xtask executable")?;
    ensure_inputs_visible(sandbox, &[&exe])?;
    Ok(exe)
}

/// Worker mode is Unix-only: it needs `argv[0]` substitution and `exec`.
#[cfg(not(unix))]
fn worker_exe(_sandbox: Sandbox) -> Result<PathBuf> {
    color_eyre::eyre::bail!("worker logs are only kept on Unix")
}

/// Prepare a keep-going run of the target whose artifacts directory is
/// `artifacts`.
///
/// Removes the previous run's count and job counter, creates the log directory
/// and locates the executable. Returns `None`, after a warning, when the
/// substitution cannot be set up; the run then proceeds without it, the job
/// count is 0 and [`jobs_warning`] says so afterwards.
pub(super) fn begin(artifacts: &Path, sandbox: Sandbox) -> Option<WorkerSetup> {
    if let Err(err) = remove_if_exists(&artifacts.join(COUNT_FILE)) {
        tracing::warn!("could not remove the previous worker job count: {err}");
    }
    let log_dir = log_dir_of(artifacts);
    let prepared = fs::create_dir_all(&log_dir)
        .and_then(|()| remove_if_exists(&log_dir.join(JOBS_FILE)))
        .wrap_err_with(|| format!("could not prepare {}", log_dir.display()))
        .and_then(|()| worker_exe(sandbox));
    match prepared {
        Ok(exe) => Some(WorkerSetup { exe, log_dir }),
        Err(err) => {
            tracing::warn!(
                "fork-job logs will not be kept; running the fuzz binary directly: {err:#}"
            );
            None
        }
    }
}

/// What a keep-going run left behind, as counted by [`finish`].
#[derive(Debug, PartialEq, Eq)]
pub(super) struct WorkerReport {
    /// How many fork jobs ran through a worker.
    pub(super) jobs: u64,
    /// How many logs the log directory holds.
    pub(super) kept: usize,
}

/// The kept log name for a worker's log: `<artifact>.log` when the log records
/// the finding libFuzzer saved, `None` when it records none.
///
/// The artifact is the **last** `Test unit written to <path>` line, reduced to
/// its file name, and only a name [`finding_kind`] recognises is accepted.
fn named_after_artifact(log: &str) -> Option<String> {
    let line = log
        .lines()
        .rev()
        .find(|line| line.contains(WRITTEN_MARKER))?;
    let written = line.split_once(WRITTEN_MARKER)?.1.trim();
    let name = Path::new(written).file_name()?.to_str()?;
    finding_kind(name)?;
    Some(format!("{name}.log"))
}

/// The `*.log` files in `log_dir`, sorted. A missing directory holds none.
fn kept_logs(log_dir: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(log_dir) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        other => other?,
    };
    let mut logs = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "log") {
            logs.push(path);
        }
    }
    logs.sort();
    Ok(logs)
}

/// Rename each unnamed `worker-*.log` after the artifact it records.
///
/// A log whose artifact already has a log (the same input found twice) is
/// deleted: the first one already says what the crash is. A log that records no
/// artifact keeps its `worker-` name.
fn name_logs(log_dir: &Path) -> io::Result<()> {
    for path in kept_logs(log_dir)? {
        let unnamed = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("worker-"));
        if !unnamed {
            continue;
        }
        let contents = fs::read(&path)?;
        let Some(named) = named_after_artifact(&String::from_utf8_lossy(&contents)) else {
            continue;
        };
        let target = log_dir.join(named);
        if target.exists() {
            fs::remove_file(&path)?;
        } else {
            fs::rename(&path, &target)?;
        }
    }
    Ok(())
}

/// Finish a keep-going run of the target whose artifacts directory is
/// `artifacts`: write the job count, remove the counter and name the kept logs.
///
/// This runs whatever the fuzz run's result was, and also when [`begin`]
/// returned `None` (the count is then 0). The count file is written first so a
/// failure while naming logs cannot lose it. A failure here is the caller's to
/// report; it must not turn a finished fuzz run into a failed one.
pub(super) fn finish(artifacts: &Path) -> Result<WorkerReport> {
    let log_dir = log_dir_of(artifacts);
    let jobs_file = log_dir.join(JOBS_FILE);
    let jobs = fs::metadata(&jobs_file).map_or(0, |meta| meta.len());
    let count_file = artifacts.join(COUNT_FILE);
    fs::write(&count_file, format!("{jobs}\n"))
        .wrap_err_with(|| format!("could not write {}", count_file.display()))?;
    remove_if_exists(&jobs_file)
        .wrap_err_with(|| format!("could not remove {}", jobs_file.display()))?;
    name_logs(&log_dir)
        .wrap_err_with(|| format!("could not name logs in {}", log_dir.display()))?;
    let kept = kept_logs(&log_dir)
        .wrap_err_with(|| format!("could not list {}", log_dir.display()))?
        .len();
    Ok(WorkerReport { jobs, kept })
}

/// The warning for a keep-going run of `target` in which `jobs` fork jobs ran
/// through a worker, or `None` when some did.
pub(super) fn jobs_warning(target: &str, jobs: u64) -> Option<String> {
    (jobs == 0).then(|| {
        format!(
            "`{target}`: no fork job ran through the xtask worker, so crash logs of fork jobs \
             were not kept; libFuzzer may have stopped running argv[0] for fork jobs, or the \
             worker could not be set up"
        )
    })
}

// ---------------------------------------------------------------------------
// Worker mode
// ---------------------------------------------------------------------------

/// The exit code `sh` reports for a process killed by `signal`.
#[cfg(unix)]
const fn signal_exit_code(signal: i32) -> i32 {
    128_i32.saturating_add(signal)
}

/// How [`run_job`] ended.
#[cfg(unix)]
#[derive(Debug)]
enum JobOutcome {
    /// The real binary ran and ended with this exit code.
    Finished(i32),
    /// The real binary could not be started.
    NotStarted(io::Error),
}

/// Append one byte to the job counter. Never affects the job.
#[cfg(unix)]
fn count_job(log_dir: &Path) {
    let counted = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join(JOBS_FILE))
        .and_then(|mut file| file.write_all(b"."));
    if let Err(err) = counted {
        eprintln!("xtask worker: could not count the job: {err}");
    }
}

/// A new read-only open of the file behind `fd`, or `None` when `fd` is not a
/// regular file (a pipe or terminal cannot be re-read).
///
/// The job log is opened by libFuzzer's shell redirect (`>LOG 2>&1`), which is
/// write-only, so reading through a duplicate of the descriptor fails with
/// `EBADF`. Opening the descriptor's path instead gives a fresh open file
/// description with its own mode and offset; on Linux `/proc/self/fd` does this
/// even for a write-only descriptor or a deleted file. Elsewhere `/dev/fd` is
/// the best effort, and a failure to open it just keeps nothing.
#[cfg(unix)]
fn reopen_for_reading(fd: BorrowedFd<'_>) -> io::Result<Option<File>> {
    let is_regular = File::from(fd.try_clone_to_owned()?).metadata()?.is_file();
    if !is_regular {
        return Ok(None);
    }
    let dir = if cfg!(target_os = "linux") {
        "/proc/self/fd"
    } else {
        "/dev/fd"
    };
    File::open(format!("{dir}/{}", fd.as_raw_fd())).map(Some)
}

/// The tail of `log`, a read-only open of the job log, and how many leading
/// bytes it omits.
///
/// A positioned read keeps the offset out of it.
#[cfg(unix)]
fn read_tail(log: &File) -> io::Result<(Vec<u8>, u64)> {
    let meta = log.metadata()?;
    let omitted = meta.len().saturating_sub(MAX_LOG_BYTES);
    let size = usize::try_from(meta.len() - omitted).map_err(io::Error::other)?;
    let mut tail = vec![0_u8; size];
    let mut filled = 0;
    while let Some(rest) = tail.get_mut(filled..).filter(|rest| !rest.is_empty()) {
        let offset = omitted + u64::try_from(filled).map_err(io::Error::other)?;
        let read = log.read_at(rest, offset)?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    tail.truncate(filled);
    Ok((tail, omitted))
}

/// Keep the tail of the job log behind `log_fd` as a new
/// `worker-<pid>-<n>.log` file in `log_dir`, unless the directory already holds
/// [`MAX_KEPT_LOGS`] logs.
#[cfg(unix)]
fn keep_tail(log_fd: BorrowedFd<'_>, log_dir: &Path) -> io::Result<()> {
    if kept_logs(log_dir)?.len() >= MAX_KEPT_LOGS {
        return Ok(());
    }
    let Some(log) = reopen_for_reading(log_fd)? else {
        return Ok(());
    };
    let (tail, omitted) = read_tail(&log)?;
    // A pid is unique among live workers, so a collision means a log left by
    // an earlier process with the same pid; a handful of attempts is plenty.
    for attempt in 0_u32..1000 {
        let name = format!("worker-{}-{attempt}.log", std::process::id());
        let created = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(log_dir.join(name));
        match created {
            Ok(mut file) => {
                if omitted > 0 {
                    writeln!(
                        file,
                        "[xtask worker: the first {omitted} bytes of this job's output are omitted]"
                    )?;
                }
                return file.write_all(&tail);
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// Run one fork job: the real `binary` with `args`.
///
/// The job's output is the worker's own standard output and error (libFuzzer's
/// job log) unless `redirect` names a file, which then receives both.
///
/// The job counts itself first. A clean exit keeps nothing; any other end keeps
/// the tail of the job log (best effort: an error while keeping is reported on
/// standard error and never changes the outcome).
#[cfg(unix)]
fn run_job(
    binary: &Path,
    args: &[OsString],
    log_dir: Option<&Path>,
    redirect: Option<&File>,
) -> JobOutcome {
    if let Some(dir) = log_dir {
        count_job(dir);
    }
    let mut command = Command::new(binary);
    command.args(args);
    if let Some(file) = redirect {
        let streams = file
            .try_clone()
            .and_then(|out| file.try_clone().map(|err| (out, err)));
        match streams {
            Ok((out, err)) => {
                command.stdout(Stdio::from(out)).stderr(Stdio::from(err));
            }
            Err(err) => return JobOutcome::NotStarted(err),
        }
    }
    let status = match command.status() {
        Ok(status) => status,
        Err(err) => return JobOutcome::NotStarted(err),
    };
    if status.success() {
        return JobOutcome::Finished(0);
    }
    if let Some(dir) = log_dir {
        let stdout = io::stdout();
        let log_fd = redirect.map_or_else(|| stdout.as_fd(), AsFd::as_fd);
        if let Err(err) = keep_tail(log_fd, dir) {
            eprintln!("xtask worker: could not keep the job log: {err}");
        }
    }
    let code = status
        .code()
        .or_else(|| status.signal().map(signal_exit_code))
        .unwrap_or(1);
    JobOutcome::Finished(code)
}

/// Run one job and decide the worker's exit code, calling `fallback` when the
/// real binary could not be started. The decision lives apart from the `exec`
/// so tests can observe it.
#[cfg(unix)]
fn worker_job(
    binary: &Path,
    args: &[OsString],
    log_dir: Option<&Path>,
    redirect: Option<&File>,
    fallback: impl FnOnce(&Path, &[OsString]) -> i32,
) -> i32 {
    match run_job(binary, args, log_dir, redirect) {
        JobOutcome::Finished(code) => code,
        JobOutcome::NotStarted(err) => {
            eprintln!("xtask worker: could not start {}: {err}", binary.display());
            fallback(binary, args)
        }
    }
}

/// Replace this process with `binary`, so the job runs as it would without a
/// worker. Returns only when that fails, with the code `sh` reports for a
/// command that cannot be executed.
#[cfg(unix)]
fn exec_fallback(binary: &Path, args: &[OsString]) -> i32 {
    let err = Command::new(binary).args(args).exec();
    eprintln!("xtask worker: could not run {}: {err}", binary.display());
    127
}

/// Act as a fuzz worker if [`BINARY_ENV`] is set: run the job and return the
/// exit code the process must exit with. Returns `None` for a normal `xtask`
/// invocation.
///
/// Called first in `main`, before argument parsing, so a worker's command line
/// (libFuzzer's flags) is never parsed as `xtask`'s.
#[cfg(unix)]
pub fn worker_main() -> Option<i32> {
    let binary = PathBuf::from(std::env::var_os(BINARY_ENV).filter(|value| !value.is_empty())?);
    let log_dir = std::env::var_os(LOG_DIR_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    Some(worker_job(
        &binary,
        &args,
        log_dir.as_deref(),
        None,
        exec_fallback,
    ))
}

/// Worker mode is Unix-only; elsewhere `xtask` is never a worker.
#[cfg(not(unix))]
pub const fn worker_main() -> Option<i32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_written_artifact_names_the_log() {
        let log = "INFO: x\n\
                   artifact_prefix='/a/t/'; Test unit written to /a/t/crash-aaa\n\
                   noise\n\
                   artifact_prefix='/a/t/'; Test unit written to /a/t/oom-bbb\n\
                   tail\n";
        assert_eq!(named_after_artifact(log), Some("oom-bbb.log".to_owned()));
    }

    #[test]
    fn every_finding_kind_names_a_log() {
        for name in [
            "crash-1",
            "oom-2",
            "timeout-3",
            "leak-4",
            "slow-unit-5",
            "crash-minimized-6",
        ] {
            let log = format!("Test unit written to /a/t/{name}\n");
            assert_eq!(named_after_artifact(&log), Some(format!("{name}.log")));
        }
    }

    #[test]
    fn a_log_without_a_written_line_has_no_artifact_name() {
        assert_eq!(named_after_artifact(""), None);
        assert_eq!(
            named_after_artifact("thread panicked at x\nbacktrace\n"),
            None
        );
    }

    #[test]
    fn an_unrecognised_artifact_name_is_not_used() {
        assert_eq!(
            named_after_artifact("Test unit written to /a/t/not-a-finding\n"),
            None
        );
        assert_eq!(
            named_after_artifact("Test unit written to /a/t/\n"),
            None,
            "a directory has no file name"
        );
    }

    #[test]
    fn the_last_written_line_decides_even_when_an_earlier_one_is_valid() {
        let log = "Test unit written to /a/t/crash-aaa\nTest unit written to /a/t/odd\n";
        assert_eq!(named_after_artifact(log), None);
    }

    #[test]
    fn the_job_warning_appears_only_for_a_zero_count() {
        let warning = jobs_warning("terminal_state", 0).unwrap();
        assert!(warning.contains("terminal_state"), "{warning}");
        assert!(
            warning.contains("no fork job ran through the xtask worker"),
            "{warning}"
        );
        assert_eq!(jobs_warning("terminal_state", 1), None);
        assert_eq!(jobs_warning("terminal_state", 800), None);
    }

    #[test]
    fn setup_env_names_the_binary_and_the_log_directory() {
        let setup = WorkerSetup {
            exe: PathBuf::from("/x/xtask"),
            log_dir: PathBuf::from("/a/t/worker-logs"),
        };
        assert_eq!(
            setup.env(Path::new("/f/bin")),
            vec![
                ("FREMINAL_FUZZ_WORKER_BINARY", "/f/bin".into()),
                ("FREMINAL_FUZZ_WORKER_LOG_DIR", "/a/t/worker-logs".into()),
            ]
        );
    }

    /// Kept logs written by workers are named after their artifacts; a
    /// duplicate is dropped, an unnamed one keeps its name, and the count file
    /// and warning follow the counter.
    #[test]
    fn finish_counts_jobs_names_logs_and_drops_duplicates() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let artifacts = dir.path();
        let logs = artifacts.join(LOG_DIR_NAME);
        fs::create_dir(&logs).unwrap();
        fs::write(logs.join(JOBS_FILE), b"....").unwrap();
        fs::write(
            logs.join("worker-1-0.log"),
            "panic A\nTest unit written to /a/t/crash-aaa\n",
        )
        .unwrap();
        fs::write(
            logs.join("worker-2-0.log"),
            "panic A again\nTest unit written to /a/t/crash-aaa\n",
        )
        .unwrap();
        fs::write(logs.join("worker-3-0.log"), "no artifact here\n").unwrap();
        fs::write(
            logs.join("worker-4-0.log"),
            "Test unit written to /a/t/oom-bbb\n",
        )
        .unwrap();

        let report = finish(artifacts).unwrap();
        assert_eq!(report, WorkerReport { jobs: 4, kept: 3 });
        assert_eq!(
            fs::read_to_string(artifacts.join(COUNT_FILE)).unwrap(),
            "4\n"
        );
        assert!(!logs.join(JOBS_FILE).exists(), "the counter is removed");
        let mut names: Vec<String> = kept_logs(&logs)
            .unwrap()
            .iter()
            .filter_map(|path| path.file_name()?.to_str().map(str::to_owned))
            .collect();
        names.sort();
        assert_eq!(names, ["crash-aaa.log", "oom-bbb.log", "worker-3-0.log"]);
        assert!(
            fs::read_to_string(logs.join("crash-aaa.log"))
                .unwrap()
                .starts_with("panic A\n"),
            "the first log of a finding is the one kept"
        );
    }

    #[test]
    fn finish_without_a_counter_writes_zero() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let report = finish(dir.path()).unwrap();
        assert_eq!(report, WorkerReport { jobs: 0, kept: 0 });
        assert_eq!(
            fs::read_to_string(dir.path().join(COUNT_FILE)).unwrap(),
            "0\n"
        );
    }

    #[test]
    fn begin_removes_the_previous_count_and_counter() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let artifacts = dir.path();
        let logs = artifacts.join(LOG_DIR_NAME);
        fs::create_dir(&logs).unwrap();
        fs::write(logs.join(JOBS_FILE), b"..").unwrap();
        fs::write(artifacts.join(COUNT_FILE), "2\n").unwrap();
        let setup = begin(artifacts, Sandbox::None);
        assert!(!logs.join(JOBS_FILE).exists());
        assert!(!artifacts.join(COUNT_FILE).exists());
        assert_eq!(setup.is_some(), cfg!(unix));
    }

    #[cfg(unix)]
    mod worker {
        use std::os::unix::fs::PermissionsExt;

        use super::*;

        fn stub(dir: &Path, name: &str, body: &str) -> PathBuf {
            let path = dir.join(name);
            fs::write(&path, format!("#!/usr/bin/env sh\n{body}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        /// Run a job with its output in a fresh file; returns the code, the
        /// kept logs' contents (sorted by name) and the counter length.
        fn run(dir: &Path, binary: &Path, args: &[&str]) -> (i32, Vec<String>, u64) {
            let logs = dir.join("logs");
            fs::create_dir_all(&logs).unwrap();
            let before = fs::metadata(logs.join(JOBS_FILE)).map_or(0, |m| m.len());
            // Write-only, like the redirect libFuzzer's shell opens for a job log.
            let out = File::options()
                .write(true)
                .create(true)
                .truncate(true)
                .open(dir.join("job.log"))
                .unwrap();
            let args: Vec<OsString> = args.iter().map(OsString::from).collect();
            let code = worker_job(binary, &args, Some(&logs), Some(&out), |_, _| {
                panic!("the fallback must not run")
            });
            let kept = kept_logs(&logs)
                .unwrap()
                .iter()
                .map(|path| fs::read_to_string(path).unwrap())
                .collect();
            let counted = fs::metadata(logs.join(JOBS_FILE)).unwrap().len() - before;
            (code, kept, counted)
        }

        /// Output kept, exit codes mirrored and the size cap.
        fn a_worker_keeps_the_tail_of_a_failed_job_only() {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            let d = dir.path();
            let big = d.join("big");
            fs::write(&big, format!("{}END\n", "a".repeat(300_000))).unwrap();
            let clean = stub(d, "clean", "echo fine; exit 0");
            let failing = stub(d, "failing", "echo boom; echo oops >&2; exit 3");
            let signalled = stub(d, "signalled", "echo dying; kill -9 $$");
            let loud = stub(d, "loud", &format!("cat {}; exit 77", big.display()));
            let args = stub(d, "args", "echo \"$1 $2\"; exit 5");

            // A clean exit counts the job and keeps nothing.
            let (code, kept, counted) = run(d, &clean, &[]);
            assert_eq!((code, kept.len(), counted), (0, 0, 1));

            // A failing exit keeps the whole output (both streams) and mirrors
            // the code; arguments reach the binary.
            let (code, kept, counted) = run(d, &failing, &[]);
            assert_eq!(code, 3);
            assert_eq!(counted, 1);
            assert_eq!(kept.len(), 1);
            assert!(
                kept[0].contains("boom\n") && kept[0].contains("oops\n"),
                "{}",
                kept[0]
            );
            let (code, kept, _) = run(d, &args, &["-x", "dir"]);
            assert_eq!(code, 5);
            assert!(kept.last().unwrap().contains("-x dir"));

            // A signal exit is reported as `sh` would: 128 + the signal.
            let (code, kept, _) = run(d, &signalled, &[]);
            assert_eq!(code, 137);
            assert!(kept.last().unwrap().contains("dying"));

            // The size cap keeps the tail and says how much was omitted.
            let before = kept_logs(&d.join("logs")).unwrap().len();
            let (code, kept, _) = run(d, &loud, &[]);
            assert_eq!(code, 77);
            assert_eq!(kept.len(), before + 1);
            let tail = kept.last().unwrap();
            let omitted = 300_004 - 256 * 1024;
            let note = format!(
                "[xtask worker: the first {omitted} bytes of this job's output are omitted]\n"
            );
            assert!(tail.starts_with(&note), "{}", &tail[..80]);
            assert!(tail.ends_with("aEND\n"));
            assert_eq!(tail.len(), note.len() + 256 * 1024);
        }

        fn a_worker_stops_keeping_logs_at_the_count_cap() {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            let d = dir.path();
            let failing = stub(d, "failing", "exit 3");
            let logs = d.join("logs");
            fs::create_dir(&logs).unwrap();
            for n in 0..MAX_KEPT_LOGS {
                fs::write(logs.join(format!("old-{n}.log")), "x").unwrap();
            }
            let (code, kept, counted) = run(d, &failing, &[]);
            assert_eq!((code, kept.len(), counted), (3, MAX_KEPT_LOGS, 1));
            fs::remove_file(logs.join("old-0.log")).unwrap();
            let (_, kept, _) = run(d, &failing, &[]);
            assert_eq!(
                kept.len(),
                MAX_KEPT_LOGS,
                "one slot was free, so one log is kept"
            );
        }

        fn a_worker_that_cannot_start_the_binary_falls_back_to_running_it() {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            let logs = dir.path().join("logs");
            fs::create_dir(&logs).unwrap();
            let missing = dir.path().join("missing");
            let args = [OsString::from("-a")];
            let mut seen = None;
            let code = worker_job(&missing, &args, Some(&logs), None, |binary, args| {
                seen = Some((binary.to_owned(), args.to_vec()));
                42
            });
            assert_eq!(code, 42, "the fallback decides the exit code");
            assert_eq!(seen, Some((missing, args.to_vec())));
            assert_eq!(
                fs::metadata(logs.join(JOBS_FILE)).unwrap().len(),
                1,
                "the invocation is counted even when the binary cannot start"
            );
            assert_eq!(kept_logs(&logs).unwrap().len(), 0);
        }

        // One test, run sequentially: writing and then executing a script from
        // several threads races with `fork` (ETXTBSY), so the scenarios share a
        // thread.
        #[test]
        fn worker_scenarios_run_in_sequence() {
            a_worker_keeps_the_tail_of_a_failed_job_only();
            a_worker_stops_keeping_logs_at_the_count_cap();
            a_worker_that_cannot_start_the_binary_falls_back_to_running_it();
            a_missing_log_directory_does_not_stop_the_job();
        }

        #[test]
        fn the_tail_of_a_write_only_job_log_can_be_read() {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            let path = dir.path().join("job.log");
            let mut out = File::options()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&path)
                .unwrap();
            out.write_all(b"panic message\nstack backtrace:\n").unwrap();
            assert!(
                out.read_at(&mut [0_u8; 1], 0).is_err(),
                "the descriptor itself cannot be read, which is the point"
            );
            let log = reopen_for_reading(out.as_fd()).unwrap().unwrap();
            let (tail, omitted) = read_tail(&log).unwrap();
            assert_eq!(
                (tail.as_slice(), omitted),
                (&b"panic message\nstack backtrace:\n"[..], 0)
            );
        }

        #[test]
        fn a_pipe_is_not_reopened() {
            let (reader, writer) = io::pipe().unwrap();
            assert!(reopen_for_reading(writer.as_fd()).unwrap().is_none());
            drop(reader);
        }

        #[test]
        fn the_exec_fallback_reports_127_when_the_binary_cannot_run() {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            assert_eq!(exec_fallback(&dir.path().join("missing"), &[]), 127);
        }

        fn a_missing_log_directory_does_not_stop_the_job() {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            let failing = stub(dir.path(), "failing", "exit 4");
            let out = File::create(dir.path().join("out")).unwrap();
            let code = worker_job(
                &failing,
                &[],
                Some(&dir.path().join("no-such-dir")),
                Some(&out),
                |_, _| panic!("the fallback must not run"),
            );
            assert_eq!(code, 4);
        }

        #[test]
        fn signal_exit_codes_follow_the_shell_convention() {
            assert_eq!(signal_exit_code(9), 137);
            assert_eq!(signal_exit_code(6), 134);
        }
    }
}
