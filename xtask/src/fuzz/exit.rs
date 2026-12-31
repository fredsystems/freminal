// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Running a fuzz process and judging how it ended: libFuzzer's exit codes,
//! [`classify_exit`], output streaming ([`run_streaming`]) and the
//! [`run_fuzz_binary`] entry point.

use std::{
    ffi::{OsStr, OsString},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::ExitStatus,
    sync::{
        mpsc::{self, RecvTimeoutError},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};

use color_eyre::{
    eyre::{bail, ensure, eyre, Context},
    Result,
};
use duct::cmd;

use super::{
    counted::{CounterFile, FuzzBinary},
    sandbox::{sandboxed_argv, Sandbox},
    worker::WorkerSetup,
    CrashPolicy,
};

/// libFuzzer's `TimeoutExitCode` (`FuzzerOptions.h`): a child hit `-timeout`.
///
/// Passed explicitly as `-timeout_exitcode` so the mapping never depends on
/// libFuzzer's default.
pub(super) const LIBFUZZER_TIMEOUT_EXIT: i32 = 70;
/// libFuzzer's `OOMExitCode` (`FuzzerOptions.h`): a child exceeded
/// `-rss_limit_mb` or `-malloc_limit_mb`. Not configurable by a flag.
pub(super) const LIBFUZZER_OOM_EXIT: i32 = 71;
/// libFuzzer's `InterruptExitCode` (`FuzzerOptions.h`): the process was
/// interrupted (SIGINT). That is an operator action, not a finding.
const LIBFUZZER_INTERRUPT_EXIT: i32 = 72;
/// libFuzzer's `ErrorExitCode` (`FuzzerOptions.h`): a child crashed or
/// libFuzzer reported a bug. Passed explicitly as `-error_exitcode`, and
/// also the code `AddressSanitizer` is told to exit with (see [`asan_options`]).
pub(super) const LIBFUZZER_ERROR_EXIT: i32 = 77;

/// The line libFuzzer prints before it runs each file given as an individual
/// input (`RunIndividualFiles` in `FuzzerDriver.cpp`). It is the only place the
/// failing file of a replay is ever named.
const RUNNING_PREFIX: &str = "Running: ";

/// The `ASAN_OPTIONS` value for a fuzz process: `existing` (when set and
/// non-empty) followed by `exitcode=77`.
///
/// `AddressSanitizer` exits with its own `exitcode`, default 1, when it reports
/// a bug. That collides with libFuzzer's usage errors, which also exit 1, so
/// a finding could not be told apart from a bad command line. Mapping `ASan` to
/// libFuzzer's `ErrorExitCode` ([`LIBFUZZER_ERROR_EXIT`]) makes every finding
/// report as 77. The option is appended last because the sanitizers let a
/// later occurrence of a key win, so it overrides any inherited `exitcode`.
fn asan_options(existing: Option<&OsStr>) -> OsString {
    let ours = format!("exitcode={LIBFUZZER_ERROR_EXIT}");
    match existing {
        Some(prev) if !prev.is_empty() => {
            let mut value = prev.to_owned();
            value.push(":");
            value.push(ours);
            value
        }
        _ => OsString::from(ours),
    }
}

/// Credentials a fuzz process must never see: the corpus token is for the git
/// credential helper only, and the GitHub tokens are what a workflow step might
/// hold. The fuzz binary may run unsandboxed (CI) with network access.
const SCRUBBED_ENV: [&str; 3] = ["GH_TOKEN", "GITHUB_TOKEN", super::corpus_repo::TOKEN_ENV];

/// The `RUST_BACKTRACE` value to give a fuzz process, if any.
///
/// A panic in a fuzz target prints only its message unless a backtrace is
/// requested, and the backtrace is what identifies the crash. A value the
/// caller already set is theirs and is inherited unchanged, so this returns
/// `None` for it.
const fn backtrace_setting(existing: Option<&OsStr>) -> Option<&'static str> {
    match existing {
        Some(_) => None,
        None => Some("1"),
    }
}

/// How a finished fuzz process ended, as judged by [`classify_exit`].
#[derive(Debug, PartialEq, Eq)]
pub(super) enum RunEnd {
    /// Exit code 0: nothing was found.
    Clean,
    /// The (last) process reported a crash, OOM or timeout with this exit
    /// code. Under [`CrashPolicy::KeepGoing`] the run itself still completed.
    Findings(i32),
    /// The run did not complete: interrupted, killed by a signal, or an
    /// exit code that is neither success nor a known finding code.
    InfraFailure(String),
}

/// Classify a fuzz process exit. `code` is `ExitStatus::code()`, so `None`
/// means the process was killed by a signal.
///
/// In fork mode libFuzzer's parent exits with the *last* child's exit code,
/// so a finding code means the last child hit a finding while the run
/// completed. Only an interrupt (72), a signal, or an unknown code is an
/// infrastructure failure. The crash policy is deliberately not an input: the
/// call site decides what a [`RunEnd::Findings`] means per [`CrashPolicy`]
/// (see [`run_fuzz_binary`]).
pub(super) fn classify_exit(code: Option<i32>) -> RunEnd {
    match code {
        Some(0) => RunEnd::Clean,
        Some(code @ (LIBFUZZER_TIMEOUT_EXIT | LIBFUZZER_OOM_EXIT | LIBFUZZER_ERROR_EXIT)) => {
            RunEnd::Findings(code)
        }
        Some(LIBFUZZER_INTERRUPT_EXIT) => RunEnd::InfraFailure(format!(
            "the fuzz process was interrupted (exit {LIBFUZZER_INTERRUPT_EXIT})"
        )),
        Some(code) => RunEnd::InfraFailure(format!(
            "the fuzz process exited with unexpected code {code} (not a libFuzzer finding code; \
             likely a usage error or an infrastructure failure)"
        )),
        None => RunEnd::InfraFailure("the fuzz process was killed by a signal".to_owned()),
    }
}

/// What a libFuzzer finding exit code means, for messages.
pub(super) const fn finding_description(code: i32) -> &'static str {
    match code {
        LIBFUZZER_TIMEOUT_EXIT => "timeout",
        LIBFUZZER_OOM_EXIT => "out-of-memory",
        _ => "crash",
    }
}

/// The path in a libFuzzer `Running: <path>` line, if `line` is one.
fn running_input(line: &str) -> Option<&str> {
    line.strip_prefix(RUNNING_PREFIX).map(str::trim_end)
}

/// Where a finding from a fuzz process can be looked for afterwards.
#[derive(Debug, Clone, Copy)]
pub(super) enum FindingsLocation<'a> {
    /// libFuzzer wrote crash artifacts into this directory.
    Artifacts(&'a Path),
    /// A replay of individual files. libFuzzer deliberately saves **no**
    /// artifact in that mode (`SaveArtifacts` is forced off in
    /// `FuzzerDriver.cpp`); the input file itself is the reproducer, and it is
    /// named by the last `Running:` line ([`RUNNING_PREFIX`]).
    ReplayedInput,
}

impl FindingsLocation<'_> {
    /// A user-facing sentence fragment saying where to look.
    fn hint(&self) -> String {
        match self {
            Self::Artifacts(dir) => format!("see artifacts in {}", dir.display()),
            Self::ReplayedInput => "libFuzzer saves no artifact when replaying files; the failing \
                 input is the last `Running:` path printed above and is itself the reproducer"
                .to_owned(),
        }
    }
}

/// A finished fuzz process.
struct ProcessEnd {
    /// The exit status.
    status: ExitStatus,
    /// The last path libFuzzer announced with a `Running:` line, if any.
    last_input: Option<String>,
}

/// Run `program` with `rest`, mirroring its combined output to our stderr as it
/// arrives, and remember the last `Running: <path>` line.
///
/// libFuzzer's individual-file mode is the only thing that ever names the file
/// being executed, and does so only on its output, so the output has to be
/// read here to be able to say which file failed.
///
/// EOF on the output pipe arrives only once **every** holder of the pipe's
/// write end has closed it, not just the direct child. Under bubblewrap
/// (`--unshare-all` gives a private pid namespace, `--die-with-parent` tears it
/// down) and libFuzzer's fork mode (the parent reaps its workers) no stray
/// process outlives the run in practice, so the read ends when the run does.
///
/// duct's `ReaderHandle` has no blocking `wait`: reading EOF already waits for
/// the child (see its `Read` impl), after which `try_wait` is documented to
/// return the exit status.
fn run_streaming(
    program: &OsString,
    rest: &[OsString],
    arg0: Option<&Path>,
    extra_env: &[(&str, OsString)],
) -> Result<ProcessEnd> {
    let reader = fuzz_expression(program, rest, arg0, extra_env)
        .stderr_to_stdout()
        .unchecked()
        .reader()
        .wrap_err("failed to spawn the fuzz process")?;
    let mut lines = BufReader::new(&reader);
    let mut stderr = io::stderr();
    let mut last_input = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = lines
            .read_until(b'\n', &mut line)
            .wrap_err("failed to read the fuzz process output")?;
        if read == 0 {
            break;
        }
        // Mirroring is best-effort: a closed stderr must not fail the run.
        let _ = stderr.write_all(&line);
        if let Some(path) = running_input(&String::from_utf8_lossy(&line)) {
            last_input = Some(path.to_owned());
        }
    }
    let status = finished_status(&reader)?;
    Ok(ProcessEnd { status, last_input })
}

/// The exit status of the process behind `reader`, once its output has reached
/// EOF (see [`run_streaming`] for why that is enough to wait).
fn finished_status(reader: &duct::ReaderHandle) -> Result<ExitStatus> {
    let output = reader
        .try_wait()
        .wrap_err("failed to wait for the fuzz process")?
        .ok_or_else(|| {
            eyre!("duct returned no exit status after the output pipe reached EOF (a duct bug)")
        })?;
    Ok(output.status)
}

/// The signal that ended a process, or `None` when it exited on its own (or the
/// platform has no signals).
#[cfg(unix)]
pub(super) fn terminating_signal(status: ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    status.signal()
}

/// The signal that ended a process; there are none to report here.
#[cfg(not(unix))]
pub(super) const fn terminating_signal(_status: ExitStatus) -> Option<i32> {
    None
}

/// The last `keep` bytes of a stream, and how many bytes came before them.
///
/// Memory stays under twice `keep` however much the process writes.
struct TailBuffer {
    /// How many trailing bytes to keep.
    keep: usize,
    /// The newest bytes, at most about twice `keep` until [`Self::finish`].
    bytes: Vec<u8>,
    /// How many older bytes were discarded.
    dropped: u64,
}

impl TailBuffer {
    const fn new(keep: usize) -> Self {
        Self {
            keep,
            bytes: Vec::new(),
            dropped: 0,
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend_from_slice(chunk);
        if self.bytes.len() > self.keep.saturating_mul(2) {
            self.trim();
        }
    }

    fn trim(&mut self) {
        let excess = self.bytes.len().saturating_sub(self.keep);
        if excess > 0 {
            self.bytes.drain(..excess);
            self.dropped = self
                .dropped
                .saturating_add(u64::try_from(excess).unwrap_or(u64::MAX));
        }
    }

    fn finish(mut self) -> (Vec<u8>, u64) {
        self.trim();
        (self.bytes, self.dropped)
    }
}

/// A finished fuzz process whose combined output was captured.
pub(super) struct CapturedRun {
    /// The exit status.
    pub(super) status: ExitStatus,
    /// The last bytes of the combined stdout and stderr.
    pub(super) output: Vec<u8>,
    /// How many earlier bytes of output were discarded to stay within the limit.
    pub(super) dropped: u64,
    /// The wall-clock limit the process was killed for exceeding, if it was.
    pub(super) killed_after: Option<Duration>,
}

/// Run `binary` with `args` under `sandbox` and capture its combined output,
/// keeping only the last `keep` bytes. Nothing is written to our stderr.
///
/// The process gets the same environment as [`run_fuzz_binary`] gives it. No
/// directory is writable inside the sandbox, which is all a replay of
/// individual files needs. Whatever the exit status, the run is `Ok`: judging it
/// is the caller's job.
///
/// libFuzzer's own `-timeout` is enforced by a watchdog inside the process, so
/// a process that hangs where it cannot fire (or one that is stopped) would
/// otherwise hold the caller forever. The output is read on its own thread
/// and this function waits for it for at most `limit`; past that the process
/// is killed and the run reports it in [`CapturedRun::killed_after`].
///
/// Only the process itself is killed, not anything it started, and EOF on the
/// output pipe needs every holder of the write end to close it. So after the
/// kill the reader gets [`READER_GRACE`] to reach EOF, and if a grandchild
/// still holds the pipe the run returns with the output read so far and the
/// reader thread left detached. That thread ends when the last writer closes
/// the pipe; there is at most one per timed-out run.
pub(super) fn run_captured(
    sandbox: Sandbox,
    binary: &FuzzBinary,
    args: &[OsString],
    keep: usize,
    limit: Duration,
) -> Result<CapturedRun> {
    ensure!(
        binary.path.is_file(),
        "fuzz binary not found: {} (did `cargo fuzz build` succeed?)",
        binary.path.display()
    );
    // Held until the process has ended: dropping it removes its directory.
    let counter = CounterFile::prepare(binary.build, sandbox)?;
    let extra_env: Vec<_> = counter.env().into_iter().collect();
    let cmdline = sandboxed_argv(sandbox, &binary.path, args, &[], None)?;
    let (program, rest) = cmdline
        .split_first()
        .ok_or_else(|| eyre!("empty fuzz command line"))?;
    tracing::info!("running command: {cmdline:?}");
    let reader = Arc::new(
        fuzz_expression(program, rest, None, &extra_env)
            .stderr_to_stdout()
            .unchecked()
            .reader()
            .wrap_err("failed to spawn the fuzz process")?,
    );
    let tail = Arc::new(Mutex::new(TailBuffer::new(keep)));
    let reading = spawn_tail_reader(&reader, &tail)?;

    let mut killed_after = None;
    let mut read = reading.recv_timeout(limit);
    if matches!(read, Err(RecvTimeoutError::Timeout)) {
        killed_after = Some(limit);
        if let Err(err) = reader.kill() {
            tracing::warn!("could not kill the overrunning process: {err}");
        }
        read = reading.recv_timeout(READER_GRACE);
        if matches!(read, Err(RecvTimeoutError::Timeout)) {
            tracing::warn!(
                "the output pipe is still open after the process was killed (something it \
                 started holds it); keeping the output read so far"
            );
            read = Ok(Ok(()));
        }
    }
    match read {
        Ok(Ok(())) => {}
        Ok(Err(err)) => return Err(err).wrap_err("failed to read the fuzz process output"),
        Err(_) => return Err(eyre!("the fuzz output reader ended without a result")),
    }

    let status = exit_status_within(&reader, READER_GRACE)?;
    let taken = std::mem::replace(&mut *lock_ignoring_poison(&tail), TailBuffer::new(keep));
    let (output, dropped) = taken.finish();
    Ok(CapturedRun {
        status,
        output,
        dropped,
        killed_after,
    })
}

/// How long [`run_captured`] waits, after killing an overrunning process, for
/// its output to reach EOF and for its exit to be reported.
const READER_GRACE: Duration = Duration::from_secs(1);

/// How often [`exit_status_within`] looks again for an exit.
const STATUS_POLL: Duration = Duration::from_millis(10);

/// Lock `mutex`, taking the data even if a panic poisoned it: the tail is only
/// ever appended to, so it is valid whatever the panicking thread was doing.
fn lock_ignoring_poison<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Start a thread that reads `reader` to EOF into `tail`.
///
/// The result is sent when the read ends. The thread owns its own handles, so
/// it may outlive the caller (see [`run_captured`]).
fn spawn_tail_reader(
    reader: &Arc<duct::ReaderHandle>,
    tail: &Arc<Mutex<TailBuffer>>,
) -> Result<mpsc::Receiver<io::Result<()>>> {
    let (done, reading) = mpsc::channel();
    let reader = Arc::clone(reader);
    let tail = Arc::clone(tail);
    thread::Builder::new()
        .name("fuzz-output".to_owned())
        .spawn(move || {
            // The caller may have stopped listening; there is nobody to tell.
            let _ = done.send(read_tail(&reader, &tail));
        })
        .wrap_err("failed to start the fuzz output reader")?;
    Ok(reading)
}

/// Read `source` to its end into `tail`.
fn read_tail(mut source: &duct::ReaderHandle, tail: &Mutex<TailBuffer>) -> io::Result<()> {
    let mut chunk = [0_u8; 8192];
    loop {
        match source.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(read) => lock_ignoring_poison(tail).push(chunk.get(..read).unwrap_or_default()),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
}

/// The exit status of the process behind `reader`, waiting up to `grace` for
/// it to be reported.
///
/// Only the process is asked, never its output pipe, so this does not depend on
/// the pipe having reached EOF. A process that was just killed may take a
/// moment to be reaped, which is why this polls. When the output did reach EOF
/// the status is already there: duct's read that returns EOF waits for the
/// process first, so a process that closed its output and exits later is waited
/// for by that read (bounded by the caller's `limit`), not by this grace.
fn exit_status_within(reader: &duct::ReaderHandle, grace: Duration) -> Result<ExitStatus> {
    let deadline = Instant::now() + grace;
    loop {
        if let Some(output) = reader
            .try_wait()
            .wrap_err("failed to wait for the fuzz process")?
        {
            return Ok(output.status);
        }
        ensure!(
            Instant::now() < deadline,
            "the fuzz process did not exit after it was killed"
        );
        thread::sleep(STATUS_POLL);
    }
}

/// The command for `program` with `rest`, with the environment every fuzz
/// process gets: `ASAN_OPTIONS`, `RUST_BACKTRACE` unless the caller set one,
/// the credentials in [`SCRUBBED_ENV`] removed, then `extra_env`, and `arg0` as
/// its `argv[0]` when given.
fn fuzz_expression(
    program: &OsString,
    rest: &[OsString],
    arg0: Option<&Path>,
    extra_env: &[(&str, OsString)],
) -> duct::Expression {
    let mut expression = cmd(program.clone(), rest.iter().cloned()).env(
        "ASAN_OPTIONS",
        asan_options(std::env::var_os("ASAN_OPTIONS").as_deref()),
    );
    if let Some(value) = backtrace_setting(std::env::var_os("RUST_BACKTRACE").as_deref()) {
        expression = expression.env("RUST_BACKTRACE", value);
    }
    for name in SCRUBBED_ENV {
        expression = expression.env_remove(name);
    }
    for (name, value) in extra_env {
        expression = expression.env(name, value);
    }
    #[cfg(unix)]
    if let Some(arg0) = arg0 {
        use std::os::unix::process::CommandExt;
        let arg0 = arg0.to_owned();
        expression = expression.before_spawn(move |command| {
            command.arg0(&arg0);
            Ok(())
        });
    }
    #[cfg(not(unix))]
    let _ = arg0;
    expression
}

/// Run `binary` with `args` under `sandbox` and judge how it ended.
///
/// `ASAN_OPTIONS` is always set (see [`asan_options`]), `RUST_BACKTRACE` is set
/// unless the caller has one ([`backtrace_setting`]) and the credentials in
/// [`SCRUBBED_ENV`] are removed; bubblewrap inherits the environment
/// (`bwrap_argv` never passes `--clearenv`).
///
/// A counted binary also gets its counter file's variable (see the `counted`
/// module).
///
/// With a `worker` the process is started with the worker's executable as its
/// `argv[0]` (see the `worker` module), so libFuzzer's fork-mode jobs run
/// through the worker; the worker's environment is added to the process. The
/// exit code is
/// classified by [`classify_exit`]:
///
/// * clean exit: `Ok`;
/// * a finding under [`CrashPolicy::Stop`]: an error;
/// * a finding under [`CrashPolicy::KeepGoing`]: `Ok` with a warning, because
///   fork mode reports the last child's code and the run itself completed;
/// * an infrastructure failure: an error.
///
/// `findings` is only used to tell the user where to look for a finding.
pub(super) fn run_fuzz_binary(
    sandbox: Sandbox,
    policy: CrashPolicy,
    binary: &FuzzBinary,
    args: &[OsString],
    writable: &[PathBuf],
    findings: FindingsLocation<'_>,
    worker: Option<&WorkerSetup>,
) -> Result<()> {
    ensure!(
        binary.path.is_file(),
        "fuzz binary not found: {} (did `cargo fuzz build` succeed?)",
        binary.path.display()
    );
    // Held until the process has ended: dropping it removes its directory.
    let counter = CounterFile::prepare(binary.build, sandbox)?;
    let worker_exe = worker.map(|setup| setup.exe.as_path());
    let cmdline = sandboxed_argv(sandbox, &binary.path, args, writable, worker_exe)?;
    let (program, rest) = cmdline
        .split_first()
        .ok_or_else(|| eyre!("empty fuzz command line"))?;
    tracing::info!("running command: {cmdline:?}");
    // Bubblewrap takes `--argv0` itself; otherwise the process is spawned with it.
    let spawn_arg0 = match sandbox {
        Sandbox::None => worker_exe,
        Sandbox::Bwrap => None,
    };
    // Fork-mode jobs, and the worker they run through, inherit all of it.
    let mut extra_env = worker
        .map(|setup| setup.env(&binary.path))
        .unwrap_or_default();
    extra_env.extend(counter.env());
    let end = run_streaming(program, rest, spawn_arg0, &extra_env)?;
    let while_running = end
        .last_input
        .as_deref()
        .map(|path| format!(" while running input {path}"))
        .unwrap_or_default();
    match classify_exit(end.status.code()) {
        RunEnd::Clean => Ok(()),
        RunEnd::Findings(code) => {
            let what = finding_description(code);
            match policy {
                CrashPolicy::Stop => bail!(
                    "found a crash/oom/timeout ({what}, exit {code}){while_running}; {}",
                    findings.hint()
                ),
                CrashPolicy::KeepGoing => {
                    tracing::warn!(
                        "the run completed and found at least one crash/oom/timeout (last \
                         process exit {code}: {what}); {}",
                        findings.hint()
                    );
                    Ok(())
                }
            }
        }
        RunEnd::InfraFailure(why) => bail!("{why} ({}){while_running}", end.status),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::fuzz::counted::{BuildKind, PROFILE_ENV};
    #[cfg(unix)]
    use std::fs;

    #[cfg(unix)]
    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn running_input_extracts_the_path_of_a_libfuzzer_running_line() {
        assert_eq!(
            running_input("Running: /repo/fuzz/seeds/t/a\n"),
            Some("/repo/fuzz/seeds/t/a")
        );
        assert_eq!(running_input("Running: /x y/z"), Some("/x y/z"));
        assert_eq!(running_input("Executed /x in 3 ms"), None);
        assert_eq!(running_input("INFO: Running: nope"), None);
    }

    #[test]
    fn asan_options_unset_is_just_our_exitcode() {
        assert_eq!(asan_options(None), OsString::from("exitcode=77"));
    }

    #[test]
    fn asan_options_empty_has_no_leading_separator() {
        assert_eq!(
            asan_options(Some(OsStr::new(""))),
            OsString::from("exitcode=77")
        );
    }

    #[test]
    fn asan_options_existing_is_kept_and_ours_comes_last() {
        assert_eq!(
            asan_options(Some(OsStr::new("detect_leaks=0:exitcode=1"))),
            OsString::from("detect_leaks=0:exitcode=1:exitcode=77")
        );
    }

    #[test]
    fn a_caller_backtrace_setting_is_respected() {
        assert_eq!(backtrace_setting(None), Some("1"));
        assert_eq!(backtrace_setting(Some(OsStr::new("full"))), None);
        assert_eq!(backtrace_setting(Some(OsStr::new("0"))), None);
    }

    #[test]
    fn credentials_are_scrubbed_from_the_fuzz_environment() {
        for name in ["GH_TOKEN", "GITHUB_TOKEN", "FREMINAL_FUZZ_CORPUS_TOKEN"] {
            assert!(SCRUBBED_ENV.contains(&name), "{name}");
        }
    }

    #[test]
    fn classify_exit_zero_is_clean() {
        assert_eq!(classify_exit(Some(0)), RunEnd::Clean);
    }

    #[test]
    fn classify_exit_finding_codes_are_findings() {
        for code in [70, 71, 77] {
            assert_eq!(classify_exit(Some(code)), RunEnd::Findings(code), "{code}");
        }
    }

    #[test]
    fn classify_exit_interrupt_is_infra_failure() {
        assert!(
            matches!(classify_exit(Some(72)), RunEnd::InfraFailure(m) if m.contains("interrupted"))
        );
    }

    #[test]
    fn classify_exit_signal_is_infra_failure() {
        assert!(matches!(classify_exit(None), RunEnd::InfraFailure(m) if m.contains("signal")));
    }

    #[test]
    fn classify_exit_unknown_codes_are_infra_failures() {
        for code in [1, 2, 69, 73, 76, 78, 134, 255, -1] {
            assert!(
                matches!(classify_exit(Some(code)), RunEnd::InfraFailure(m) if m.contains("unexpected")),
                "{code}"
            );
        }
    }

    #[test]
    fn tail_buffer_keeps_the_last_bytes_and_counts_the_rest() {
        let mut tail = TailBuffer::new(4);
        for chunk in [&b"abc"[..], b"defgh", b"ij"] {
            tail.push(chunk);
        }
        assert_eq!(tail.finish(), (b"ghij".to_vec(), 6));

        let mut small = TailBuffer::new(100);
        small.push(b"short");
        assert_eq!(small.finish(), (b"short".to_vec(), 0));

        // Memory stays bounded while the stream is much longer than the limit.
        let mut long = TailBuffer::new(8);
        for _ in 0..1000 {
            long.push(b"0123456789");
            assert!(long.bytes.len() <= 2 * 8 + 10);
        }
        let (kept, dropped) = long.finish();
        assert_eq!(kept.len(), 8);
        assert_eq!(dropped, 10_000 - 8);
    }

    #[test]
    fn finding_description_names_each_code() {
        assert_eq!(finding_description(70), "timeout");
        assert_eq!(finding_description(71), "out-of-memory");
        assert_eq!(finding_description(77), "crash");
    }

    /// Write an executable stub (`#!/usr/bin/env sh` + `body`) into `dir`.
    #[cfg(unix)]
    fn stub(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        fs::write(&path, format!("#!/usr/bin/env sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// `path` as a binary that counts no work.
    #[cfg(unix)]
    fn plain(path: &Path) -> FuzzBinary {
        FuzzBinary {
            path: path.to_owned(),
            build: BuildKind::Plain,
        }
    }

    /// Run a stub under `Sandbox::None` with the given policy.
    #[cfg(unix)]
    fn run_stub(binary: &Path, policy: CrashPolicy) -> Result<()> {
        run_fuzz_binary(
            Sandbox::None,
            policy,
            &plain(binary),
            &[],
            &[],
            FindingsLocation::ReplayedInput,
            None,
        )
    }

    // One test, run sequentially: writing and then executing a script from
    // several threads races with `fork` (ETXTBSY), so the scenarios share a
    // thread instead of being separate `#[test]`s.
    #[cfg(unix)]
    #[test]
    fn run_fuzz_binary_classifies_exit_codes_end_to_end() {
        use CrashPolicy::{KeepGoing, Stop};
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let d = dir.path();

        let clean = stub(d, "clean", "exit 0");
        assert!(run_stub(&clean, Stop).is_ok());
        assert!(run_stub(&clean, KeepGoing).is_ok());

        let crash = stub(d, "crash", "exit 77");
        let err = run_stub(&crash, Stop).unwrap_err().to_string();
        assert!(err.contains("crash") && err.contains("exit 77"), "{err}");
        assert!(run_stub(&crash, KeepGoing).is_ok());

        let timeout = stub(d, "timeout", "exit 70");
        let err = run_stub(&timeout, Stop).unwrap_err().to_string();
        assert!(err.contains("timeout") && err.contains("exit 70"), "{err}");
        assert!(run_stub(&timeout, KeepGoing).is_ok());

        let oom = stub(d, "oom", "exit 71");
        let err = run_stub(&oom, Stop).unwrap_err().to_string();
        assert!(err.contains("out-of-memory"), "{err}");
        assert!(run_stub(&oom, KeepGoing).is_ok());

        // Infrastructure failures are errors under BOTH policies.
        let interrupted = stub(d, "interrupted", "exit 72");
        for policy in [Stop, KeepGoing] {
            let err = run_stub(&interrupted, policy).unwrap_err().to_string();
            assert!(err.contains("interrupted"), "{err}");
        }
        let usage = stub(d, "usage", "exit 1");
        for policy in [Stop, KeepGoing] {
            let err = run_stub(&usage, policy).unwrap_err().to_string();
            assert!(err.contains("unexpected code 1"), "{err}");
        }
        let killed = stub(d, "killed", "kill -9 $$");
        for policy in [Stop, KeepGoing] {
            let err = run_stub(&killed, policy).unwrap_err().to_string();
            assert!(err.contains("signal"), "{err}");
        }

        // The failing replay input is named from the `Running:` lines.
        let replay = stub(
            d,
            "replay",
            "echo 'Running: /seeds/t/a' >&2\necho 'Running: /seeds/t/b' >&2\nexit 77",
        );
        let err = run_stub(&replay, Stop).unwrap_err().to_string();
        assert!(err.contains("while running input /seeds/t/b"), "{err}");
        assert!(!err.contains("/seeds/t/a"), "{err}");
        assert!(err.contains("no artifact"), "{err}");

        // ASAN_OPTIONS reaches the process with our exit code appended.
        let asan = stub(
            d,
            "asan",
            "case \"$ASAN_OPTIONS\" in *exitcode=77) exit 0;; *) exit 5;; esac",
        );
        assert!(run_stub(&asan, Stop).is_ok());

        // Arguments are passed through.
        let args = stub(d, "args", "[ \"$1\" = \"-runs=1\" ] || exit 5");
        assert!(run_fuzz_binary(
            Sandbox::None,
            Stop,
            &plain(&args),
            &os(&["-runs=1"]),
            &[],
            FindingsLocation::ReplayedInput,
            None
        )
        .is_ok());

        // The process sees a backtrace request and none of the credentials.
        let env = stub(
            d,
            "env",
            "[ -n \"$RUST_BACKTRACE\" ] && [ -z \"${GH_TOKEN+x}\" ] && [ -z \"${GITHUB_TOKEN+x}\" ] \
             && [ -z \"${FREMINAL_FUZZ_CORPUS_TOKEN+x}\" ] || exit 5",
        );
        assert!(run_stub(&env, Stop).is_ok());

        // A worker sets the process's argv[0] and environment. `sh -c` shows
        // its argv[0] as `$0`, which a script stub cannot.
        let shell = Path::new("/bin/sh");
        let show = d.join("shown");
        let setup = WorkerSetup {
            exe: PathBuf::from("/custom/argv0"),
            log_dir: d.join("worker-logs"),
        };
        let script = format!(
            "printf '%s\\n%s\\n%s\\n' \"$0\" \"$FREMINAL_FUZZ_WORKER_BINARY\" \
             \"$FREMINAL_FUZZ_WORKER_LOG_DIR\" > {}",
            show.display()
        );
        run_fuzz_binary(
            Sandbox::None,
            Stop,
            &plain(shell),
            &os(&["-c", &script]),
            &[],
            FindingsLocation::ReplayedInput,
            Some(&setup),
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(&show).unwrap(),
            format!("/custom/argv0\n/bin/sh\n{}\n", setup.log_dir.display())
        );

        // A missing binary is reported before anything is spawned.
        let err = run_stub(&d.join("missing"), Stop).unwrap_err().to_string();
        assert!(err.contains("not found"), "{err}");
    }

    /// Only a counted binary is given a counter file; a plain one keeps
    /// whatever the caller had. The directory holding it is gone after the run,
    /// whether that passed or failed, with what was left in it. `/bin/sh` itself
    /// is the binary, so no freshly written script is executed.
    #[cfg(unix)]
    #[test]
    fn only_a_counted_binary_is_given_a_counter_file() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let seen = dir.path().join("profile-env");
        let run = |build: BuildKind, exit: u8| {
            let shell = FuzzBinary {
                path: PathBuf::from("/bin/sh"),
                build,
            };
            // A counted process leaves a file beside its counters.
            let leave = match build {
                BuildKind::Plain => "",
                // Without the variable this names `/left`, which fails to be
                // written rather than landing in the source tree.
                BuildKind::Counted => ": > \"${LLVM_PROFILE_FILE%/*}/left\"; ",
            };
            let script = format!(
                "printf '%s' \"$LLVM_PROFILE_FILE\" > '{}'; {leave}exit {exit}",
                seen.display()
            );
            let result = run_fuzz_binary(
                Sandbox::None,
                CrashPolicy::Stop,
                &shell,
                &os(&["-c", &script]),
                &[],
                FindingsLocation::ReplayedInput,
                None,
            );
            (result, fs::read_to_string(&seen).unwrap())
        };

        let (result, value) = run(BuildKind::Plain, 0);
        result.unwrap();
        assert_eq!(value, std::env::var(PROFILE_ENV).unwrap_or_default());

        for exit in [0, 77] {
            let (result, value) = run(BuildKind::Counted, exit);
            assert_eq!(result.is_ok(), exit == 0, "{result:?}");
            let pattern = PathBuf::from(value);
            assert!(
                pattern.ends_with("freminal-work-%p%c.profraw"),
                "{}",
                pattern.display()
            );
            assert!(!pattern.parent().unwrap().exists(), "{}", pattern.display());
        }
    }

    /// A counted binary that overruns its limit is killed, and its counter
    /// directory removed all the same.
    #[cfg(unix)]
    #[test]
    fn a_killed_counted_replay_leaves_no_counter_directory() {
        let shell = FuzzBinary {
            path: PathBuf::from("/bin/sh"),
            build: BuildKind::Counted,
        };
        let run = run_captured(
            Sandbox::None,
            &shell,
            &os(&[
                "-c",
                ": > \"${LLVM_PROFILE_FILE%/*}/left\"; \
                 echo \"$LLVM_PROFILE_FILE\"; exec sleep 30",
            ]),
            1024,
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(run.killed_after.is_some());
        let output = String::from_utf8(run.output).unwrap();
        let pattern = PathBuf::from(output.trim_end());
        assert!(pattern.ends_with("freminal-work-%p%c.profraw"), "{output}");
        assert!(!pattern.parent().unwrap().exists(), "{output}");
    }

    /// A captured run reports the status whatever it is, keeps both output
    /// streams and, over the limit, only the tail. It runs `/bin/sh` itself, so
    /// no freshly written script is executed.
    #[cfg(unix)]
    #[test]
    fn run_captured_keeps_the_tail_and_the_status() {
        let shell = plain(Path::new("/bin/sh"));
        let sh = |script: &str, keep: usize| {
            run_captured(
                Sandbox::None,
                &shell,
                &os(&["-c", script]),
                keep,
                Duration::from_secs(60),
            )
            .unwrap()
        };

        let captured = sh("echo out; echo err >&2; exit 3", 1024);
        assert_eq!(captured.status.code(), Some(3));
        let text = String::from_utf8_lossy(&captured.output).into_owned();
        assert!(text.contains("out") && text.contains("err"), "{text}");
        assert_eq!(captured.dropped, 0);

        let limited = sh("printf 0123456789", 4);
        assert_eq!(limited.output, b"6789");
        assert_eq!(limited.dropped, 6);

        let killed = sh("kill -9 $$", 64);
        assert_eq!(terminating_signal(killed.status), Some(9));

        // The process gets the same environment as `run_fuzz_binary` gives it:
        // our `exitcode`, a backtrace request unless the caller has one, and
        // no GitHub token.
        let env = sh("echo \"$ASAN_OPTIONS|${GH_TOKEN-unset}\"", 256);
        let env_text = String::from_utf8_lossy(&env.output).into_owned();
        assert!(env_text.contains("exitcode=77|"), "{env_text}");
        assert!(env_text.trim_end().ends_with("|unset"), "{env_text}");
    }

    /// A process whose grandchild holds the output pipe does not hold the
    /// caller: the run returns shortly after the limit (the kill, then the
    /// grace for EOF that never comes), marked killed, with what was written.
    #[cfg(unix)]
    #[test]
    fn run_captured_returns_while_a_grandchild_holds_the_pipe() {
        let started = std::time::Instant::now();
        let run = run_captured(
            Sandbox::None,
            &plain(Path::new("/bin/sh")),
            &os(&["-c", "echo started; sleep 30 & exec sleep 30"]),
            1024,
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(run.killed_after, Some(Duration::from_secs(1)));
        assert_eq!(terminating_signal(run.status), Some(9));
        assert!(String::from_utf8_lossy(&run.output).contains("started"));
    }

    /// A process that closes its output and exits later is waited for up to
    /// the limit, not judged by how long it takes after EOF; past the limit it
    /// is killed. `exec >&-` closes stdout and stderr, `sleep` outlives them.
    #[cfg(unix)]
    #[test]
    fn run_captured_waits_for_a_process_that_closed_its_output() {
        let script = "echo started; exec >&- 2>&-; sleep 2; exit 3";
        let waited = run_captured(
            Sandbox::None,
            &plain(Path::new("/bin/sh")),
            &os(&["-c", script]),
            1024,
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(waited.status.code(), Some(3));
        assert_eq!(waited.killed_after, None);
        assert!(String::from_utf8_lossy(&waited.output).contains("started"));

        let started = std::time::Instant::now();
        let cut = run_captured(
            Sandbox::None,
            &plain(Path::new("/bin/sh")),
            &os(&["-c", script]),
            1024,
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(cut.killed_after, Some(Duration::from_secs(1)));
        assert_eq!(terminating_signal(cut.status), Some(9));
    }

    /// A process that does not exit is killed at the wall-clock limit, and what
    /// it wrote before is kept. `exec` makes `sleep` the process itself, so no
    /// child is left holding the output pipe open.
    #[cfg(unix)]
    #[test]
    fn run_captured_kills_a_process_that_overruns_the_limit() {
        let started = std::time::Instant::now();
        let run = run_captured(
            Sandbox::None,
            &plain(Path::new("/bin/sh")),
            &os(&["-c", "echo started; exec sleep 30"]),
            1024,
            Duration::from_millis(500),
        )
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(20));
        assert_eq!(run.killed_after, Some(Duration::from_millis(500)));
        assert_eq!(terminating_signal(run.status), Some(9));
        assert_eq!(String::from_utf8_lossy(&run.output), "started\n");

        // A run that finishes in time is not marked, and the watchdog does not
        // outlive it.
        let done = run_captured(
            Sandbox::None,
            &plain(Path::new("/bin/sh")),
            &os(&["-c", "exit 0"]),
            1024,
            Duration::from_secs(60),
        )
        .unwrap();
        assert_eq!(done.killed_after, None);
        assert_eq!(done.status.code(), Some(0));
    }
}
