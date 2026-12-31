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
//! did not end cleanly. A log that records the finding libFuzzer saved is
//! written straight to `<artifact>.log` (a second log of the same finding is
//! dropped); one that records none is kept as `worker-<pid>-<n>.log`, and
//! [`finish`] renames any such log that turns out to name an artifact. A slow
//! unit does not name a failed job's log.
//!
//! A job that ends cleanly keeps no log, but the duration libFuzzer printed
//! for a slow unit exists nowhere else: from the tail of every job log, the two
//! lines that report each slow unit are written to `<artifact>.log`, counted
//! apart so that slow units never use the slot of a failed job's log.
//!
//! A worker never changes its job's exit code: reporting problems and keeping
//! the log are best effort, and a panic while keeping is caught.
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

use super::{
    artifacts::{finding_kind, FindingKind},
    sandbox::Sandbox,
};

/// The environment variable naming the real fuzz binary a worker runs.
///
/// Its presence is what makes `xtask` act as a worker instead of a build tool.
pub(super) const BINARY_ENV: &str = "FREMINAL_FUZZ_WORKER_BINARY";

/// The environment variable naming the directory a worker keeps logs in and
/// counts its invocations in.
pub(super) const LOG_DIR_ENV: &str = "FREMINAL_FUZZ_WORKER_LOG_DIR";

/// The directory, inside a target's artifacts directory, holding kept logs.
pub(super) const LOG_DIR_NAME: &str = "worker-logs";

/// The job counter inside the log directory: every worker invocation appends
/// one byte (`O_APPEND`, so concurrent workers never overwrite each other), so
/// the file's length is the number of fork jobs that ran through a worker.
const JOBS_FILE: &str = ".jobs";

/// The file in a target's artifacts directory that records the job count of the
/// last keep-going run: a decimal number and a newline.
const COUNT_FILE: &str = "fork-worker-jobs";

/// The kept-log counter inside the log directory: every log of a failed job
/// that a worker keeps in this run appends one byte (`O_APPEND`), so the file's
/// length is the number of those kept so far. [`begin`] resets it.
const KEPT_FILE: &str = ".kept";

/// Like [`KEPT_FILE`], for the slow-unit reports kept in this run.
const SLOW_KEPT_FILE: &str = ".kept-slow";

/// The prefix of a kept log that is not (yet) named after an artifact.
const UNNAMED_PREFIX: &str = "worker-";

/// The most logs one run may keep before a worker stops keeping more.
///
/// A pathological run (every job failing at start) would otherwise write one
/// log per job, hundreds in seconds. The check is made by each worker on its
/// own, so concurrent workers can overshoot it by the number of jobs. Logs left
/// by earlier runs do not count.
#[cfg(unix)]
const MAX_KEPT_LOGS: u64 = 64;

/// The most slow-unit reports one run may keep, with the same overshoot as
/// [`MAX_KEPT_LOGS`].
#[cfg(unix)]
const MAX_KEPT_SLOW_LOGS: u64 = 64;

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

/// Whether this platform can keep the log of a fork job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LogKeeping {
    /// A job's write-only log can be opened again for reading.
    Supported,
    /// It cannot, so the worker is not used at all.
    Unsupported,
}

/// The [`LogKeeping`] of the operating system named `os`, as in
/// [`std::env::consts::OS`].
///
/// Only Linux's `/proc/self/fd/N` opens the file anew with its own access
/// mode. On macOS and the BSDs `/dev/fd/N` duplicates the descriptor, write-only
/// mode included, so the read-only open of a job log fails; Windows has neither
/// `argv[0]` substitution nor `exec`.
fn log_keeping(os: &str) -> LogKeeping {
    match os {
        "linux" => LogKeeping::Supported,
        _ => LogKeeping::Unsupported,
    }
}

/// How a keep-going run starts, as decided by [`begin`].
#[derive(Debug)]
pub(super) enum WorkerStart {
    /// Every fork job runs through a worker.
    Engaged(WorkerSetup),
    /// The substitution could not be set up on a platform that supports it
    /// (a warning was logged); the run proceeds without it and [`jobs_warning`]
    /// says so afterwards.
    Refused,
    /// This platform cannot keep fork-job logs; nothing was touched and
    /// nothing about the worker is reported.
    Unsupported,
}

impl WorkerStart {
    /// The setup to run the fuzz binary with, when the worker is engaged.
    pub(super) const fn setup(&self) -> Option<&WorkerSetup> {
        match self {
            Self::Engaged(setup) => Some(setup),
            Self::Refused | Self::Unsupported => None,
        }
    }

    /// Whether the worker's job count and kept logs are worth reporting.
    pub(super) const fn reports_logs(&self) -> bool {
        match self {
            Self::Engaged(_) | Self::Refused => true,
            Self::Unsupported => false,
        }
    }
}

/// Prepare a keep-going run of the target whose artifacts directory is
/// `artifacts`, on the running operating system.
pub(super) fn begin(artifacts: &Path, sandbox: Sandbox) -> WorkerStart {
    begin_for(std::env::consts::OS, artifacts, sandbox)
}

/// [`begin`] for the operating system named `os`.
///
/// On an unsupported platform nothing is touched: no log directory is created
/// and no counter is removed, since no worker will ever write them. Elsewhere
/// it removes the previous run's count, job counter and kept-log counters, and
/// the unnamed logs it left (they cannot be matched to anything now; logs named
/// after an artifact stay beside the artifact), creates the log directory and
/// locates the executable. It returns [`WorkerStart::Refused`], after a
/// warning, when the substitution cannot be set up; the run then proceeds
/// without it, the job count is 0 and [`jobs_warning`] says so afterwards.
fn begin_for(os: &str, artifacts: &Path, sandbox: Sandbox) -> WorkerStart {
    if log_keeping(os) == LogKeeping::Unsupported {
        tracing::info!("fork-job logs are kept on Linux only; running the fuzz binary directly");
        return WorkerStart::Unsupported;
    }
    if let Err(err) = remove_if_exists(&artifacts.join(COUNT_FILE)) {
        tracing::warn!("could not remove the previous worker job count: {err}");
    }
    let log_dir = log_dir_of(artifacts);
    let prepared = fs::create_dir_all(&log_dir)
        .and_then(|()| remove_if_exists(&log_dir.join(JOBS_FILE)))
        .and_then(|()| remove_if_exists(&log_dir.join(KEPT_FILE)))
        .and_then(|()| remove_if_exists(&log_dir.join(SLOW_KEPT_FILE)))
        .and_then(|()| remove_unnamed_logs(&log_dir))
        .wrap_err_with(|| format!("could not prepare {}", log_dir.display()))
        .and_then(|()| worker_exe(sandbox));
    match prepared {
        Ok(exe) => WorkerStart::Engaged(WorkerSetup { exe, log_dir }),
        Err(err) => {
            tracing::warn!(
                "fork-job logs will not be kept; running the fuzz binary directly: {err:#}"
            );
            WorkerStart::Refused
        }
    }
}

/// What a keep-going run left behind, as counted by [`finish`].
#[derive(Debug, PartialEq, Eq)]
pub(super) struct WorkerReport {
    /// How many fork jobs ran through a worker.
    pub(super) jobs: u64,
    /// How many logs of failed jobs this run kept. The slow-unit reports are
    /// not counted.
    pub(super) kept: u64,
}

/// Whether the fuzz run itself completed, as far as [`finish`] is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkerRun {
    /// The fuzz binary ran to its end (with or without findings).
    Completed,
    /// The run failed for an infrastructure reason (missing binary, bad flags,
    /// spawn failure, interruption); its job count means nothing.
    DidNotComplete,
}

/// The file name in a `Test unit written to <path>` line. `None` when the line
/// is not one, or its path has no file name.
fn written_name(line: &str) -> Option<&str> {
    let (_, written) = line.split_once(WRITTEN_MARKER)?;
    Path::new(written.trim()).file_name()?.to_str()
}

/// The kept log name for a worker's log: `<artifact>.log` when the log records
/// the failure libFuzzer saved, `None` when it records none.
///
/// The artifact is the **last** `Test unit written to <path>` line that does not
/// name a slow unit, reduced to its file name, and only a name [`finding_kind`]
/// recognises is accepted. A slow unit is not why a job failed, and naming the
/// whole log after one would take the file its own report belongs in.
fn named_after_artifact(log: &str) -> Option<String> {
    let line = log
        .lines()
        .rev()
        .filter(|line| line.contains(WRITTEN_MARKER))
        .find(|line| written_name(line).and_then(finding_kind) != Some(FindingKind::SlowUnit))?;
    let name = written_name(line)?;
    finding_kind(name)?;
    Some(format!("{name}.log"))
}

/// libFuzzer's report of one slow unit in a job log.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct SlowUnitReport<'a> {
    /// The artifact's file name.
    pub(super) name: &'a str,
    /// How long the unit took in the fuzz run, in whole seconds.
    pub(super) secs: u64,
    /// The two lines of the report, as printed.
    #[cfg(unix)]
    lines: [&'a str; 2],
}

/// The seconds in a `Slowest unit: <N> s:` line.
fn slowest_unit_secs(line: &str) -> Option<u64> {
    let digits = line.strip_prefix("Slowest unit: ")?.strip_suffix(" s:")?;
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// The slow units `log` reports: each `Slowest unit: <N> s:` line whose next
/// line says a `slow-unit-` artifact was written.
///
/// The log is untrusted text, so the artifact is reduced to its file name and
/// accepted only when [`finding_kind`] says it is a slow unit.
pub(super) fn slow_unit_reports(log: &str) -> Vec<SlowUnitReport<'_>> {
    let mut reports = Vec::new();
    let mut previous: Option<(&str, u64)> = None;
    for line in log.lines() {
        if let Some((slowest, secs)) = previous {
            // Only the Unix worker writes the lines out again.
            #[cfg(not(unix))]
            let _ = slowest;
            let name =
                written_name(line).filter(|name| finding_kind(name) == Some(FindingKind::SlowUnit));
            if let Some(name) = name {
                reports.push(SlowUnitReport {
                    name,
                    secs,
                    #[cfg(unix)]
                    lines: [slowest, line],
                });
            }
        }
        previous = slowest_unit_secs(line).map(|secs| (line, secs));
    }
    reports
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

/// Whether `path` is a log not yet named after an artifact.
fn is_unnamed_log(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(UNNAMED_PREFIX))
}

/// Delete every unnamed `worker-*.log` in `log_dir`.
fn remove_unnamed_logs(log_dir: &Path) -> io::Result<()> {
    for path in kept_logs(log_dir)? {
        if is_unnamed_log(&path) {
            remove_if_exists(&path)?;
        }
    }
    Ok(())
}

/// Rename each unnamed `worker-*.log` that records an artifact after it, and
/// return how many were deleted instead.
///
/// A log whose artifact already has a log (the same input found twice) is
/// deleted: the first one already says what the crash is. A log that records no
/// artifact keeps its `worker-` name.
fn name_logs(log_dir: &Path) -> io::Result<u64> {
    let mut deleted = 0;
    for path in kept_logs(log_dir)? {
        if !is_unnamed_log(&path) {
            continue;
        }
        let contents = fs::read(&path)?;
        let Some(named) = named_after_artifact(&String::from_utf8_lossy(&contents)) else {
            continue;
        };
        let target = log_dir.join(named);
        if target.exists() {
            fs::remove_file(&path)?;
            deleted += 1;
        } else {
            fs::rename(&path, &target)?;
        }
    }
    Ok(deleted)
}

/// Finish a keep-going run of the target whose artifacts directory is
/// `artifacts`: write the job count, remove the counters and name the kept
/// logs.
///
/// This runs whatever the fuzz run's result was, and also when [`begin`]
/// returned `None` (the count is then 0). The count file is written only when
/// `run` is [`WorkerRun::Completed`]; otherwise any count file is removed, as
/// the number would describe a run that never happened. The count file is
/// handled first so a failure while naming logs cannot lose it. A failure here
/// is the caller's to report; it must not turn a finished fuzz run into a
/// failed one.
pub(super) fn finish(artifacts: &Path, run: WorkerRun) -> Result<WorkerReport> {
    let log_dir = log_dir_of(artifacts);
    let jobs_file = log_dir.join(JOBS_FILE);
    let jobs = fs::metadata(&jobs_file).map_or(0, |meta| meta.len());
    let count_file = artifacts.join(COUNT_FILE);
    match run {
        WorkerRun::Completed => fs::write(&count_file, format!("{jobs}\n"))
            .wrap_err_with(|| format!("could not write {}", count_file.display()))?,
        WorkerRun::DidNotComplete => remove_if_exists(&count_file)
            .wrap_err_with(|| format!("could not remove {}", count_file.display()))?,
    }
    remove_if_exists(&jobs_file)
        .wrap_err_with(|| format!("could not remove {}", jobs_file.display()))?;
    let deleted = name_logs(&log_dir)
        .wrap_err_with(|| format!("could not name logs in {}", log_dir.display()))?;
    let kept_file = log_dir.join(KEPT_FILE);
    let kept = fs::metadata(&kept_file)
        .map_or(0, |meta| meta.len())
        .saturating_sub(deleted);
    remove_if_exists(&kept_file)
        .wrap_err_with(|| format!("could not remove {}", kept_file.display()))?;
    let slow_file = log_dir.join(SLOW_KEPT_FILE);
    remove_if_exists(&slow_file)
        .wrap_err_with(|| format!("could not remove {}", slow_file.display()))?;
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

/// Write a worker note to `out`, ignoring a failure to write it.
///
/// `eprintln!` panics when standard error cannot be written (a full disk or a
/// closed descriptor), and a worker must never panic: that would change the
/// job's exit code.
#[cfg(unix)]
fn note_to(out: &mut impl Write, message: &str) {
    let _ = writeln!(out, "xtask worker: {message}");
}

/// Write a worker note to standard error; see [`note_to`].
#[cfg(unix)]
fn note(message: &str) {
    note_to(&mut io::stderr(), message);
}

/// Append one byte to the counter `name` in `log_dir`.
#[cfg(unix)]
fn append_byte(log_dir: &Path, name: &str) -> io::Result<()> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join(name))
        .and_then(|mut file| file.write_all(b"."))
}

/// Append one byte to the job counter. Never affects the job.
#[cfg(unix)]
fn count_job(log_dir: &Path) {
    if let Err(err) = append_byte(log_dir, JOBS_FILE) {
        note(&format!("could not count the job: {err}"));
    }
}

/// The count in the counter `name` of `log_dir`; an unreadable counter reads
/// as 0.
#[cfg(unix)]
fn kept_count(log_dir: &Path, name: &str) -> u64 {
    fs::metadata(log_dir.join(name)).map_or(0, |meta| meta.len())
}

/// A new read-only open of the file behind `fd`, or `None` when `fd` is not a
/// regular file (a pipe or terminal cannot be re-read).
///
/// The job log is opened by libFuzzer's shell redirect (`>LOG 2>&1`), which is
/// write-only, so reading through a duplicate of the descriptor fails with
/// `EBADF`. Opening the descriptor's path instead gives a fresh open file
/// description with its own mode and offset; on Linux `/proc/self/fd` does this
/// even for a write-only descriptor or a deleted file. Elsewhere `/dev/fd/N`
/// (macOS, and fdescfs on the BSDs) duplicates the descriptor with its
/// write-only mode, so the read-only open would fail with `EACCES`: nothing is
/// reopened and `None` is returned (see [`log_keeping`]).
#[cfg(unix)]
fn reopen_for_reading(fd: BorrowedFd<'_>) -> io::Result<Option<File>> {
    if log_keeping(std::env::consts::OS) == LogKeeping::Unsupported {
        return Ok(None);
    }
    let is_regular = File::from(fd.try_clone_to_owned()?).metadata()?.is_file();
    if !is_regular {
        return Ok(None);
    }
    File::open(format!("/proc/self/fd/{}", fd.as_raw_fd())).map(Some)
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

/// Create a new log file in `log_dir`: `named` when the log records an
/// artifact, otherwise the first free `worker-<pid>-<n>.log`.
///
/// `None` means `named` already exists, so the finding already has a log.
#[cfg(unix)]
fn create_log(log_dir: &Path, named: Option<&str>) -> io::Result<Option<File>> {
    let create = |name: &str| {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(log_dir.join(name))
    };
    if let Some(name) = named {
        return match create(name) {
            Ok(file) => Ok(Some(file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => Ok(None),
            Err(err) => Err(err),
        };
    }
    // A pid is unique among live workers, so a collision means a log left by
    // an earlier process with the same pid; a handful of attempts is plenty.
    for attempt in 0_u32..1000 {
        match create(&format!(
            "{UNNAMED_PREFIX}{}-{attempt}.log",
            std::process::id()
        )) {
            Ok(file) => return Ok(Some(file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Ok(None)
}

/// Keep the tail of the job log behind `log_fd` in `log_dir`, unless this run
/// has already kept [`MAX_KEPT_LOGS`] logs.
///
/// The log is written to `<artifact>.log` when the tail records the finding
/// libFuzzer saved, else to `worker-<pid>-<n>.log`. A log of a finding that
/// already has one is dropped and uses no slot of the cap.
#[cfg(unix)]
fn keep_tail(log_fd: BorrowedFd<'_>, log_dir: &Path) -> io::Result<()> {
    if kept_count(log_dir, KEPT_FILE) >= MAX_KEPT_LOGS {
        return Ok(());
    }
    let Some(log) = reopen_for_reading(log_fd)? else {
        return Ok(());
    };
    let (tail, omitted) = read_tail(&log)?;
    let named = named_after_artifact(&String::from_utf8_lossy(&tail));
    let Some(mut file) = create_log(log_dir, named.as_deref())? else {
        return Ok(());
    };
    // Counted once the file exists, so a failed write still uses its slot.
    append_byte(log_dir, KEPT_FILE)?;
    if omitted > 0 {
        writeln!(
            file,
            "[xtask worker: the first {omitted} bytes of this job's output are omitted]"
        )?;
    }
    file.write_all(&tail)
}

/// Write each slow unit the tail of the job log behind `log_fd` reports to
/// `<artifact>.log` in `log_dir`, up to [`MAX_KEPT_SLOW_LOGS`] in this run. A
/// log that exists already is left alone and uses no slot.
#[cfg(unix)]
fn keep_slow_units(log_fd: BorrowedFd<'_>, log_dir: &Path) -> io::Result<()> {
    let Some(log) = reopen_for_reading(log_fd)? else {
        return Ok(());
    };
    let (tail, _) = read_tail(&log)?;
    let tail = String::from_utf8_lossy(&tail);
    for report in slow_unit_reports(&tail) {
        if kept_count(log_dir, SLOW_KEPT_FILE) >= MAX_KEPT_SLOW_LOGS {
            break;
        }
        let name = format!("{}.log", report.name);
        let Some(mut file) = create_log(log_dir, Some(&name))? else {
            continue;
        };
        append_byte(log_dir, SLOW_KEPT_FILE)?;
        let [slowest, written] = report.lines;
        writeln!(file, "{slowest}\n{written}")?;
    }
    Ok(())
}

/// Run `keep`, which keeps a job log, so that it can neither fail nor panic
/// into the caller: the job's exit code is already decided.
#[cfg(unix)]
fn keep_best_effort(keep: impl FnOnce() -> io::Result<()>) {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(keep)) {
        Ok(Ok(())) => {}
        Ok(Err(err)) => note(&format!("could not keep the job log: {err}")),
        Err(_) => note("could not keep the job log: internal panic"),
    }
}

/// Run one fork job: the real `binary` with `args`.
///
/// The job's output is the worker's own standard output and error (libFuzzer's
/// job log) unless `redirect` names a file, which then receives both.
///
/// The job counts itself first. A clean exit keeps only the slow units the log
/// reports; any other end also keeps the tail of the job log, first, so that it
/// is the whole log that a finding it names gets. Keeping is best effort: an
/// error or panic is reported on standard error and never changes the outcome.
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
    if let Some(dir) = log_dir {
        let stdout = io::stdout();
        let log_fd = redirect.map_or_else(|| stdout.as_fd(), AsFd::as_fd);
        if !status.success() {
            keep_best_effort(|| keep_tail(log_fd, dir));
        }
        keep_best_effort(|| keep_slow_units(log_fd, dir));
    }
    if status.success() {
        return JobOutcome::Finished(0);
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
            note(&format!("could not start {}: {err}", binary.display()));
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
    note(&format!("could not run {}: {err}", binary.display()));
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
            "crash-minimized-6",
        ] {
            let log = format!("Test unit written to /a/t/{name}\n");
            assert_eq!(named_after_artifact(&log), Some(format!("{name}.log")));
        }
    }

    #[test]
    fn a_slow_unit_never_names_a_log_and_any_failure_does() {
        let slow = "Test unit written to /a/t/slow-unit-aa\n";
        assert_eq!(named_after_artifact(slow), None);
        for name in ["crash-bb", "oom-bb", "timeout-bb", "leak-bb"] {
            let failure = format!("Test unit written to /a/t/{name}\n");
            for log in [format!("{failure}{slow}"), format!("{slow}{failure}")] {
                assert_eq!(
                    named_after_artifact(&log),
                    Some(format!("{name}.log")),
                    "{log:?}"
                );
            }
        }
    }

    #[test]
    fn finish_does_not_name_a_log_after_a_slow_unit() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let artifacts = dir.path();
        let logs = artifacts.join(LOG_DIR_NAME);
        fs::create_dir(&logs).unwrap();
        fs::write(logs.join(KEPT_FILE), b"...").unwrap();
        let slow = "Test unit written to /a/t/slow-unit-aa\n";
        fs::write(logs.join("worker-1-0.log"), slow).unwrap();
        fs::write(
            logs.join("worker-2-0.log"),
            format!("Test unit written to /a/t/crash-aaa\n{slow}"),
        )
        .unwrap();
        fs::write(
            logs.join("worker-3-0.log"),
            format!("{slow}Test unit written to /a/t/oom-bbb\n"),
        )
        .unwrap();

        let report = finish(artifacts, WorkerRun::Completed).unwrap();
        assert_eq!(report.kept, 3);
        assert!(logs.join("worker-1-0.log").is_file());
        assert!(logs.join("crash-aaa.log").is_file());
        assert!(logs.join("oom-bbb.log").is_file());
        assert!(!logs.join("slow-unit-aa.log").exists());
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
    fn each_slow_unit_report_is_read_from_a_job_log() {
        let log = "INFO: x\n\
                   Slowest unit: 12 s:\n\
                   artifact_prefix='/a b/'; Test unit written to /a b/slow-unit-aa\n\
                   Base64: eHg=\n\
                   Slowest unit: 15 s:\r\n\
                   artifact_prefix='/a/'; Test unit written to /a/slow-unit-bb\r\n";
        let found: Vec<(&str, u64)> = slow_unit_reports(log)
            .iter()
            .map(|report| (report.name, report.secs))
            .collect();
        assert_eq!(found, [("slow-unit-aa", 12), ("slow-unit-bb", 15)]);
    }

    #[test]
    fn a_slow_unit_report_needs_both_lines_and_a_slow_unit_name() {
        for log in [
            "",
            "Slowest unit: 12 s:\n",
            "Test unit written to /a/slow-unit-aa\n",
            "Slowest unit: 12 s:\nnoise\nTest unit written to /a/slow-unit-aa\n",
            "Slowest unit: 12 s:\nTest unit written to /a/crash-aa\n",
            "Slowest unit: 12 s:\nTest unit written to /a/slow-unit-aa/..\n",
            "Slowest unit:  s:\nTest unit written to /a/slow-unit-aa\n",
            "Slowest unit: +1 s:\nTest unit written to /a/slow-unit-aa\n",
            "Slowest unit: 99999999999999999999 s:\nTest unit written to /a/slow-unit-aa\n",
        ] {
            assert!(slow_unit_reports(log).is_empty(), "{log:?}");
        }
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
        fs::write(logs.join(KEPT_FILE), b"....").unwrap();
        fs::write(logs.join(SLOW_KEPT_FILE), b"..").unwrap();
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

        let report = finish(artifacts, WorkerRun::Completed).unwrap();
        assert_eq!(report, WorkerReport { jobs: 4, kept: 3 });
        assert_eq!(
            fs::read_to_string(artifacts.join(COUNT_FILE)).unwrap(),
            "4\n"
        );
        assert!(!logs.join(JOBS_FILE).exists(), "the counter is removed");
        assert!(
            !logs.join(KEPT_FILE).exists(),
            "the kept counter is removed"
        );
        assert!(
            !logs.join(SLOW_KEPT_FILE).exists(),
            "the slow-unit counter is removed"
        );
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
        let report = finish(dir.path(), WorkerRun::Completed).unwrap();
        assert_eq!(report, WorkerReport { jobs: 0, kept: 0 });
        assert_eq!(
            fs::read_to_string(dir.path().join(COUNT_FILE)).unwrap(),
            "0\n"
        );
    }

    #[test]
    fn a_run_that_did_not_complete_leaves_no_count_file() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let artifacts = dir.path();
        let logs = artifacts.join(LOG_DIR_NAME);
        fs::create_dir(&logs).unwrap();
        fs::write(artifacts.join(COUNT_FILE), "9\n").unwrap();
        fs::write(logs.join(JOBS_FILE), b"..").unwrap();
        fs::write(
            logs.join("worker-1-0.log"),
            "Test unit written to /a/t/crash-aaa\n",
        )
        .unwrap();

        finish(artifacts, WorkerRun::DidNotComplete).unwrap();
        assert!(
            !artifacts.join(COUNT_FILE).exists(),
            "a stale or zero count would raise a false worker warning"
        );
        assert!(
            logs.join("crash-aaa.log").exists(),
            "logs are still named when the run did not complete"
        );

        // With no previous count file either, none is created.
        let empty = freminal_common::test_temp::tempdir().unwrap();
        finish(empty.path(), WorkerRun::DidNotComplete).unwrap();
        assert!(!empty.path().join(COUNT_FILE).exists());
    }

    #[test]
    fn begin_removes_stale_unnamed_logs_and_the_kept_counters_only() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let artifacts = dir.path();
        let logs = artifacts.join(LOG_DIR_NAME);
        fs::create_dir(&logs).unwrap();
        fs::write(logs.join(KEPT_FILE), vec![b'.'; 70]).unwrap();
        fs::write(logs.join(SLOW_KEPT_FILE), vec![b'.'; 70]).unwrap();
        fs::write(logs.join("worker-1-0.log"), "stale\n").unwrap();
        fs::write(logs.join("worker-2-3.log"), "stale\n").unwrap();
        fs::write(logs.join("crash-aaa.log"), "named\n").unwrap();
        begin_for("linux", artifacts, Sandbox::None);
        assert!(!logs.join(KEPT_FILE).exists());
        assert!(!logs.join(SLOW_KEPT_FILE).exists());
        assert!(!logs.join("worker-1-0.log").exists());
        assert!(!logs.join("worker-2-3.log").exists());
        assert!(
            logs.join("crash-aaa.log").exists(),
            "a log named after an artifact stays beside the artifact"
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
        let start = begin_for("linux", artifacts, Sandbox::None);
        assert!(!logs.join(JOBS_FILE).exists());
        assert!(!artifacts.join(COUNT_FILE).exists());
        // Windows has no worker executable, so the start there is refused.
        assert_eq!(start.setup().is_some(), cfg!(unix));
        assert!(start.reports_logs());
    }

    #[test]
    fn only_linux_keeps_fork_job_logs() {
        assert_eq!(log_keeping("linux"), LogKeeping::Supported);
        for os in ["macos", "freebsd", "windows"] {
            assert_eq!(log_keeping(os), LogKeeping::Unsupported, "{os}");
        }
    }

    #[test]
    fn an_unsupported_platform_touches_nothing_and_reports_nothing() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let artifacts = dir.path();
        fs::write(artifacts.join(COUNT_FILE), "2\n").unwrap();
        for os in ["macos", "freebsd", "windows"] {
            let start = begin_for(os, artifacts, Sandbox::None);
            assert!(matches!(start, WorkerStart::Unsupported), "{os}");
            assert!(start.setup().is_none());
            assert!(!start.reports_logs());
        }
        assert!(!artifacts.join(LOG_DIR_NAME).exists(), "no log directory");
        assert_eq!(
            fs::read_to_string(artifacts.join(COUNT_FILE)).unwrap(),
            "2\n",
            "the previous count is left alone"
        );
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

        // Reopening a job log works on Linux only (see `log_keeping`).
        #[cfg(target_os = "linux")]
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

        // Reopening a job log works on Linux only (see `log_keeping`).
        #[cfg(target_os = "linux")]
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

        // Reopening a job log works on Linux only (see `log_keeping`).
        #[cfg(target_os = "linux")]
        fn kept_counter(logs: &Path, bytes: u64) {
            let len = usize::try_from(bytes).unwrap();
            fs::write(logs.join(KEPT_FILE), vec![b'.'; len]).unwrap();
        }

        // Reopening a job log works on Linux only (see `log_keeping`).
        #[cfg(target_os = "linux")]
        fn a_worker_stops_keeping_logs_at_the_count_cap() {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            let d = dir.path();
            let failing = stub(d, "failing", "exit 3");
            let logs = d.join("logs");
            fs::create_dir(&logs).unwrap();
            kept_counter(&logs, MAX_KEPT_LOGS);
            let (code, kept, counted) = run(d, &failing, &[]);
            assert_eq!((code, kept.len(), counted), (3, 0, 1));
            kept_counter(&logs, MAX_KEPT_LOGS - 1);
            let (_, kept, _) = run(d, &failing, &[]);
            assert_eq!(kept.len(), 1, "one slot was free, so one log is kept");
            let (_, kept, _) = run(d, &failing, &[]);
            assert_eq!(kept.len(), 1, "the slot is used, so nothing more is kept");
            assert_eq!(kept_count(&logs, KEPT_FILE), MAX_KEPT_LOGS);
        }

        // Reopening a job log works on Linux only (see `log_keeping`).
        #[cfg(target_os = "linux")]
        /// A stub job that reports each of its arguments as a slow unit and
        /// exits with `code`.
        fn slow_stub(dir: &Path, name: &str, code: i32) -> PathBuf {
            stub(
                dir,
                name,
                &format!(
                    "for unit in \"$@\"; do echo 'Slowest unit: 12 s:'; \
                     echo \"Test unit written to /a/t/$unit\"; echo other; done\nexit {code}"
                ),
            )
        }

        // Reopening a job log works on Linux only (see `log_keeping`).
        #[cfg(target_os = "linux")]
        fn two_lines(unit: &str) -> String {
            format!("Slowest unit: 12 s:\nTest unit written to /a/t/{unit}\n")
        }

        // Reopening a job log works on Linux only (see `log_keeping`).
        #[cfg(target_os = "linux")]
        fn a_clean_job_keeps_each_slow_unit_it_reports_and_nothing_else() {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            let d = dir.path();
            let logs = d.join("logs");

            let clean = stub(d, "clean", "echo fine; exit 0");
            let (code, kept, _) = run(d, &clean, &[]);
            assert_eq!((code, kept.len()), (0, 0));
            assert_eq!(kept_count(&logs, SLOW_KEPT_FILE), 0);

            let slow = slow_stub(d, "slow", 0);
            let (code, kept, _) = run(d, &slow, &["slow-unit-aa", "slow-unit-bb"]);
            assert_eq!(code, 0);
            assert_eq!(kept, [two_lines("slow-unit-aa"), two_lines("slow-unit-bb")]);
            assert!(logs.join("slow-unit-aa.log").is_file());
            assert_eq!(kept_count(&logs, SLOW_KEPT_FILE), 2);
            assert_eq!(kept_count(&logs, KEPT_FILE), 0);

            // An existing file is left alone and uses no slot.
            fs::write(logs.join("slow-unit-aa.log"), "first\n").unwrap();
            let (_, kept, _) = run(d, &slow, &["slow-unit-aa"]);
            assert_eq!(kept, ["first\n".to_owned(), two_lines("slow-unit-bb")]);
            assert_eq!(kept_count(&logs, SLOW_KEPT_FILE), 2);
        }

        // Reopening a job log works on Linux only (see `log_keeping`).
        #[cfg(target_os = "linux")]
        fn slow_units_at_their_cap_leave_a_crash_its_slot() {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            let d = dir.path();
            let logs = d.join("logs");
            fs::create_dir(&logs).unwrap();
            let used = usize::try_from(MAX_KEPT_SLOW_LOGS - 1).unwrap();
            fs::write(logs.join(SLOW_KEPT_FILE), vec![b'.'; used]).unwrap();
            kept_counter(&logs, MAX_KEPT_LOGS - 1);

            let slow = slow_stub(d, "slow", 0);
            let (_, kept, _) = run(d, &slow, &["slow-unit-aa", "slow-unit-bb"]);
            assert_eq!(kept, [two_lines("slow-unit-aa")], "one slow slot was free");
            assert_eq!(kept_count(&logs, KEPT_FILE), MAX_KEPT_LOGS - 1);

            let crash = stub(
                d,
                "crash",
                "echo panic; echo 'Test unit written to /a/t/crash-aaa'; exit 77",
            );
            let (code, kept, _) = run(d, &crash, &[]);
            assert_eq!((code, kept.len()), (77, 2));
            assert!(logs.join("crash-aaa.log").is_file());
        }

        // Reopening a job log works on Linux only (see `log_keeping`).
        #[cfg(target_os = "linux")]
        fn a_failed_job_keeps_its_whole_log_and_its_slow_units() {
            let slow = "echo 'Slowest unit: 12 s:'; \
                        echo 'Test unit written to /a/t/slow-unit-aa'";
            let crash = "echo panic; echo 'Test unit written to /a/t/crash-aaa'";
            let unnamed = format!("{UNNAMED_PREFIX}{}-0.log", std::process::id());
            for (body, whole_log) in [
                (format!("echo panic; {slow}"), unnamed.as_str()),
                (format!("{crash}; {slow}"), "crash-aaa.log"),
                (format!("{slow}; {crash}"), "crash-aaa.log"),
            ] {
                let dir = freminal_common::test_temp::tempdir().unwrap();
                let d = dir.path();
                let logs = d.join("logs");
                let failing = stub(d, "failing", &format!("{body}; exit 77"));
                let (code, kept, _) = run(d, &failing, &[]);
                assert_eq!((code, kept.len()), (77, 2), "{body}");
                let whole = fs::read_to_string(logs.join(whole_log)).unwrap();
                assert!(whole.contains("panic\n"), "{whole}");
                assert_eq!(
                    fs::read_to_string(logs.join("slow-unit-aa.log")).unwrap(),
                    two_lines("slow-unit-aa"),
                    "{body}"
                );
                assert_eq!(kept_count(&logs, KEPT_FILE), 1);
                assert_eq!(kept_count(&logs, SLOW_KEPT_FILE), 1);
            }
        }

        // Reopening a job log works on Linux only (see `log_keeping`).
        #[cfg(target_os = "linux")]
        fn logs_of_earlier_runs_do_not_count_toward_the_cap() {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            let d = dir.path();
            let failing = stub(d, "failing", "exit 3");
            let logs = d.join("logs");
            fs::create_dir(&logs).unwrap();
            for n in 0..MAX_KEPT_LOGS {
                fs::write(logs.join(format!("worker-old-{n}.log")), "x").unwrap();
                fs::write(logs.join(format!("crash-old-{n}.log")), "x").unwrap();
            }
            let (_, kept, _) = run(d, &failing, &[]);
            let expected = 2 * usize::try_from(MAX_KEPT_LOGS).unwrap() + 1;
            assert_eq!(kept.len(), expected, "this run still keeps its log");
        }

        // Reopening a job log works on Linux only (see `log_keeping`).
        #[cfg(target_os = "linux")]
        fn a_duplicate_finding_is_dropped_without_using_a_slot() {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            let d = dir.path();
            let finding = stub(
                d,
                "finding",
                "echo panic; echo \"Test unit written to /a/t/$1\"; exit 77",
            );
            let logs = d.join("logs");
            fs::create_dir(&logs).unwrap();
            for _ in 0..3 {
                let (code, kept, _) = run(d, &finding, &["crash-aaa"]);
                assert_eq!((code, kept.len()), (77, 1));
            }
            assert!(logs.join("crash-aaa.log").is_file(), "named at keep time");
            assert_eq!(
                kept_count(&logs, KEPT_FILE),
                1,
                "two duplicates used no slot"
            );
            let (_, kept, _) = run(d, &finding, &["oom-bbb"]);
            assert_eq!(kept.len(), 2);
            assert!(logs.join("oom-bbb.log").is_file());
            assert_eq!(kept_count(&logs, KEPT_FILE), 2);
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
            #[cfg(target_os = "linux")]
            {
                a_worker_keeps_the_tail_of_a_failed_job_only();
                a_worker_stops_keeping_logs_at_the_count_cap();
                logs_of_earlier_runs_do_not_count_toward_the_cap();
                a_duplicate_finding_is_dropped_without_using_a_slot();
                a_clean_job_keeps_each_slow_unit_it_reports_and_nothing_else();
                slow_units_at_their_cap_leave_a_crash_its_slot();
                a_failed_job_keeps_its_whole_log_and_its_slow_units();
            }
            a_worker_that_cannot_start_the_binary_falls_back_to_running_it();
            a_missing_log_directory_does_not_stop_the_job();
        }

        // Only Linux reopens a write-only descriptor (see `log_keeping`).
        #[cfg(target_os = "linux")]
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

        /// A writer that fails every write, like a full disk or closed stderr.
        struct FailingWriter;

        impl Write for FailingWriter {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::from_raw_os_error(28))
            }

            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::from_raw_os_error(28))
            }
        }

        #[test]
        fn a_note_that_cannot_be_written_does_not_panic() {
            note_to(&mut FailingWriter, "could not keep the job log: ENOSPC");
        }

        /// The worker's own job, run in a child whose standard error is full.
        ///
        /// It does nothing unless the parent test started it with the
        /// directory to work in, so an ordinary run passes through it.
        #[test]
        fn child_runs_a_job_with_a_full_standard_error() {
            let Some(dir) = std::env::var_os(NOTE_CHILD_DIR_ENV) else {
                return;
            };
            let dir = PathBuf::from(dir);
            let out = File::create(dir.join("out")).unwrap();
            // The log directory is missing, so the worker has notes to write.
            let code = worker_job(
                Path::new("/bin/sh"),
                &[OsString::from("-c"), OsString::from("exit 4")],
                Some(&dir.join("no-such-dir")),
                Some(&out),
                |_, _| panic!("the fallback must not run"),
            );
            std::process::exit(code);
        }

        /// The environment variable that tells the child where to work.
        const NOTE_CHILD_DIR_ENV: &str = "FREMINAL_TEST_WORKER_NOTE_DIR";

        #[cfg(target_os = "linux")]
        #[test]
        fn a_full_standard_error_does_not_change_the_exit_code_of_a_job() {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            let full = OpenOptions::new().write(true).open("/dev/full").unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    // Without this the harness captures the child's standard
                    // error and the job would never touch the full descriptor.
                    "--nocapture",
                    "--test-threads=1",
                    "child_runs_a_job_with_a_full_standard_error",
                ])
                .env(NOTE_CHILD_DIR_ENV, dir.path())
                .stdout(std::process::Stdio::null())
                .stderr(full)
                .status()
                .unwrap();
            assert_eq!(
                status.code(),
                Some(4),
                "the job's exit code is returned, not a panic's 101"
            );
        }

        #[test]
        fn a_note_is_written_with_its_prefix() {
            let mut out = Vec::new();
            note_to(&mut out, "hello");
            assert_eq!(out, b"xtask worker: hello\n");
        }

        #[test]
        fn a_panic_while_keeping_a_log_does_not_escape() {
            keep_best_effort(|| panic!("internal bug"));
            keep_best_effort(|| Err(io::Error::from_raw_os_error(28)));
        }

        #[test]
        fn signal_exit_codes_follow_the_shell_convention() {
            assert_eq!(signal_exit_code(9), 137);
            assert_eq!(signal_exit_code(6), 134);
        }
    }
}
