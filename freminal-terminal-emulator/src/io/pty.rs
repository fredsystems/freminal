// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::ffi::{OsStr, OsString};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{collections::HashMap, io::Write, path::Path, path::PathBuf};

use super::child_exit_status::ChildExitStatus;
use super::pane_teardown::{ChildTeardown, log_child_exit};
#[cfg(unix)]
use super::reader_wake::{ReaderOwner, ReaderStop, ReaderWake, Readiness, reader_wake};
use super::shell_features::{SudoTerminfo, apply_shell_features_env};
use super::spawn_failure::{ProbeContext, SpawnFailure, SpawnedProgramKind, from_spawn_error};
use super::term_program_env::TermProgramEnv;
use super::{PtyRead, PtyWrite};
use arc_swap::ArcSwapOption;
use conv2::ValueFrom;
use crossbeam_channel::{Receiver, Sender, TryRecvError};
use freminal_common::{
    pty_write::FreminalTerminalSize,
    term_name::{TermName, TermPlatform},
    terminal_size::{DEFAULT_HEIGHT, DEFAULT_WIDTH},
    terminfo::TERMINFO,
};
use portable_pty::{CommandBuilder, MasterPty, NativePtySystem, PtySize, PtySystem};

use sys_locale::get_locale;
use tempfile::TempDir;
use thiserror::Error;

/// Convert [`FreminalTerminalSize`] to [`PtySize`].
///
/// This conversion lives here (rather than as a `TryFrom` impl on
/// `freminal-common`) so that `freminal-common` does not depend on
/// `portable-pty` — keeping it free of platform-specific dependencies.
///
/// A pixel dimension that does not fit `u16` is sent as `0` ("unknown", the
/// `TIOCGWINSZ` convention) rather than failing the conversion, so a very large
/// pixel size never costs the child its new rows and columns.
///
/// # Errors
/// Returns an error if the row or column count exceeds `u16::MAX`.
fn pty_size_from_terminal_size(value: &FreminalTerminalSize) -> Result<PtySize, PtyInitError> {
    Ok(PtySize {
        rows: u16::value_from(value.height).map_err(PtyInitError::SizeConversion)?,
        cols: u16::value_from(value.width).map_err(PtyInitError::SizeConversion)?,
        pixel_width: u16::value_from(value.pixel_width).unwrap_or(0),
        pixel_height: u16::value_from(value.pixel_height).unwrap_or(0),
    })
}

/// The size to open the PTY with when `initial` cannot be converted (its
/// rows or columns exceed `u16::MAX`): the default grid, with a pixel size
/// derived from the cell size `initial` implies.
///
/// The pixel size is `0` (unknown) when `initial` carries no usable cell size.
fn default_grid_pty_size(initial: &FreminalTerminalSize) -> PtySize {
    let cell_width = initial.pixel_width.checked_div(initial.width).unwrap_or(0);
    let cell_height = initial
        .pixel_height
        .checked_div(initial.height)
        .unwrap_or(0);
    PtySize {
        rows: DEFAULT_HEIGHT,
        cols: DEFAULT_WIDTH,
        pixel_width: u16::value_from(cell_width.saturating_mul(usize::from(DEFAULT_WIDTH)))
            .unwrap_or(0),
        pixel_height: u16::value_from(cell_height.saturating_mul(usize::from(DEFAULT_HEIGHT)))
            .unwrap_or(0),
    }
}

pub struct FreminalPtyInputOutput {
    /// Holds the extracted terminfo directory alive for the lifetime of the PTY.
    /// `None` on Windows where terminfo is not used.
    _termcaps: Option<TempDir>,
    /// Receives a signal when the child process exits.
    ///
    /// On Unix the PTY reader thread detects child exit via `read() == 0` and
    /// drops the `PtyRead` sender, which is sufficient.  On Windows the `ConPTY`
    /// keeps the read pipe open after the child exits, so the reader thread
    /// blocks indefinitely.  A dedicated watcher thread calls `child.wait()`
    /// and sends the child's [`ChildExitStatus`] here when it exits, giving the consumer thread a
    /// reliable cross-platform shutdown signal, carrying how the child ended.
    pub child_exit_rx: Receiver<ChildExitStatus>,
    /// Shared atomic flag reflecting whether the PTY slave currently has
    /// `ECHO` disabled (i.e. a password prompt is active).
    ///
    /// Updated by the reader thread once per PTY read burst (event-driven, no
    /// standing timer) using `PtyReader::get_termios()` on a termios-capable
    /// reader clone.  Compiled only on Unix; on Windows the `#[cfg(unix)]`
    /// termios block is omitted entirely, so the atomic stays at its default
    /// `false`.  Read by the GUI via a cheap `Relaxed` load without any locking
    /// overhead.
    pub echo_off: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// OS process ID of the PTY child shell.
    ///
    /// Used by the GUI layer for CWD discovery (via a platform-specific path readback) when saving layouts and recording snapshots.
    /// `None` on platforms where `portable_pty` cannot report the PID.
    pub child_pid: Option<u32>,
    /// Shared shutdown flag for the PTY reader thread.
    ///
    /// Set to `true` by the PTY consumer thread immediately before it exits
    /// because the GUI dropped its input channel. The reader thread reads it
    /// to classify a failed `send` as an expected teardown rather than an
    /// error. See [`RunTerminalResult::reader_shutdown`].
    pub reader_shutdown: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Return a safe temp directory path, bypassing `TMPDIR` which may be poisoned
/// by Nix devshell sandbox environments (pointing to e.g. `/build` which does
/// not exist at runtime).
///
/// Resolution order:
/// 1. `XDG_RUNTIME_DIR` — per-user volatile dir guaranteed to exist on systemd
///    systems (typically `/run/user/<uid>`).
/// 2. `std::env::temp_dir()` — platform-native fallback (`%TEMP%` on Windows,
///    `/tmp` on Linux/macOS).  Validated with `.is_dir()` to catch poisoned
///    environment variables (e.g. `TMPDIR=/build` in Nix sandboxes).
/// 3. On Unix only: hardcoded `/tmp` as a last resort.
fn safe_temp_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        let path = PathBuf::from(&xdg);
        if path.is_dir() {
            return path;
        }
    }
    let system_temp = std::env::temp_dir();
    if system_temp.is_dir() {
        return system_temp;
    }
    // On Unix, /tmp is virtually always available even when env vars are
    // poisoned (e.g. inside Nix build sandboxes).
    #[cfg(unix)]
    {
        let fallback = PathBuf::from("/tmp");
        if fallback.is_dir() {
            return fallback;
        }
    }
    // All validation failed — return the system default anyway and let the
    // caller surface the error when it tries to create a temp directory.
    system_temp
}

fn extract_terminfo() -> Result<TempDir, ExtractTerminfoError> {
    let mut terminfo_tarball = tar::Archive::new(TERMINFO);
    let base = safe_temp_dir();
    let temp_dir = TempDir::new_in(&base).map_err(|e| ExtractTerminfoError::CreateTempDir {
        source: e,
        path: base,
    })?;
    terminfo_tarball
        .unpack(temp_dir.path())
        .map_err(ExtractTerminfoError::Extraction)?;

    Ok(temp_dir)
}

/// The platforms that differ in where a child finds the `xterm-freminal` entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TerminfoPlatform {
    /// Looks for a terminfo tree inside a `.app` bundle.
    MacOs,
    /// Has no terminfo database, so nothing is made available.
    Windows,
    /// Extracts the embedded entry per pane.
    Other,
}

impl TerminfoPlatform {
    const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Other
        }
    }
}

/// Where the child's terminfo directory comes from.
#[derive(Debug, PartialEq, Eq)]
enum TerminfoSource {
    /// No terminfo directory is set up.
    Unused,
    /// The terminfo tree shipped inside the `.app` bundle; nothing is extracted.
    Bundle(PathBuf),
    /// The embedded tarball is extracted into a per-pane temporary directory.
    PerPaneExtraction,
}

/// The terminfo tree of the `.app` bundle containing `exe`, if `exe` has the shape
/// `<dir>/<Name>.app/Contents/MacOS/<exe>`.
///
/// Pure: it only inspects the path, so whether the directory exists is checked
/// separately and the shape can be tested on every platform.
fn bundle_terminfo_dir(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    let contents_dir = macos_dir.parent()?;
    let app_dir = contents_dir.parent()?;
    if macos_dir.file_name()? != "MacOS" || contents_dir.file_name()? != "Contents" {
        return None;
    }
    // `extension` is `None` for a bare `.app` (no stem), which is not a bundle name.
    if app_dir.extension()? != "app" {
        return None;
    }
    Some(contents_dir.join("Resources").join("terminfo"))
}

/// The existing terminfo directory of the bundle the running executable lives in.
///
/// The executable path is canonicalised first: the Nix Darwin package makes
/// `$out/bin/freminal` a symlink into `Freminal.app/Contents/MacOS/freminal`.
///
/// A `.app` built locally with `cargo bundle` has no such directory (the release
/// workflows copy the tree in after bundling), so this returns `None` there and
/// the entry is extracted per pane instead.
fn running_bundle_terminfo_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    bundle_terminfo_dir(&exe).filter(|dir| dir.is_dir())
}

/// Decide where the child's terminfo directory comes from.
///
/// `bundle_dir` is an existing bundle terminfo directory, if there is one; it is
/// only consulted on macOS. When it is used, per-pane extraction is skipped.
fn terminfo_source(platform: TerminfoPlatform, bundle_dir: Option<PathBuf>) -> TerminfoSource {
    match (platform, bundle_dir) {
        (TerminfoPlatform::Windows, _) => TerminfoSource::Unused,
        (TerminfoPlatform::MacOs, Some(dir)) => TerminfoSource::Bundle(dir),
        (TerminfoPlatform::MacOs | TerminfoPlatform::Other, _) => TerminfoSource::PerPaneExtraction,
    }
}

/// Names the pane's own terminfo directory in the child's environment.
///
/// Internal: freminal sets it next to `TERMINFO`, so a freminal started inside a
/// pane can tell the `TERMINFO` it inherits (the parent pane's directory) from one
/// the user exported.  It is not a setting and nothing reads it but freminal.
const FREMINAL_TERMINFO_ENV: &str = "FREMINAL_TERMINFO";

/// The terminfo variables the child is given: `TERMINFO` and `FREMINAL_TERMINFO`
/// always, `TERMINFO_DIRS` only when a user-supplied `TERMINFO` has to stay
/// reachable.
#[derive(Debug, PartialEq, Eq)]
struct TerminfoEnv {
    /// Both `TERMINFO` and `FREMINAL_TERMINFO` are set to this.
    terminfo: PathBuf,
    /// `None` leaves the inherited `TERMINFO_DIRS` (set or not) untouched.
    terminfo_dirs: Option<OsString>,
}

/// Decide the child's terminfo variables from the pane's directory and the
/// variables the parent process has.
///
/// `TERMINFO` is always the pane's directory `dir` (the bundle directory when
/// there is one, otherwise the per-pane temporary directory), whatever `TERM` is.
/// It is the first place ncurses looks and is not exclusive: the first directory
/// in its search order that holds the requested entry wins, and a lookup that
/// misses falls through to the rest (ncurses `db_iterator.c`: `$TERMINFO`, then
/// `$HOME/.terminfo`, then `$TERMINFO_DIRS`, then the compiled-in default).  So a
/// stale per-user `~/.terminfo` copy cannot shadow the pane's entry, and
/// `TERM=xterm-256color` still resolves from the system database.  This is what
/// kitty and Ghostty do with their bundled directories.
///
/// Setting `TERMINFO` would hide a `TERMINFO` the user exported (a private
/// database for a custom `TERM`).  So when the parent has a non-empty `TERMINFO`
/// it is moved to the front of the child's `TERMINFO_DIRS`, followed by the
/// parent's `TERMINFO_DIRS`; when that is unset (or empty) the value ends with an
/// empty element, which ncurses reads as the compiled-in default, so the system
/// database stays reachable.  Without an inherited `TERMINFO` the inherited
/// `TERMINFO_DIRS` is left alone.  Because the moved directory is searched after
/// `~/.terminfo`, a same-named entry there shadows the user's `TERMINFO`.
///
/// An inherited `TERMINFO` that freminal itself set is not the user's and is not
/// moved, or nested panes would chain every ancestor's temporary directory into
/// `TERMINFO_DIRS`.  It is freminal's when it equals `dir`, or when it equals the
/// inherited `FREMINAL_TERMINFO` (the directory a parent freminal pane named).  A
/// `TERMINFO` the user exported inside a pane differs from `FREMINAL_TERMINFO` and
/// is kept.  Paths are compared as `OsStr`, byte for byte.
fn terminfo_env(
    dir: &Path,
    inherited_terminfo: Option<&OsStr>,
    inherited_freminal_terminfo: Option<&OsStr>,
    inherited_terminfo_dirs: Option<&OsStr>,
) -> TerminfoEnv {
    let terminfo_dirs = inherited_terminfo
        .filter(|inherited| !inherited.is_empty())
        .filter(|inherited| *inherited != dir.as_os_str())
        .filter(|inherited| inherited_freminal_terminfo != Some(*inherited))
        .map(|inherited| {
            let mut dirs = inherited.to_os_string();
            dirs.push(":");
            if let Some(rest) = inherited_terminfo_dirs {
                dirs.push(rest);
            }
            dirs
        });
    TerminfoEnv {
        terminfo: dir.to_path_buf(),
        terminfo_dirs,
    }
}

/// Apply [`terminfo_env`] to `cmd`, reading the inherited values from the
/// builder's environment (which starts as the parent's).
fn apply_terminfo_env(cmd: &mut CommandBuilder, dir: &Path) {
    let env = terminfo_env(
        dir,
        cmd.get_env("TERMINFO"),
        cmd.get_env(FREMINAL_TERMINFO_ENV),
        cmd.get_env("TERMINFO_DIRS"),
    );
    cmd.env("TERMINFO", &env.terminfo);
    cmd.env(FREMINAL_TERMINFO_ENV, &env.terminfo);
    if let Some(dirs) = env.terminfo_dirs {
        cmd.env("TERMINFO_DIRS", dirs);
    }
}

#[derive(Error, Debug)]
enum ExtractTerminfoError {
    #[error("failed to extract")]
    Extraction(#[source] std::io::Error),
    #[error("failed to create temp dir in {path}")]
    CreateTempDir {
        #[source]
        source: std::io::Error,
        path: PathBuf,
    },
}

/// Errors produced while initializing a PTY (opening the pty, spawning the
/// child, installing terminfo, cloning reader handles, etc.).
///
/// `portable_pty` surfaces its own errors as `anyhow::Error`. To keep
/// `freminal-terminal-emulator` free of `anyhow` we eagerly stringify those
/// errors into the [`PtyInitError::Spawn`] variant. Typed variants are used
/// for categories we can act on programmatically: a shell or command that
/// could not be started is a [`SpawnFailure`] in [`PtyInitError::StartProgram`].
#[derive(Error, Debug)]
pub enum PtyInitError {
    /// A PTY dimension (rows, cols, `pixel_width`, `pixel_height`) exceeded
    /// `u16::MAX` during conversion to [`portable_pty::PtySize`].
    #[error("PTY dimension exceeded u16::MAX")]
    SizeConversion(#[source] conv2::PosOverflow<usize>),
    /// `portable_pty` failed to open the pty, spawn the child, or clone the
    /// reader. The wrapped string is the upstream error's `Display`.
    #[error("portable_pty error: {0}")]
    Spawn(String),
    /// The shell or command could not be started. The failure names the
    /// program and the reason, and never carries environment contents.
    ///
    /// Every failure of the spawn call is reported here, including setup
    /// failures before the program is executed (descriptor duplication,
    /// `setsid`, the controlling terminal); the reason is then the OS error.
    #[error(transparent)]
    StartProgram(SpawnFailure),
    /// An I/O error occurred while configuring the PTY (e.g. writing
    /// recording preambles, creating directories).
    #[error("I/O error during PTY setup")]
    Io(#[from] std::io::Error),
    /// Extracting the embedded terminfo tarball failed.
    #[error("failed to extract embedded terminfo")]
    ExtractTerminfo(String),
}

impl PtyInitError {
    /// The failure to start the shell or command, when that is what went wrong.
    #[must_use]
    pub const fn spawn_failure(&self) -> Option<&SpawnFailure> {
        match self {
            Self::StartProgram(failure) => Some(failure),
            _ => None,
        }
    }
}

/// The directory the child will start in, as `portable-pty` picks it: the
/// requested working directory when it exists, else the home directory when
/// that exists, else the root. The home directory is `$HOME` when set, and
/// otherwise (on Unix) the one in the password database, as `portable-pty`
/// resolves it.
fn spawn_working_dir(cmd: &CommandBuilder) -> Option<PathBuf> {
    cmd.get_cwd()
        .map(PathBuf::from)
        .filter(|dir| dir.is_dir())
        .or_else(|| home_dir(cmd).filter(|dir| dir.is_dir()))
        .or_else(|| Some(PathBuf::from("/")))
}

/// `$HOME` from the command's environment, else the password-database home.
#[cfg(unix)]
fn home_dir(cmd: &CommandBuilder) -> Option<PathBuf> {
    cmd.get_env("HOME").map(PathBuf::from).or_else(|| {
        nix::unistd::User::from_uid(nix::unistd::getuid())
            .ok()
            .flatten()
            .map(|user| user.dir)
    })
}

#[cfg(not(unix))]
fn home_dir(cmd: &CommandBuilder) -> Option<PathBuf> {
    cmd.get_env("HOME").map(PathBuf::from)
}

/// The result of [`run_terminal`], bundling all values that the caller
/// needs after the PTY threads are launched.
pub struct RunTerminalResult {
    /// Receives how the child ended when the child process exits.
    pub child_exit_rx: Receiver<ChildExitStatus>,
    /// Shared atomic flag reflecting whether the PTY slave currently has
    /// `ECHO` disabled.
    ///
    /// The reader thread checks `PtyReader::get_termios()` once per PTY read
    /// burst (event-driven; no standing timer). The GUI reads it atomically
    /// via a cheap `Relaxed` load. `Arc` lets both threads share ownership
    /// without a lock.
    pub echo_off: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// OS process ID of the PTY child (shell or direct command).
    ///
    /// `None` on platforms where `portable_pty` cannot report the PID.
    /// Used by the GUI layer for CWD discovery (via a platform-specific path readback) when saving layouts and recording snapshots.
    pub child_pid: Option<u32>,
    /// Shared shutdown flag for the PTY reader thread.
    ///
    /// The PTY consumer thread sets this to `true` immediately before it
    /// exits due to the GUI dropping its input channel (pane/tab/window
    /// teardown while the child is still alive). The reader thread reads it
    /// when a `send` fails to distinguish an expected teardown (logged at
    /// `debug`) from an anomalous receiver disappearance (logged at `error`).
    pub reader_shutdown: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// What the PTY reader thread does with what it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReaderDelivery {
    /// Hand each read to the PTY consumer thread.
    Forwarding,
    /// The pane closed: discard each read until the reader is woken (or, when
    /// it cannot be woken, until the child has been reaped).
    Draining,
}

/// How the PTY reader thread waits for output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReaderWait {
    /// Wait for output or for the pane's close, so the reader can let go of
    /// its master descriptor when the pane closes (see `reader_wake`).
    #[cfg(unix)]
    Wakeable,
    /// Block in `read()`: the reader cannot wait for the close, so it ends
    /// only with the output (or, after the pane closes, with the child).
    Blocking,
}

/// What the reader does after waiting for output.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReaderStep {
    /// Read the output.
    Read,
    /// The pane closed: stop reading and end the thread.
    Stop,
}

/// Choose how a reader waits: wakeable when its descriptor can be waited on.
/// Otherwise it tells the writer thread not to wait for it.
#[cfg(unix)]
fn initial_reader_wait(wake: &ReaderWake, reader: &dyn portable_pty::PtyReader) -> ReaderWait {
    if reader.wait_fd().is_some() {
        ReaderWait::Wakeable
    } else {
        warn!("PTY reader has no descriptor to wait on; falling back to blocking reads");
        wake.report_unwakeable();
        ReaderWait::Blocking
    }
}

/// Wait until the reader should read, or stop. In [`ReaderWait::Blocking`]
/// mode there is nothing to wait for: the read itself blocks. A failed wait
/// switches the reader to blocking reads for the rest of the pane.
#[cfg(unix)]
fn await_output(
    wake: &ReaderWake,
    reader: &dyn portable_pty::PtyReader,
    wait: &mut ReaderWait,
) -> ReaderStep {
    if *wait == ReaderWait::Blocking {
        return ReaderStep::Read;
    }
    let readiness = reader
        .wait_fd()
        .map_or(Readiness::Unwakeable, |fd| wake.wait(fd));
    match readiness {
        Readiness::Output => ReaderStep::Read,
        Readiness::Woken => ReaderStep::Stop,
        Readiness::Unwakeable => {
            warn!("PTY reader cannot wait for its pane's close; falling back to blocking reads");
            wake.report_unwakeable();
            *wait = ReaderWait::Blocking;
            ReaderStep::Read
        }
    }
}

/// How the PTY reader thread should treat a failed `send` of PTY output.
///
/// The `PtyRead` receiver is owned by the PTY consumer thread. When a `send`
/// fails the receiver is gone, but there are two very different reasons for
/// that, and they must not be conflated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReaderSendFailure {
    /// The consumer thread set the shutdown flag before exiting because the
    /// GUI dropped the pane (pane/tab/window teardown while the child is
    /// still alive). This is expected and should be logged at `debug`.
    ExpectedShutdown,
    /// The receiver disappeared while the reader was supposed to keep
    /// running. This signals a real teardown-ordering bug and is logged at
    /// `error`.
    Anomalous,
}

/// Classify a failed PTY-output `send` using the shared shutdown flag.
///
/// Pure decision function so the reader thread's error-vs-debug branch is
/// unit-testable without spawning a PTY.
const fn classify_reader_send_failure(shutdown_signalled: bool) -> ReaderSendFailure {
    if shutdown_signalled {
        ReaderSendFailure::ExpectedShutdown
    } else {
        ReaderSendFailure::Anomalous
    }
}

/// The receiving end of the bounded terminal-reply queue, with the byte counter
/// it shares with the handler that fills it.
///
/// `queued_bytes` is the number of reply bytes sent on the channel and not yet
/// written to the PTY.  The handler adds to it when it queues a reply and drops
/// replies past `MAX_QUEUED_REPLY_BYTES`; the writer thread subtracts when it
/// has written one (see `run_writer_loop`).
pub struct ReplyQueue {
    /// Receives terminal-generated replies.
    pub rx: Receiver<PtyWrite>,
    /// Reply bytes queued on `rx` and not yet written.
    pub queued_bytes: Arc<AtomicUsize>,
    /// Latest-value slot for a pending DECCOLM resize, shared with the handler.
    /// The handler stores the requested size here and queues a
    /// `PtyWrite::ApplyPendingResize` marker only when the slot was empty; the
    /// writer takes the slot when it applies a marker (see `apply_and_release`).
    pub pending_resize: Arc<ArcSwapOption<FreminalTerminalSize>>,
}

/// Release the bytes of a reply the writer has finished with from the shared
/// queued-bytes counter, saturating at zero so a mismatch can never wrap it.
///
/// Only `PtyWrite::Write` carries counted bytes; any other message is ignored.
fn release_reply_bytes(queued_bytes: &AtomicUsize, msg: &PtyWrite) {
    let PtyWrite::Write(data) = msg else {
        return;
    };
    let len = data.len();
    // The closure always returns `Some`, so the update cannot fail.
    let _ = queued_bytes.try_update(Ordering::Relaxed, Ordering::Relaxed, |queued| {
        Some(queued.saturating_sub(len))
    });
}

/// Drive the PTY writer thread: apply every message from the user channel and
/// the reply channel, in batches, until the user channel disconnects.
///
/// Two channels feed the writer.  `user_rx` is unbounded
/// and carries keystrokes, paste, raw bytes and `PtyWrite::Resize`.  `replies.rx`
/// is bounded (`REPLY_QUEUE_CAPACITY` messages and `MAX_QUEUED_REPLY_BYTES`
/// bytes) and carries only terminal-generated replies, so a child that stops
/// reading its tty cannot make a flood of queries grow memory without bound;
/// the handler drops replies that do not fit.  After applying a message from
/// the reply channel the loop releases its bytes from `replies.queued_bytes`
/// (messages from the user channel never touch the counter).
///
/// The user channel is always preferred: a pending keystroke is written before
/// any pending reply.  A reply and a keystroke that are both pending at the
/// same moment can therefore be written in either order (user first).  That is
/// acceptable because a reply answers a query independently of typed input; the
/// application has no way to rely on the relative order of the two.  The same
/// holds for `PtyWrite::Resize`, which travels on the user channel: a resize
/// can be applied before replies that were queued earlier, so a reply may be
/// written after the PTY already has its new size.
///
/// Both channels are drained in one batch after each wake-up.  The loop ends
/// when the user channel disconnects (the emulator and the GUI dropped every
/// sender), as it did when there was one channel.  A disconnected reply channel
/// alone does not end it: the loop stops watching that channel and carries on
/// with the user channel only, without spinning.
fn run_writer_loop(
    user_rx: &Receiver<PtyWrite>,
    replies: &ReplyQueue,
    mut apply: impl FnMut(&PtyWrite),
) {
    let reply_rx = &replies.rx;
    let mut replies_open = true;
    loop {
        let (first, source) = if replies_open {
            crossbeam_channel::select_biased! {
                recv(user_rx) -> msg => match msg {
                    Ok(msg) => (msg, WriteSource::User),
                    Err(_) => return,
                },
                recv(reply_rx) -> msg => {
                    let Ok(msg) = msg else {
                        replies_open = false;
                        continue;
                    };
                    (msg, WriteSource::Reply)
                },
            }
        } else {
            match user_rx.recv() {
                Ok(msg) => (msg, WriteSource::User),
                Err(_) => return,
            }
        };
        apply_and_release(replies, source, &first, &mut apply);

        // Drain whatever else is queued in one batch, user channel first.
        loop {
            if let Ok(more) = user_rx.try_recv() {
                apply_and_release(replies, WriteSource::User, &more, &mut apply);
                continue;
            }
            if replies_open {
                match reply_rx.try_recv() {
                    Ok(more) => {
                        apply_and_release(replies, WriteSource::Reply, &more, &mut apply);
                        continue;
                    }
                    Err(TryRecvError::Disconnected) => replies_open = false,
                    Err(TryRecvError::Empty) => {}
                }
            }
            break;
        }
    }
}

/// Which channel the writer loop received a message from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteSource {
    /// The unbounded user channel: keystrokes, paste, raw bytes, resizes.
    User,
    /// The bounded reply channel: terminal-generated replies.
    Reply,
}

/// Apply `msg`, then, if it came from the reply channel, release its bytes
/// from the shared queued-bytes counter.  The release follows the write so the
/// bytes stay counted while the message is still held by the writer.
///
/// A `PtyWrite::ApplyPendingResize` marker is resolved here: the pending-resize
/// slot is taken, and its size, if any, is applied as a `PtyWrite::Resize`.  An
/// empty slot (the size was already applied by an earlier marker) is a no-op.
fn apply_and_release(
    replies: &ReplyQueue,
    source: WriteSource,
    msg: &PtyWrite,
    apply: &mut impl FnMut(&PtyWrite),
) {
    if matches!(msg, PtyWrite::ApplyPendingResize) {
        if let Some(size) = replies.pending_resize.swap(None) {
            apply(&PtyWrite::Resize(FreminalTerminalSize::clone(&size)));
        }
    } else {
        apply(msg);
    }
    if source == WriteSource::Reply {
        release_reply_bytes(&replies.queued_bytes, msg);
    }
}

/// How loudly a failed PTY write is reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteFailureReport {
    /// The first failure of a run: an error, because something is wrong.
    First,
    /// A further failure in the same run: debug only. A pane whose child has
    /// ended still has terminal-generated writes (in-band resize reports,
    /// colour-scheme reports) that nobody can read, and one error per write
    /// would flood the log.
    Repeat,
}

/// Counts consecutive failed PTY writes so a PTY nobody reads is reported
/// once, not once per write. A successful write starts a new run.
#[derive(Debug, Default)]
struct WriteFailures {
    consecutive: u32,
}

impl WriteFailures {
    /// Record one failed write and say how to report it.
    const fn record(&mut self) -> WriteFailureReport {
        self.consecutive = self.consecutive.saturating_add(1);
        if self.consecutive == 1 {
            WriteFailureReport::First
        } else {
            WriteFailureReport::Repeat
        }
    }

    /// Record a successful write.
    const fn record_success(&mut self) {
        self.consecutive = 0;
    }
}

/// Process a single `PtyWrite` message: either write data or resize the PTY.
fn process_pty_write(
    writer: &mut Box<dyn std::io::Write + Send>,
    master: &dyn MasterPty,
    msg: &PtyWrite,
    failures: &mut WriteFailures,
) {
    match msg {
        PtyWrite::Write(data) => match writer.write_all(data) {
            Ok(()) => failures.record_success(),
            Err(e) => match failures.record() {
                WriteFailureReport::First => error!("Failed to write to pty: {e}"),
                WriteFailureReport::Repeat => debug!("Failed to write to pty: {e}"),
            },
        },
        // `ApplyPendingResize` is resolved into a `Resize` by
        // `apply_and_release` before this runs, so there is nothing to do.
        PtyWrite::ApplyPendingResize => {}
        PtyWrite::Resize(size) => {
            let size: PtySize = match pty_size_from_terminal_size(size) {
                Ok(size) => size,
                Err(e) => {
                    error!("failed to convert size {e}");
                    return;
                }
            };

            debug!("resizing pty to {size:?}");

            if let Err(e) = master.resize(size) {
                error!("Failed to resize pty: {e}");
            }
        }
    }
}

/// The pane closed: close the line (wake the reader so it lets go of its copy
/// of the master, then drop the master, which hangs the line up), then hang
/// the child up if it is still running, and kill it if it outlives the grace
/// period (see `pane_teardown`).  Runs on the PTY writer thread, which owns
/// the master, so the foreground process group is read from it before it is
/// dropped.
#[cfg(unix)]
fn end_child_on_close(
    teardown: &ChildTeardown,
    master: Box<dyn MasterPty + Send>,
    stop: ReaderStop,
    child_pid: Option<u32>,
) {
    use nix::unistd::Pid;

    let child = child_pid
        .and_then(|pid| i32::try_from(pid).ok())
        .map(Pid::from_raw);
    let foreground = master.process_group_leader().map(Pid::from_raw);
    let _ = teardown.hang_up(
        child,
        foreground,
        super::pane_teardown::HANGUP_GRACE,
        move || {
            // The reader holds a copy of the master: let it go first, so the
            // drop below is the last close and the kernel hangs the line up.
            stop.stop();
            drop(master);
        },
    );
}

/// The pane closed: records that freminal ended the child, then drops the
/// master, which closes the pseudoconsole and ends the processes attached to
/// it.
#[cfg(not(unix))]
fn end_child_on_close(
    teardown: &ChildTeardown,
    master: Box<dyn MasterPty + Send>,
    _child_pid: Option<u32>,
) {
    teardown.pane_closed();
    drop(master);
}

/// Configuration for spawning a PTY child process.
pub struct PtySpawnConfig<'a> {
    /// Optional explicit command to run instead of the shell.
    pub command: Option<(String, Vec<String>)>,
    /// Shell executable override. Used when `command` is `None`.
    pub shell: Option<String>,
    /// Working directory for the child process.
    pub cwd: Option<&'a Path>,
    /// Extra environment variables to set on the child process.
    pub extra_env: Option<&'a HashMap<String, String>>,
    /// Whether to set `TERM_PROGRAM=freminal` and `TERM_PROGRAM_VERSION` on the
    /// child process before applying `extra_env`, and to inject the
    /// shell-integration scripts.  Driven by
    /// `config.shell_integration.set_term_program`.
    pub term_program: TermProgramEnv,
    /// Whether the shell-integration `sudo` wrapper that preserves `TERMINFO`
    /// is on.  Driven by `config.shell_integration.sudo_preserve_terminfo`
    /// (on by default); only takes effect when shell integration is injected.
    pub sudo_terminfo: SudoTerminfo,
    /// The `TERM` set on the child: the single per-pane value, already
    /// resolved with `[shell] term` and the pane's `extra_env` `TERM`
    /// (see [`TermName::resolve`]).  XTGETTCAP `TN` and the FREC `term`
    /// metadata use the same value.
    pub term: &'a TermName,
}

/// Build the `(key, value)` pairs Freminal sets on every PTY child to
/// announce itself via `TERM_PROGRAM` / `TERM_PROGRAM_VERSION`.
///
/// The version string is `"<cargo-version> (<git-describe>)"`, matching
/// what Freminal has emitted since before the `set_term_program` option existed.  Both values are formed at
/// runtime to keep the `VERGEN_GIT_DESCRIBE` suffix exact, so this
/// helper returns owned `String`s rather than `&'static str`.
///
/// Applied BEFORE per-pane `extra_env` so user/layout env overrides
/// take precedence (last-write-wins via `cmd.env`).
#[must_use]
pub fn term_program_env_pairs() -> [(&'static str, String); 2] {
    let version = format!(
        "{} ({})",
        env!("CARGO_PKG_VERSION"),
        env!("VERGEN_GIT_DESCRIBE")
    );
    [
        ("TERM_PROGRAM", String::from("freminal")),
        ("TERM_PROGRAM_VERSION", version),
    ]
}

/// Set `TERM` on the child to the pane's resolved [`TermName`].
fn apply_term_env(cmd: &mut CommandBuilder, term: &TermName) {
    cmd.env("TERM", term.as_str());
}

/// Apply the per-pane `env` map to the child.
///
/// `TERM` is skipped: it was folded into the pane's [`TermName`] and already set by
/// [`apply_term_env`], so setting it again could only introduce a value that
/// disagrees with what XTGETTCAP `TN` and the FREC metadata report.  Every key
/// [`TermName::is_env_key`] matches is skipped (on Windows that includes other
/// letter cases), so an empty `TERM` in the map cannot blank the child's `TERM`.
fn apply_extra_env(cmd: &mut CommandBuilder, env: &HashMap<String, String>) {
    let platform = TermPlatform::current();
    for (key, value) in env {
        if !TermName::is_env_key(platform, key) {
            cmd.env(key, value);
        }
    }
}

/// Shell flavour recognised by Freminal's spawn-time shell-integration
/// injection.  Anything else is treated as "unknown" — no injection
/// happens and the child is spawned with the default environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shell {
    Bash,
    Zsh,
    Fish,
}

/// Detect the shell flavour from a program path.  Matches on the file
/// basename so paths like `/usr/local/bin/bash` and `/bin/bash` both
/// resolve to `Shell::Bash`.  Returns `None` for unrecognised shells.
fn detect_shell(program: &str) -> Option<Shell> {
    let basename = Path::new(program)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(program);
    // Strip an optional `.exe` suffix for Windows.
    let stem = basename.strip_suffix(".exe").unwrap_or(basename);
    match stem {
        "bash" => Some(Shell::Bash),
        "zsh" => Some(Shell::Zsh),
        "fish" => Some(Shell::Fish),
        _ => None,
    }
}

/// The shell program that will actually run, for deciding which integration to
/// inject.
///
/// An explicit shell (`--shell`, `[shell] path`, a layout override) is the
/// program as given.  A default-program builder runs whatever
/// [`CommandBuilder::get_shell`] resolves, which is what `portable_pty` runs on
/// each platform: on Unix the builder's `SHELL` if it is executable, otherwise
/// the account's login shell; on Windows `ComSpec` (`cmd.exe`), which is none
/// of the recognised shells.  The pane's `env` is applied to the builder only
/// after the integration is injected, so it is applied to a copy here exactly
/// as [`run_terminal`] applies it, and the answer matches what is run.
fn resolve_shell_program(
    cmd: &CommandBuilder,
    explicit: Option<&str>,
    pane_env: Option<&HashMap<String, String>>,
) -> String {
    if let Some(program) = explicit {
        return program.to_owned();
    }
    let mut probe = cmd.clone();
    if let Some(env) = pane_env {
        apply_extra_env(&mut probe, env);
    }
    probe.get_shell()
}

/// Decide whether and how a spawn gets shell integration: the recognised shell
/// and the program that will run it.
///
/// Only a shell spawn with `term_program` set to `Advertise` can be injected, so
/// the program is not resolved otherwise (resolving it runs the builder's
/// executability check, which logs a warning for a `SHELL` that is not
/// executable).  `explicit` is the shell named by `--shell`, `[shell] path` or a
/// layout; `cmd` is the builder before the pane's `env` is applied.
///
/// On macOS the login launch of Apple's `/bin/bash` is not planned either (see
/// [`is_apple_system_bash_login`]): it starts as it does with integration off.
fn plan_shell_integration(
    cmd: &CommandBuilder,
    program_kind: SpawnedProgramKind,
    term_program: TermProgramEnv,
    explicit: Option<&str>,
    pane_env: Option<&HashMap<String, String>>,
) -> Option<(Shell, String)> {
    if program_kind != SpawnedProgramKind::Shell || term_program != TermProgramEnv::Advertise {
        return None;
    }
    let program = resolve_shell_program(cmd, explicit, pane_env);
    let shell = detect_shell(&program)?;
    if shell == Shell::Bash
        && declines_bash_injection(
            HostOs::current(),
            BashLaunch::select(TermPlatform::current(), cmd),
            &program,
        )
    {
        info!(
            "shell integration is not loaded into macOS's built-in bash: it ignores ENV in POSIX \
             mode, which the login launch relies on; set [shell] path or install a newer bash"
        );
        return None;
    }
    Some((shell, program))
}

/// The operating system freminal is running on, as far as the bash launch
/// decision cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostOs {
    MacOs,
    Windows,
    Other,
}

impl HostOs {
    const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Other
        }
    }
}

/// Apple's bash lives here; it is a real file, so its canonical path is itself.
const APPLE_SYSTEM_BASH: &str = "/bin/bash";

/// Whether this launch is the login injection into Apple's own bash.
///
/// Apple's bash 3.2 never reads `$ENV` in an interactive POSIX-mode shell, which
/// is the way the login launch gets the integration script in, so the launch
/// would give a `--posix` shell with no integration.  Such a spawn is left as it
/// would be with integration off.  An explicit shell is a non-login launch, which
/// uses `--rcfile` and works there, so only the login launch is declined.
///
/// `canonical` is the canonicalized program.  The program is identified by its
/// path rather than by running it to see whether it honours `ENV`, because a
/// spawn must not run an extra process.
fn is_apple_system_bash_login(os: HostOs, launch: BashLaunch, canonical: &Path) -> bool {
    os == HostOs::MacOs && launch == BashLaunch::Login && canonical == Path::new(APPLE_SYSTEM_BASH)
}

/// [`is_apple_system_bash_login`] for a program as resolved: canonicalizes it
/// (as given when that fails) only when the OS and launch could make it true.
fn declines_bash_injection(os: HostOs, launch: BashLaunch, program: &str) -> bool {
    if os != HostOs::MacOs || launch != BashLaunch::Login {
        return false;
    }
    let canonical = std::fs::canonicalize(program).unwrap_or_else(|_| PathBuf::from(program));
    is_apple_system_bash_login(os, launch, &canonical)
}

/// Apply shell-integration env injection to `cmd` for `shell`, using
/// `resources` as the shell-integration resources directory.  Called
/// from [`run_terminal`] when (a) no explicit positional command was
/// passed, (b) `term_program` is `Advertise`, and (c) the program path
/// matches a recognised shell.
///
/// `shell_program` is the resolved shell executable path (from `--shell`,
/// a layout override, or `$SHELL`).  It is required so that shells which
/// need extra spawn-time arguments (currently only bash, which needs
/// `--posix --login` for the login launch or `--rcfile` for the non-login one)
/// can be promoted from a *default-prog* builder to an explicit
/// `[shell, args...]` builder.
///
/// # The default-prog / explicit-arg trap
///
/// A [`CommandBuilder`] created via `new_default_prog()` resolves its
/// program lazily at spawn time (it runs `$SHELL` as a login shell).  The
/// moment any argument is pushed via `arg()`, the builder is no longer a
/// default-prog builder and `args[0]` is treated as the *executable*.  So
/// naively calling `cmd.arg("--posix")` makes `portable_pty` try to spawn
/// a program literally named `--posix`, which fails with "doesn't exist on
/// the filesystem" — producing a blank window for every bash user.  To add
/// args we must therefore seed `args[0]` with the real shell path via
/// [`CommandBuilder::replace_default_prog`].
///
/// # bash
///
/// Integration on must start the same kind of shell, reading the same
/// startup files, as integration off.  `portable_pty` starts the Unix default
/// program as a login shell (`argv[0]` `-bash`) and an explicit shell as a
/// non-login one, so [`BashLaunch`] picks the same kind:
///
/// - **Login** (Unix default program): `[shell, "--posix", "--login"]` with
///   `ENV` set to the integration script.  An interactive bash in POSIX mode
///   reads only `$ENV`, so the script is the way in; it leaves POSIX mode and
///   reads the login files itself.  The user's own `ENV` is kept in
///   `__FREMINAL_BASH_ENV` and `__FREMINAL_BASH_RESTORE_ENV=1` tells the
///   script to put it back.  An exported `BASHOPTS` is copied to
///   `__FREMINAL_BASH_OPTS` so the script can re-apply it.
/// - **Non-login** (an explicit shell; on Windows the only bash there is, since
///   the default program is `cmd.exe`): the script is
///   passed as `--rcfile`.  `ENV` is untouched and all sentinels are removed,
///   so bash reads its own system bashrc and then the script.
///
/// # zsh and fish
///
/// zsh gets `ZDOTDIR` set to freminal's directory and the user's own value in
/// `__FREMINAL_ZSH_ZDOTDIR`.  fish gets freminal's resources directory first in
/// `XDG_DATA_DIRS`, that directory in `__FREMINAL_FISH_DATA_DIR` and the user's
/// own value in `__FREMINAL_FISH_XDG_DATA_DIRS`.  The user's value is read from
/// the builder as an `OsStr`, so bytes that are not UTF-8 survive.
///
/// The returned [`ShellInjection`] lets the caller re-assert the environment
/// after the per-pane environment (which may name `ENV`, `ZDOTDIR`,
/// `XDG_DATA_DIRS` or the sentinels) is applied.
fn inject_shell_integration_env(
    cmd: &mut CommandBuilder,
    shell: Shell,
    resources: &Path,
    shell_program: &str,
) -> ShellInjection {
    match shell {
        Shell::Bash => {
            let script = resources.join("bash").join("freminal-init.bash");
            match BashLaunch::select(TermPlatform::current(), cmd) {
                BashLaunch::Login => {
                    let user_env = cmd.get_env("ENV").map(OsStr::to_os_string);
                    let login = BashLogin { script, user_env };
                    login.apply(cmd, None);
                    // `--posix` and `--login` are *arguments*, so the builder
                    // must carry the resolved shell as `args[0]`; use
                    // `replace_default_prog` (not `arg`) for that.
                    if let Err(e) = cmd.replace_default_prog([shell_program, "--posix", "--login"])
                    {
                        error!("failed to set bash shell-integration argv: {e}");
                    }
                    ShellInjection::Bash(BashInjection::Login(login))
                }
                BashLaunch::NonLogin => {
                    BashInjection::NonLogin.apply(cmd, None);
                    if cmd.is_default_prog() {
                        if let Err(e) = cmd.replace_default_prog([
                            OsStr::new(shell_program),
                            OsStr::new("--rcfile"),
                            script.as_os_str(),
                        ]) {
                            error!("failed to set bash shell-integration argv: {e}");
                        }
                    } else if let Err(e) = cmd.args([OsStr::new("--rcfile"), script.as_os_str()]) {
                        error!("failed to append --rcfile to bash argv: {e}");
                    }
                    ShellInjection::Bash(BashInjection::NonLogin)
                }
            }
        }
        Shell::Zsh => {
            // The user's `ZDOTDIR` travels in a sentinel; the `.zshenv` we
            // ship restores it before sourcing the user's real `.zshenv`.
            // The sentinel is set only when there is a value (an empty one
            // counts); when there is none it is removed, which tells the
            // script to `unset ZDOTDIR` rather than restore an empty value.
            let injection = ZshInjection {
                zsh_dir: resources.join("zsh"),
                user_zdotdir: cmd.get_env("ZDOTDIR").map(OsStr::to_os_string),
            };
            injection.apply(cmd, None);
            ShellInjection::Zsh(injection)
        }
        Shell::Fish => {
            // Our resources directory goes first in `XDG_DATA_DIRS` so fish
            // finds our `fish/vendor_conf.d/freminal.fish` before the others.
            // The user's value travels in a sentinel so the script can put it
            // back.
            let injection = FishInjection {
                resources: resources.to_path_buf(),
                user_xdg_data_dirs: cmd.get_env("XDG_DATA_DIRS").map(OsStr::to_os_string),
            };
            injection.apply(cmd, None);
            ShellInjection::Fish(injection)
        }
    }
}

/// Env var holding the user's own `ZDOTDIR` while `ZDOTDIR` is freminal's.
const ZSH_SAVED_ZDOTDIR: &str = "__FREMINAL_ZSH_ZDOTDIR";
/// Env var carrying freminal's entry in `XDG_DATA_DIRS`, so the fish script can
/// recognise it.
const FISH_DATA_DIR: &str = "__FREMINAL_FISH_DATA_DIR";
/// Env var holding the user's own `XDG_DATA_DIRS` while it is freminal's.
const FISH_SAVED_XDG_DATA_DIRS: &str = "__FREMINAL_FISH_XDG_DATA_DIRS";
/// The XDG Base Directory default for `XDG_DATA_DIRS`, and the directories fish
/// uses when the variable is unset or empty (fish's `config.fish`).
const FISH_DEFAULT_XDG_DATA_DIRS: &str = "/usr/local/share:/usr/share";

/// What a shell integration injection set up, so it can be re-asserted after
/// the per-pane environment (which may name the same variables) is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ShellInjection {
    Bash(BashInjection),
    Zsh(ZshInjection),
    Fish(FishInjection),
}

impl ShellInjection {
    /// Re-establish the injected environment over the pane's own `env`.
    fn apply(&self, cmd: &mut CommandBuilder, pane_env: Option<&HashMap<String, String>>) {
        match self {
            Self::Bash(injection) => injection.apply(cmd, pane_env),
            Self::Zsh(injection) => injection.apply(cmd, pane_env),
            Self::Fish(injection) => injection.apply(cmd, pane_env),
        }
    }
}

/// Every sentinel variable the integration scripts read.
const SENTINELS: [&str; 6] = [
    BASH_SAVED_ENV,
    BASH_RESTORE_ENV,
    BASH_INHERITED_OPTS,
    ZSH_SAVED_ZDOTDIR,
    FISH_DATA_DIR,
    FISH_SAVED_XDG_DATA_DIRS,
];

/// Remove every shell-integration sentinel from `cmd`.
///
/// An earlier freminal shell whose script never ran (a global zshenv that
/// exported `ZDOTDIR`, say) can leave the sentinels exported.  A spawn that does
/// not inject must not pass them on, and an injecting one sets only its own.
fn remove_inherited_sentinels(cmd: &mut CommandBuilder) {
    for sentinel in SENTINELS {
        cmd.env_remove(sentinel);
    }
}

/// Apply the pane's `env` to `cmd`, then settle the sentinels.
///
/// A pane `env` naming `ENV`, `ZDOTDIR`, `XDG_DATA_DIRS` or a sentinel must not
/// replace the integration: the sentinels the pane (or the environment) set are
/// removed, and the injection, when there is one, re-asserts its own over the
/// pane's values, which become the user's.  A spawn without injection ends with
/// no sentinel at all.
fn apply_pane_env(
    cmd: &mut CommandBuilder,
    pane_env: Option<&HashMap<String, String>>,
    injection: Option<&ShellInjection>,
) {
    if let Some(env) = pane_env {
        apply_extra_env(cmd, env);
    }
    remove_inherited_sentinels(cmd);
    if let Some(injection) = injection {
        injection.apply(cmd, pane_env);
    }
}

/// Whether the pane's `env` names `key` on `platform`: an exact match, or on
/// Windows, where environment variable names are case-insensitive, any letter case.
fn pane_env_names(
    platform: TermPlatform,
    pane_env: Option<&HashMap<String, String>>,
    key: &str,
) -> bool {
    pane_env.is_some_and(|env| {
        env.keys().any(|name| match platform {
            TermPlatform::Windows => name.eq_ignore_ascii_case(key),
            TermPlatform::Other => name == key,
        })
    })
}

/// The value `key` has for the child: what the builder holds when the pane's
/// `env` names the key (the pane env was applied to it, which on Windows folds
/// letter case), otherwise `saved`, the builder's value before injection.  An
/// empty value counts as set.
fn effective_env_value(
    cmd: &CommandBuilder,
    key: &str,
    saved: Option<&OsString>,
    pane_env: Option<&HashMap<String, String>>,
) -> Option<OsString> {
    if pane_env_names(TermPlatform::current(), pane_env, key) {
        cmd.get_env(key).map(OsStr::to_os_string)
    } else {
        saved.cloned()
    }
}

/// What a zsh injection set up.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ZshInjection {
    /// The directory holding freminal's `.zshenv`.
    zsh_dir: PathBuf,
    /// The user's `ZDOTDIR` before injection, if any (an empty value counts).
    user_zdotdir: Option<OsString>,
}

impl ZshInjection {
    /// Make `ZDOTDIR` freminal's directory and the sentinel the effective user
    /// `ZDOTDIR`: the pane's own value when it sets one, otherwise the value the
    /// builder had before injection.  The sentinel is removed when there is none.
    fn apply(&self, cmd: &mut CommandBuilder, pane_env: Option<&HashMap<String, String>>) {
        match effective_env_value(cmd, "ZDOTDIR", self.user_zdotdir.as_ref(), pane_env) {
            Some(value) => cmd.env(ZSH_SAVED_ZDOTDIR, value),
            None => cmd.env_remove(ZSH_SAVED_ZDOTDIR),
        }
        cmd.env("ZDOTDIR", &self.zsh_dir);
    }
}

/// What a fish injection set up.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FishInjection {
    /// The resources directory fish must find first.
    resources: PathBuf,
    /// The user's `XDG_DATA_DIRS` before injection, if any (an empty value counts).
    user_xdg_data_dirs: Option<OsString>,
}

impl FishInjection {
    /// Make `XDG_DATA_DIRS` freminal's directory followed by the effective user
    /// value (the pane's own when it sets one, otherwise the builder's), or by
    /// the XDG default when that is unset or empty.  The sentinels carry
    /// freminal's entry and the effective user value (removed when there is
    /// none).  The separator is `:` on every platform, as in the XDG spec.
    fn apply(&self, cmd: &mut CommandBuilder, pane_env: Option<&HashMap<String, String>>) {
        let effective = effective_env_value(
            cmd,
            "XDG_DATA_DIRS",
            self.user_xdg_data_dirs.as_ref(),
            pane_env,
        );
        let mut combined = OsString::from(self.resources.as_os_str());
        combined.push(":");
        match effective.as_deref().filter(|value| !value.is_empty()) {
            Some(value) => combined.push(value),
            None => combined.push(FISH_DEFAULT_XDG_DATA_DIRS),
        }
        cmd.env(FISH_DATA_DIR, &self.resources);
        match effective {
            Some(value) => cmd.env(FISH_SAVED_XDG_DATA_DIRS, value),
            None => cmd.env_remove(FISH_SAVED_XDG_DATA_DIRS),
        }
        cmd.env("XDG_DATA_DIRS", combined);
    }
}

/// Env var holding the user's own `ENV` while the integration script is `ENV`.
const BASH_SAVED_ENV: &str = "__FREMINAL_BASH_ENV";
/// Env var telling the integration script to restore `ENV` from [`BASH_SAVED_ENV`].
const BASH_RESTORE_ENV: &str = "__FREMINAL_BASH_RESTORE_ENV";
/// Env var carrying the `BASHOPTS` the login shell would have started with, for
/// the integration script to re-apply after POSIX-mode startup.
const BASH_INHERITED_OPTS: &str = "__FREMINAL_BASH_OPTS";

/// Which kind of bash the integration starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BashLaunch {
    /// A login shell started in POSIX mode so that it reads `$ENV`.
    Login,
    /// A non-login shell that reads the integration script as its rcfile.
    NonLogin,
}

impl BashLaunch {
    /// Login exactly when the spawn without integration would be a login
    /// shell: the Unix default program.  An explicit shell is non-login, and
    /// so is every bash on Windows, where the default program is `cmd.exe` and a
    /// bash can only be one the user named.
    const fn select(platform: TermPlatform, cmd: &CommandBuilder) -> Self {
        match platform {
            TermPlatform::Other if cmd.is_default_prog() => Self::Login,
            TermPlatform::Other | TermPlatform::Windows => Self::NonLogin,
        }
    }
}

/// What a bash injection set up, so it can be re-asserted after the per-pane
/// environment (which may name `ENV` or the sentinels) is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
enum BashInjection {
    /// A login launch: `ENV` is the script and the sentinels carry the user's.
    Login(BashLogin),
    /// A non-login launch: the sentinels must stay absent, or the script would
    /// run its login-only steps.
    NonLogin,
}

impl BashInjection {
    /// Re-establish the injected environment over the pane's own `env`.
    fn apply(&self, cmd: &mut CommandBuilder, pane_env: Option<&HashMap<String, String>>) {
        match self {
            Self::Login(login) => login.apply(cmd, pane_env),
            Self::NonLogin => {
                cmd.env_remove(BASH_SAVED_ENV);
                cmd.env_remove(BASH_RESTORE_ENV);
                cmd.env_remove(BASH_INHERITED_OPTS);
            }
        }
    }
}

/// What a login-kind bash injection set up.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BashLogin {
    script: PathBuf,
    /// The user's `ENV` before injection, if any (an empty value counts).
    user_env: Option<OsString>,
}

impl BashLogin {
    /// Make `ENV` the script and the sentinels reflect the effective user
    /// `ENV`: the pane's own value when it sets one, otherwise the value the
    /// builder had before injection.
    fn apply(&self, cmd: &mut CommandBuilder, pane_env: Option<&HashMap<String, String>>) {
        let effective = effective_env_value(cmd, "ENV", self.user_env.as_ref(), pane_env);
        match effective {
            Some(value) => cmd.env(BASH_SAVED_ENV, value),
            None => cmd.env_remove(BASH_SAVED_ENV),
        }
        cmd.env(BASH_RESTORE_ENV, "1");
        cmd.env("ENV", escape_env_path(&self.script));
        // Starting in POSIX mode makes bash read `BASHOPTS` before the POSIX
        // defaults are applied and read it back as live state afterwards, so the
        // script cannot tell the user's options from those defaults.  The value
        // the child will get (the pane's, after the pane env) travels alongside.
        let inherited = cmd.get_env("BASHOPTS").map(OsStr::to_os_string);
        match inherited {
            Some(value) => cmd.env(BASH_INHERITED_OPTS, value),
            None => cmd.env_remove(BASH_INHERITED_OPTS),
        }
    }
}

/// `path` as the value of `ENV` that makes bash open `path`.
///
/// An interactive bash in POSIX mode expands `$ENV` (parameter, command and
/// arithmetic expansion, as inside double quotes) before it opens the file, so
/// a path holding `$`, a backtick or a backslash would name another file.  Each
/// of the three gets a backslash.  A double quote needs none: the expansion does
/// not parse quotes.  The saved user `ENV` is not passed through this; the
/// script puts it back verbatim.
///
/// Only the ASCII bytes are touched, so a path that is not valid UTF-8 keeps
/// its bytes.  The login launch exists only on Unix; elsewhere the path is
/// converted lossily because it is never used.
#[cfg(unix)]
fn escape_env_path(path: &Path) -> OsString {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let bytes = path.as_os_str().as_bytes();
    let mut escaped = Vec::with_capacity(bytes.len());
    for &byte in bytes {
        if matches!(byte, b'\\' | b'$' | b'`') {
            escaped.push(b'\\');
        }
        escaped.push(byte);
    }
    OsString::from_vec(escaped)
}

/// See the Unix version; the login launch is never used off Unix.
#[cfg(not(unix))]
fn escape_env_path(path: &Path) -> OsString {
    let mut escaped = String::new();
    for ch in path.to_string_lossy().chars() {
        if matches!(ch, '\\' | '$' | '`') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    OsString::from(escaped)
}

/// Set or clear [`SHELL_FEATURES_ENV`](super::shell_features::SHELL_FEATURES_ENV) for a spawn.
///
/// `injected` is the shell whose integration scripts this spawn injected, or
/// `None` when none were (`term_program` is `Omit`, unknown shell, positional
/// command).  Only an injected spawn can turn a feature on, because only the
/// injected scripts read the variable; every other spawn gets `Unchanged`, which
/// removes an inherited value.
fn apply_spawn_shell_features(
    cmd: &mut CommandBuilder,
    injected: Option<Shell>,
    requested: SudoTerminfo,
) {
    let sudo = injected.map_or(SudoTerminfo::Unchanged, |_| requested);
    apply_shell_features_env(cmd, sudo);
}

/// Spawn the child process on a new PTY and run the PTY thread event loop.
///
/// Integrates the PTY reader, GUI input channel, and window-command dispatch
/// until the child exits or the input channel is closed.
///
/// # Errors
///
/// Returns a [`PtyInitError`] if the initial PTY size cannot be represented as
/// [`portable_pty::PtySize`], if the shell or command cannot be started
/// ([`PtyInitError::StartProgram`]), if `portable_pty` fails to open the PTY or spawn
/// the child, if the embedded terminfo tarball cannot be extracted, or if any
/// I/O error occurs during PTY setup.
// Inherently large: the PTY thread event loop integrating the PTY reader, input channel, and
// window-command dispatch. Splitting would produce artificial sub-functions with no clear
// independent responsibility.
#[allow(clippy::too_many_lines)]
pub fn run_terminal(
    write_rx: Receiver<PtyWrite>,
    replies: ReplyQueue,
    send_tx: Sender<PtyRead>,
    spawn_cfg: PtySpawnConfig<'_>,
    termcaps: Option<&Path>,
    initial_size: &FreminalTerminalSize,
    pane_id: u32,
) -> Result<RunTerminalResult, PtyInitError> {
    let PtySpawnConfig {
        command,
        shell,
        cwd,
        extra_env,
        term_program,
        sudo_terminfo,
        term,
    } = spawn_cfg;
    let pty_system = NativePtySystem::default();

    let pair = pty_system
        .openpty(
            pty_size_from_terminal_size(initial_size)
                .unwrap_or_else(|_| default_grid_pty_size(initial_size)),
        )
        .map_err(|e| {
            error!("Failed to open pty: {e}");
            PtyInitError::Spawn(e.to_string())
        })?;

    // Remember whether we're spawning a bare shell (no positional command).
    // Shell-integration env injection is only valid in that case — running an
    // explicit program (e.g. `freminal -- htop`) must not have its env mutated.
    let spawning_shell = command.is_none();
    let mut cmd = if let Some((prog, args)) = command {
        let mut c = CommandBuilder::new(prog);
        c.args(args)
            .map_err(|e| PtyInitError::Spawn(e.to_string()))?;
        c
    } else {
        shell
            .as_deref()
            .map_or_else(CommandBuilder::new_default_prog, CommandBuilder::new)
    };
    let program_kind = if spawning_shell {
        SpawnedProgramKind::Shell
    } else {
        SpawnedProgramKind::Command
    };

    // TERMINFO is searched before `~/.terminfo` and is not exclusive: ncurses
    // falls through to the remaining locations when the entry is not in it (see
    // `apply_terminfo_env`), so our tarball holding only `freminal` /
    // `xterm-freminal` does not hide a configured `TERM` such as `xterm-256color`.
    if let Some(termcaps) = termcaps {
        apply_terminfo_env(&mut cmd, termcaps);
    }
    // TERM Strategy: children get `TERM=xterm-freminal` by default.  The
    // entry is accurate (it is checked against XTGETTCAP and the parser/handler
    // by tests) and the `xterm-` prefix keeps programs that match `xterm*`
    // working, as `xterm-kitty` and `xterm-ghostty` do.  The bundled entry is
    // extracted per PTY and named by `TERMINFO` above, so it resolves even where
    // nothing is installed.  The value is configurable with `[shell] term`, and a
    // `TERM` in the pane's `env` wins over it.  On Windows the default stays
    // `xterm-256color`: there is no terminfo distribution path and MSYS2/Cygwin
    // programs read their own databases.  Inside a macOS `.app` the entry ships
    // in `Contents/Resources/terminfo` and is used instead of the per-pane copy.
    //
    // `term` is the already-resolved single value (`TermName::resolve`); it is also
    // what XTGETTCAP `TN` and the FREC metadata report.  The per-pane `extra_env`
    // loop below skips `TERM` so it cannot override this value with a different one.
    apply_term_env(&mut cmd, term);
    cmd.env("COLORTERM", "truecolor");

    // Shell integration: announce ourselves to scripts via TERM_PROGRAM.
    // Applied BEFORE `extra_env` so layout/user env wins on conflict.
    // Gated on `[shell_integration] set_term_program`.
    if term_program == TermProgramEnv::Advertise {
        for (key, value) in term_program_env_pairs() {
            cmd.env(key, value);
        }
    }
    // Start from a clean slate: sentinels inherited from an earlier freminal
    // shell must not reach this spawn.
    remove_inherited_sentinels(&mut cmd);
    // Spawn-time shell-integration env injection.
    //
    // When we're spawning a bare interactive shell (no positional command)
    // and `term_program` is `Advertise`, detect the shell flavour and inject
    // the env that makes our shipped integration scripts auto-load.  The
    // scripts emit OSC 133 markers tagged `aid=freminal-<pid>` so the
    // command-block tracker can recognise them.
    //
    // Falls back silently when the resources directory can't be resolved
    // (e.g. unusual platforms or stripped installs).
    //
    // `inject_shell_integration_env` mutates `cmd` directly.  For bash it
    // starts the same kind of shell as without integration: a login shell
    // (`[shell, "--posix", "--login"]` with `ENV` set to the script) for the
    // Unix default program, otherwise a non-login shell with `--rcfile`.  The
    // argv is built from the resolved shell rather than by appending a bare
    // flag, which would make `portable_pty` spawn a program literally named
    // after the flag (see the function's docs).  A bash injection is returned
    // so it can be re-asserted after the per-pane env is applied.  zsh and fish
    // return theirs for the same reason.
    let (injected_shell, shell_injection) = if let Some((shell, prog)) = plan_shell_integration(
        &cmd,
        program_kind,
        term_program,
        shell.as_deref(),
        extra_env,
    ) && let Some(resources) =
        freminal_common::config::shell_integration_dir()
    {
        (
            Some(shell),
            Some(inject_shell_integration_env(
                &mut cmd,
                shell,
                resources.path(),
                &prog,
            )),
        )
    } else {
        (None, None)
    };
    // Tell the injected scripts which optional features are on.
    // Runs on every spawn so an inherited list is always dropped unless this
    // spawn turns the feature on.
    apply_spawn_shell_features(&mut cmd, injected_shell, sudo_terminfo);
    cmd.env("__CFBundleIdentifier", "io.github.fredclausen.freminal");

    // NOTE: Some programs (e.g. ohmyposh, zsh) require LANG to be set.  On
    // many Linux installs LANG is unset by default, so we synthesise it here.
    //
    // If the detected locale already contains a codeset separator (`.`), we
    // use it verbatim — the system already knows its codeset.  Otherwise we
    // apply POSIX `_` normalisation only to the language/region portion and
    // append `.UTF-8`.
    //
    // NOTE: This assumes the system's native codeset is UTF-8 when none is
    // declared.  Non-UTF-8 locales (e.g. EUC-JP) that rely on LANG being
    // absent are an edge case that freminal does not handle today — the
    // correct fix would require a `locale(1)` query, which adds platform
    // complexity.  Filed for future improvement.

    if cmd.get_env("LANG").is_none() || cmd.get_env("LANG") == Some(std::ffi::OsStr::new("")) {
        let raw = get_locale().unwrap_or_else(|| String::from("en_US"));
        let locale = normalize_locale(&raw);
        info!("No LANG detected in the environment. Detected locale: {locale}. Setting LANG");

        cmd.env("LANG", locale);
    }

    // Remove parent-terminal environment variables so the child shell does
    // not inherit stale references to the parent terminal emulator.
    cmd.env_remove("WEZTERM_CONFIG_DIR");
    cmd.env_remove("WEZTERM_CONFIG_FILE");
    cmd.env_remove("WEZTERM_EXECUTABLE");
    cmd.env_remove("WEZTERM_EXECUTABLE_DIR");
    cmd.env_remove("WEZTERM_PANE");
    cmd.env_remove("WEZTERM_UNIX_SOCKET");

    // Nix devshell / sandbox hygiene: when Freminal is launched from a
    // shell that has `direnv` + Nix devshell active, several variables
    // may point to non-existent sandbox paths (e.g. TMPDIR=/build).
    // Removing them lets the child shell fall back to system defaults.
    //
    // On Windows, TEMP and TMP are essential system variables that must
    // not be removed — many programs (and the OS itself) rely on them.
    // TMPDIR and TEMPDIR are Unix conventions that don't exist on Windows.
    if cfg!(not(target_os = "windows")) {
        cmd.env_remove("TMPDIR");
        cmd.env_remove("TEMP");
        cmd.env_remove("TMP");
        cmd.env_remove("TEMPDIR");
    }
    cmd.env_remove("NIX_BUILD_TOP");
    cmd.env_remove("IN_NIX_SHELL");

    if let Some(dir) = cwd {
        cmd.cwd(dir);
    }

    // Apply per-pane extra environment variables from the layout.
    // These are applied last so they can override any default env vars set above.
    apply_pane_env(&mut cmd, extra_env, shell_injection.as_ref());

    // Captured before `spawn_command` consumes `cmd`, so a failure can be
    // explained without ever printing the environment.
    let program = if cmd.is_default_prog() {
        OsString::from(cmd.get_shell())
    } else {
        cmd.get_argv().first().cloned().unwrap_or_default()
    };
    let probe = ProbeContext {
        program,
        cwd: spawn_working_dir(&cmd),
        path_var: cmd.get_env("PATH").map(OsStr::to_os_string),
    };
    let mut child = pair.slave.spawn_command(cmd).map_err(|e| {
        let failure = from_spawn_error(program_kind, e.chain(), &probe);
        debug!("{failure}");
        PtyInitError::StartProgram(failure)
    })?;
    let child_pid = child.process_id();

    // Release any handles owned by the slave: we don't need it now
    // that we've spawned the child.
    drop(pair.slave);

    // What the reader, writer and child-watcher threads share to end the
    // child when the pane closes (see `pane_teardown`).
    let teardown = Arc::new(ChildTeardown::default());

    // Spawn a child-watcher thread.  On Unix the PTY reader thread
    // usually detects child exit via `read() == 0`, but on Windows the
    // ConPTY keeps the read pipe open after the child exits so the
    // reader blocks indefinitely.  This watcher provides a reliable
    // cross-platform "child exited" signal.
    let (child_exit_tx, child_exit_rx) = crossbeam_channel::bounded::<ChildExitStatus>(1);
    let teardown_watcher = Arc::clone(&teardown);
    std::thread::Builder::new()
        .name(format!("freminal-child-watcher-{pane_id}"))
        .spawn(move || {
            // Blocks until the child exits; the reap and its record happen
            // under the teardown lock, so the writer thread never signals a
            // pid this thread has already released (see `pane_teardown`).
            let (waited, hangup) =
                teardown_watcher.wait_and_reap(child_pid, || child.wait(), || {});
            let exit = match waited {
                Ok(status) => {
                    let exit = ChildExitStatus::from_exit_status(&status);
                    log_child_exit(exit, hangup);
                    exit
                }
                Err(e) => {
                    error!("Failed to wait on child process: {e}");
                    ChildExitStatus::Unknown
                }
            };
            let _ = child_exit_tx.send(exit);
        })
        .map_err(|e| PtyInitError::Spawn(format!("spawn child-watcher thread: {e}")))?;

    // Read the output in another thread.
    // This is important because it is easy to encounter a situation
    // where read/write buffers fill and block either your process
    // or the spawned process.
    //
    // We obtain a termios-capable reader clone (`try_clone_reader_termios`)
    // so the reader thread can check the slave's echo/canonical flags right
    // after each read burst — see the `echo_off` handling below. This clone
    // is an independent fd referring to the same pty, so `get_termios()` on
    // it reports the same flags the master would.
    let reader = pair
        .master
        .try_clone_reader_termios()
        .map_err(|e| PtyInitError::Spawn(e.to_string()))?;

    // How the writer thread wakes the reader when the pane closes, so the
    // reader lets go of its copy of the master (see `reader_wake`).
    #[cfg(unix)]
    let (wake, stop) = reader_wake()?;

    // Shared atomic flag updated by the reader thread after each read burst.
    // The PTY consumer thread reads this via `FreminalPtyInputOutput::is_echo_off()`
    // when building snapshots. Using `Arc<AtomicBool>` avoids any lock on the hot
    // snapshot path while keeping ownership safely shared between threads.
    //
    // The check is event-driven: it runs only after `read()` returns real
    // output, so an idle pane (whose `read()` is parked) costs zero CPU. A
    // password prompt always produces output ("Password:"), which unblocks the
    // read and triggers the check — including for background panes, so the
    // tab-bar lock indicator stays correct without any standing poll.
    let echo_off = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg(unix)]
    let echo_off_reader = std::sync::Arc::clone(&echo_off);

    // Shared shutdown flag. The PTY consumer thread (which owns the
    // `PtyRead` receiver) sets this to `true` immediately before it exits
    // because the GUI dropped its input channel — i.e. the pane/tab/window
    // is being torn down while the child shell is still alive. When the
    // reader's `send_tx.send()` then fails (the receiver is gone), this flag
    // tells the reader the disconnect is an expected teardown rather than an
    // anomaly, so it can exit quietly instead of logging an error.
    let reader_shutdown = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reader_shutdown_thread = std::sync::Arc::clone(&reader_shutdown);
    let teardown_reader = Arc::clone(&teardown);

    std::thread::Builder::new()
        .name(format!("freminal-pty-read-{pane_id}"))
        .spawn(move || {
            let buf = &mut [0u8; 4096];
            let mut delivery = ReaderDelivery::Forwarding;
            // One owner for the reader and its wake half: however this thread
            // ends, the reader's descriptor is released before the wake half,
            // so it is gone by the time the writer thread's `stop` returns.
            #[cfg(not(unix))]
            let mut reader = reader;
            #[cfg(unix)]
            let mut owner = ReaderOwner::new(reader, wake);
            #[cfg(unix)]
            let (reader, wake) = owner.parts();
            #[cfg(unix)]
            let mut wait = initial_reader_wait(wake, &**reader);
            #[cfg(not(unix))]
            let wait = ReaderWait::Blocking;

            // Consume the output from the child.
            //
            // When the PTY is closed (amount_read == 0, i.e. the shell exited),
            // we simply `return` instead of calling `process::exit()`.  Returning
            // drops `send_tx`, which closes the `pty_read_rx` channel in the PTY
            // consumer thread — that thread then signals the GUI to close cleanly.
            //
            // Calling `process::exit()` from a worker thread is dangerous: it
            // runs C exit handlers (`__eglFini`, etc.) while the GUI main thread
            // may be mid-`eglSwapBuffers`, causing heap corruption → SIGSEGV.
            loop {
                // On Unix the reader waits for output or for its pane to
                // close. On the close the thread ends and `owner` lets go of
                // its copy of the master before its wake half, so the writer
                // thread's drop of the master is the last close and hangs the
                // line up. The output did not end, so the teardown is not told
                // it did.
                #[cfg(unix)]
                if await_output(wake, &**reader, &mut wait) == ReaderStep::Stop {
                    debug!("PTY reader woken by its pane's close; reader thread exiting");
                    return;
                }
                let Ok(amount_read) = reader.read(buf) else {
                    // A read error ends the output just as end of file does.
                    teardown_reader.output_ended();
                    return;
                };
                if amount_read == 0 {
                    info!("PTY closed (read returned 0 bytes); reader thread exiting");
                    teardown_reader.output_ended();
                    return;
                }
                if delivery == ReaderDelivery::Draining {
                    if wait == ReaderWait::Blocking && teardown_reader.child_reaped() {
                        return;
                    }
                    continue;
                }

                // Event-driven echo-off (password-prompt) detection.
                //
                // Runs once per read burst, *before* the burst is announced on
                // the channel below. The consumer, and the GUI frame it wakes,
                // therefore never observes new bytes alongside the previous
                // echo state: the channel send/recv is a happens-before edge
                // for this store, so a `Relaxed` store and load are sufficient.
                // It runs on the reader thread that already
                // owns the termios-capable reader clone. Password prompts
                // (sudo, ssh, getpass) disable `ECHO` but keep `ICANON`
                // (canonical/line-buffered mode). Shell line editors (zsh ZLE,
                // bash readline) also disable `ECHO` but additionally disable
                // `ICANON` (raw/char-at-a-time), so checking `!ECHO && ICANON`
                // filters out normal interactive editing and only triggers for
                // genuine password prompts.
                //
                // On Windows (ConPTY) there is no termios API, so the atomic
                // stays at its default `false`.
                #[cfg(unix)]
                {
                    use nix::sys::termios::LocalFlags;
                    let is_off = reader.get_termios().is_some_and(|t| {
                        !t.local_flags.contains(LocalFlags::ECHO)
                            && t.local_flags.contains(LocalFlags::ICANON)
                    });
                    let old = echo_off_reader.swap(is_off, std::sync::atomic::Ordering::Relaxed);
                    if old != is_off {
                        debug!("echo_off changed: {old} -> {is_off}");
                    }
                }

                let data = buf[..amount_read].to_vec();

                // `send` waits when the channel is full, which is how a held
                // pane stalls the program: this thread stops reading, the
                // kernel buffer fills and the program blocks in `write`. The
                // pane's close wake cannot reach a thread parked here; the
                // consumer dropping the receiver does, and fails the send.
                if let Err(e) = send_tx.send(PtyRead {
                    buf: data,
                    read_amount: amount_read,
                }) {
                    let signalled =
                        reader_shutdown_thread.load(std::sync::atomic::Ordering::Acquire);
                    match classify_reader_send_failure(signalled) {
                        ReaderSendFailure::ExpectedShutdown => {
                            // The pane closed. Keep reading, and discarding,
                            // until the reader is woken: a job still writing
                            // to the terminal must not block, and the wake
                            // is the pane's close. A reader that cannot be
                            // woken keeps discarding until the child is
                            // reaped instead: a child blocked writing to a
                            // full terminal, or (on macOS) a session leader
                            // whose exit waits for its output to be read,
                            // could otherwise not exit before the hang-up's
                            // grace period ran out.
                            if wait == ReaderWait::Blocking && teardown_reader.child_reaped() {
                                debug!(
                                    "PTY read channel closed during shutdown; reader thread exiting"
                                );
                                return;
                            }
                            debug!("PTY read channel closed during shutdown; discarding output");
                            delivery = ReaderDelivery::Draining;
                        }
                        ReaderSendFailure::Anomalous => {
                            error!("Failed to send data to terminal: {e}");
                            return;
                        }
                    }
                }
            }
        })
        .map_err(|e| PtyInitError::Spawn(format!("spawn pty-read thread: {e}")))?;

    {
        std::thread::Builder::new()
            .name(format!("freminal-pty-write-{pane_id}"))
            .spawn(move || {
                let mut writer = match pair.master.take_writer() {
                    Ok(writer) => writer,
                    Err(e) => {
                        error!("Failed to take writer: {e}");
                        // Nothing can be written, but resizes still apply and
                        // the child must still be ended when the pane closes.
                        // On Windows the thread returns at once, as it always
                        // has: dropping the master ends the child there.
                        #[cfg(unix)]
                        {
                            let mut discard: Box<dyn std::io::Write + Send> =
                                Box::new(std::io::sink());
                            let mut failures = WriteFailures::default();
                            run_writer_loop(&write_rx, &replies, |msg| {
                                process_pty_write(&mut discard, &*pair.master, msg, &mut failures);
                            });
                            end_child_on_close(&teardown, pair.master, stop, child_pid);
                        }
                        return;
                    }
                };

                // The writer thread parks with zero CPU when no keystrokes,
                // replies or resize events are pending. Echo-off detection
                // no longer lives here (it moved to the reader thread, driven by
                // PTY output), so there is no standing timer — this is what lets
                // an idle pane reach a true 0% CPU floor. Resize (`PtyWrite::Resize`)
                // stays on this thread because it owns `pair.master`, keeping
                // resize latency unaffected.
                // A held pane (its child has ended) logs one error-level line
                // at the first terminal-generated write after that (an in-band
                // resize report, a colour-scheme report): expected, and every
                // later failed write in the run goes to debug.
                let mut failures = WriteFailures::default();
                run_writer_loop(&write_rx, &replies, |msg| {
                    process_pty_write(&mut writer, &*pair.master, msg, &mut failures);
                });
                // Every write sender is gone: the pane closed.  Dropping the
                // writer writes nothing into the terminal, so a line the user
                // was still typing is never completed and run.
                drop(writer);
                #[cfg(unix)]
                end_child_on_close(&teardown, pair.master, stop, child_pid);
                #[cfg(not(unix))]
                end_child_on_close(&teardown, pair.master, child_pid);
            })
            .map_err(|e| PtyInitError::Spawn(format!("spawn pty-write thread: {e}")))?;
    }

    Ok(RunTerminalResult {
        child_exit_rx,
        echo_off,
        child_pid,
        reader_shutdown,
    })
}

impl FreminalPtyInputOutput {
    /// Create a new `FreminalPtyInputOutput` instance.
    ///
    /// # Errors
    /// Will return an error if the terminal cannot be created.
    pub fn new(
        write_rx: Receiver<PtyWrite>,
        replies: ReplyQueue,
        send_tx: Sender<PtyRead>,
        spawn_cfg: PtySpawnConfig<'_>,
        initial_size: &FreminalTerminalSize,
        pane_id: u32,
    ) -> Result<Self, PtyInitError> {
        // Skip extraction entirely on Windows: there is no terminfo database there,
        // so nothing would read the extracted tree.  Inside a macOS `.app` the
        // bundled tree is used and nothing is extracted.
        let platform = TerminfoPlatform::current();
        let bundle_dir = if platform == TerminfoPlatform::MacOs {
            running_bundle_terminfo_dir()
        } else {
            None
        };
        let source = terminfo_source(platform, bundle_dir);
        let termcaps = if source == TerminfoSource::PerPaneExtraction {
            Some(extract_terminfo().map_err(|e| {
                error!("Failed to extract terminfo: {e}");
                PtyInitError::ExtractTerminfo(e.to_string())
            })?)
        } else {
            None
        };
        let terminfo_dir = match &source {
            TerminfoSource::Unused => None,
            TerminfoSource::Bundle(dir) => Some(dir.as_path()),
            TerminfoSource::PerPaneExtraction => termcaps.as_ref().map(TempDir::path),
        };

        let result = run_terminal(
            write_rx,
            replies,
            send_tx,
            spawn_cfg,
            terminfo_dir,
            initial_size,
            pane_id,
        )?;
        Ok(Self {
            _termcaps: termcaps,
            child_exit_rx: result.child_exit_rx,
            echo_off: result.echo_off,
            child_pid: result.child_pid,
            reader_shutdown: result.reader_shutdown,
        })
    }

    /// Return `true` when the PTY slave currently has the `ECHO` flag disabled.
    ///
    /// This is the standard signal that a password prompt is active — the slave
    /// process (e.g. `sudo`, `ssh`) called `tcsetattr()` to turn off echoing so
    /// the typed password does not appear on screen.
    ///
    /// On Unix the reader thread checks `PtyReader::get_termios()` once per PTY
    /// read burst (event-driven; no standing timer) and updates the shared
    /// atomic; this method simply reads that atomic.
    ///
    /// Always returns `false` on Windows where `ConPTY` does not support termios.
    #[must_use]
    pub fn is_echo_off(&self) -> bool {
        self.echo_off.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Normalise a raw locale string into a `LANG`-compatible value.
///
/// POSIX locale format: `language[_territory][.codeset][@modifier]`
///
/// If `raw` already contains a codeset separator (`.`), it is returned
/// verbatim — the system already declared its codeset, so we must not
/// clobber it.  Otherwise, `.UTF-8` is inserted before any `@modifier`
/// suffix, and any `-` characters in the language/region portion are
/// replaced with `_` (POSIX convention).
///
/// Examples:
/// - `"en-US"` → `"en_US.UTF-8"`
/// - `"en_US"` → `"en_US.UTF-8"`
/// - `"en_US.UTF-8"` → `"en_US.UTF-8"` (unchanged)
/// - `"ja_JP.EUC-JP"` → `"ja_JP.EUC-JP"` (unchanged)
/// - `"en_US@euro"` → `"en_US.UTF-8@euro"`
/// - `"en-GB@euro"` → `"en_GB.UTF-8@euro"`
fn normalize_locale(raw: &str) -> String {
    if raw.contains('.') {
        // Codeset already declared — use as-is.
        raw.to_string()
    } else {
        // No codeset — normalise separators and insert `.UTF-8` before
        // any `@modifier` suffix.
        let (lang_region, modifier) = match raw.split_once('@') {
            Some((lr, m)) => (lr, Some(m)),
            None => (raw, None),
        };
        let normalised = lang_region.replace('-', "_");
        modifier.map_or_else(
            || format!("{normalised}.UTF-8"),
            |m| format!("{normalised}.UTF-8@{m}"),
        )
    }
}

#[cfg(test)]
mod write_failure_tests {
    use super::{WriteFailureReport, WriteFailures};

    /// The first failed write is an error; the rest of the run are debug, so
    /// a PTY whose child has ended does not log an error per generated write.
    #[test]
    fn only_the_first_failure_of_a_run_is_reported_loudly() {
        let mut failures = WriteFailures::default();
        assert_eq!(failures.record(), WriteFailureReport::First);
        for _ in 0..100 {
            assert_eq!(failures.record(), WriteFailureReport::Repeat);
        }
    }

    /// A write that succeeds ends the run, so a new failure is loud again.
    #[test]
    fn a_successful_write_starts_a_new_run() {
        let mut failures = WriteFailures::default();
        assert_eq!(failures.record(), WriteFailureReport::First);
        assert_eq!(failures.record(), WriteFailureReport::Repeat);
        failures.record_success();
        assert_eq!(failures.record(), WriteFailureReport::First);
    }

    #[test]
    fn the_failure_count_saturates() {
        let mut failures = WriteFailures {
            consecutive: u32::MAX,
        };
        assert_eq!(failures.record(), WriteFailureReport::Repeat);
        assert_eq!(failures.consecutive, u32::MAX);
    }
}

/// `process_pty_write` against a real PTY master and a writer that fails.
///
/// Unix only, like the other tests that open a real PTY.
#[cfg(all(test, unix))]
mod process_pty_write_tests {
    use super::{PtyWrite, WriteFailures, process_pty_write};
    use portable_pty::{MasterPty, PtySize, native_pty_system};
    use tracing::Level;

    /// A writer whose first `failures_left` writes fail, as a PTY nobody
    /// reads from does, and which succeeds afterwards.
    struct FailingWriter {
        failures_left: u32,
    }

    impl std::io::Write for FailingWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.failures_left > 0 {
                self.failures_left -= 1;
                return Err(std::io::Error::other("pty closed"));
            }
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Run `process_pty_write` for each of `writes` against a writer that
    /// fails its first `failing` writes, on a real PTY master; return the
    /// levels it logged and the failure run it left behind.
    fn write_through(failing: u32, writes: usize) -> (Vec<Level>, WriteFailures) {
        let Ok(pair) = native_pty_system().openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        }) else {
            panic!("a pty pair must open to provide a master");
        };
        let master: &dyn MasterPty = &*pair.master;
        let mut sink: Box<dyn std::io::Write + Send> = Box::new(FailingWriter {
            failures_left: failing,
        });
        let mut failures = WriteFailures::default();

        let events = crate::log_capture::capture(|| {
            for _ in 0..writes {
                process_pty_write(
                    &mut sink,
                    master,
                    &PtyWrite::Write(b"report".to_vec()),
                    &mut failures,
                );
            }
        });
        (
            events.into_iter().map(|(level, _)| level).collect(),
            failures,
        )
    }

    /// `process_pty_write` itself reports a run of failed writes once at error
    /// level and the rest at debug, and a write that succeeds ends the run.
    #[test]
    fn process_pty_write_logs_the_first_failure_loudly_and_the_rest_quietly() {
        let (levels, failures) = write_through(3, 3);
        assert_eq!(levels, vec![Level::ERROR, Level::DEBUG, Level::DEBUG]);
        assert_eq!(failures.consecutive, 3);
    }

    #[test]
    fn process_pty_write_starts_a_new_run_after_a_successful_write() {
        // Two failures, then a success: the run counter is back at zero.
        let (levels, failures) = write_through(2, 3);
        assert_eq!(levels, vec![Level::ERROR, Level::DEBUG]);
        assert_eq!(failures.consecutive, 0);
    }

    #[test]
    fn process_pty_write_logs_nothing_for_writes_that_succeed() {
        let (levels, failures) = write_through(0, 5);
        assert!(levels.is_empty(), "{levels:?}");
        assert_eq!(failures.consecutive, 0);
    }
}

#[cfg(test)]
mod bundle_terminfo_tests {
    use super::*;

    #[test]
    fn exe_inside_an_app_bundle_resolves_to_its_resources_terminfo() {
        let exe = Path::new("/Applications/Freminal.app/Contents/MacOS/freminal");
        assert_eq!(
            bundle_terminfo_dir(exe),
            Some(PathBuf::from(
                "/Applications/Freminal.app/Contents/Resources/terminfo"
            ))
        );
    }

    #[test]
    fn app_bundle_name_may_contain_spaces_and_dots() {
        let exe = Path::new("/Users/me/My Apps/Freminal 1.2.app/Contents/MacOS/freminal");
        assert_eq!(
            bundle_terminfo_dir(exe),
            Some(PathBuf::from(
                "/Users/me/My Apps/Freminal 1.2.app/Contents/Resources/terminfo"
            ))
        );
    }

    #[test]
    fn raw_binary_is_not_a_bundle() {
        assert_eq!(
            bundle_terminfo_dir(Path::new("/usr/local/bin/freminal")),
            None
        );
        assert_eq!(
            bundle_terminfo_dir(Path::new("/home/me/target/release/freminal")),
            None
        );
        assert_eq!(bundle_terminfo_dir(Path::new("freminal")), None);
        assert_eq!(bundle_terminfo_dir(Path::new("/")), None);
    }

    #[test]
    fn contents_macos_outside_an_app_directory_is_not_a_bundle() {
        assert_eq!(
            bundle_terminfo_dir(Path::new("/opt/freminal/Contents/MacOS/freminal")),
            None
        );
        assert_eq!(
            bundle_terminfo_dir(Path::new("/opt/Freminal.apps/Contents/MacOS/freminal")),
            None
        );
        assert_eq!(
            bundle_terminfo_dir(Path::new("/opt/.app/Contents/MacOS/freminal")),
            None
        );
    }

    #[test]
    fn app_directory_without_the_contents_macos_layout_is_not_a_bundle() {
        assert_eq!(
            bundle_terminfo_dir(Path::new("/opt/Freminal.app/freminal")),
            None
        );
        assert_eq!(
            bundle_terminfo_dir(Path::new("/opt/Freminal.app/Contents/bin/freminal")),
            None
        );
        assert_eq!(
            bundle_terminfo_dir(Path::new("/opt/Freminal.app/Other/MacOS/freminal")),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_bin_entry_resolves_through_the_canonical_path() {
        let root = freminal_common::test_temp::tempdir().expect("tempdir");
        let root_path = root.path().canonicalize().expect("canonical root");
        let macos_dir = root_path.join("Applications/Freminal.app/Contents/MacOS");
        std::fs::create_dir_all(&macos_dir).expect("create MacOS dir");
        let real_exe = macos_dir.join("freminal");
        std::fs::write(&real_exe, b"").expect("write exe");
        let bin_dir = root_path.join("bin");
        std::fs::create_dir_all(&bin_dir).expect("create bin dir");
        let link = bin_dir.join("freminal");
        std::os::unix::fs::symlink(&real_exe, &link).expect("symlink");

        // The symlink path itself has no bundle shape ...
        assert_eq!(bundle_terminfo_dir(&link), None);
        // ... but its canonical path does.
        let canonical = link.canonicalize().expect("canonicalize link");
        assert_eq!(
            bundle_terminfo_dir(&canonical),
            Some(root_path.join("Applications/Freminal.app/Contents/Resources/terminfo"))
        );
    }

    #[test]
    fn macos_with_a_bundle_dir_uses_it_and_skips_extraction() {
        let dir = PathBuf::from("/Applications/Freminal.app/Contents/Resources/terminfo");
        assert_eq!(
            terminfo_source(TerminfoPlatform::MacOs, Some(dir.clone())),
            TerminfoSource::Bundle(dir)
        );
    }

    #[test]
    fn macos_without_a_bundle_dir_extracts_per_pane() {
        assert_eq!(
            terminfo_source(TerminfoPlatform::MacOs, None),
            TerminfoSource::PerPaneExtraction
        );
    }

    #[test]
    fn other_platforms_ignore_a_bundle_dir_and_extract_per_pane() {
        let dir = PathBuf::from("/Applications/Freminal.app/Contents/Resources/terminfo");
        assert_eq!(
            terminfo_source(TerminfoPlatform::Other, Some(dir)),
            TerminfoSource::PerPaneExtraction
        );
        assert_eq!(
            terminfo_source(TerminfoPlatform::Other, None),
            TerminfoSource::PerPaneExtraction
        );
    }

    #[test]
    fn windows_sets_up_no_terminfo() {
        let dir = PathBuf::from("C:/Freminal.app/Contents/Resources/terminfo");
        assert_eq!(
            terminfo_source(TerminfoPlatform::Windows, Some(dir)),
            TerminfoSource::Unused
        );
        assert_eq!(
            terminfo_source(TerminfoPlatform::Windows, None),
            TerminfoSource::Unused
        );
    }

    const SENTINEL_DIRS: &str = "/sentinel/one:/sentinel/two";

    /// A builder whose inherited terminfo variables are exactly the given ones,
    /// independent of the process environment.
    fn cmd_inheriting(terminfo: Option<&str>, dirs: Option<&str>) -> CommandBuilder {
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.env_remove("TERMINFO");
        cmd.env_remove("TERMINFO_DIRS");
        cmd.env_remove(FREMINAL_TERMINFO_ENV);
        if let Some(terminfo) = terminfo {
            cmd.env("TERMINFO", terminfo);
        }
        if let Some(dirs) = dirs {
            cmd.env("TERMINFO_DIRS", dirs);
        }
        cmd
    }

    #[test]
    fn terminfo_env_sets_terminfo_to_the_bundle_or_pane_dir() {
        let bundle = Path::new("/Applications/Freminal.app/Contents/Resources/terminfo");
        let mut cmd = cmd_inheriting(None, None);
        apply_terminfo_env(&mut cmd, bundle);
        assert_eq!(cmd.get_env("TERMINFO"), Some(bundle.as_os_str()));

        let pane = Path::new("/run/user/1000/.tmpAbC123");
        let mut cmd = cmd_inheriting(None, None);
        apply_terminfo_env(&mut cmd, pane);
        assert_eq!(cmd.get_env("TERMINFO"), Some(pane.as_os_str()));
        assert_eq!(cmd.get_env(FREMINAL_TERMINFO_ENV), Some(pane.as_os_str()));
    }

    #[test]
    fn pure_terminfo_env_covers_every_inherited_combination() {
        let dir = Path::new("/pane");
        let user = OsStr::new("/home/u/my-terminfo");
        let dirs = OsStr::new("/opt/a:/opt/b");
        let case = |terminfo: Option<&OsStr>, dirs: Option<&OsStr>| {
            terminfo_env(dir, terminfo, None, dirs)
        };
        let expect = |terminfo_dirs: Option<&str>| TerminfoEnv {
            terminfo: PathBuf::from("/pane"),
            terminfo_dirs: terminfo_dirs.map(OsString::from),
        };

        // Neither inherited: TERMINFO_DIRS untouched.
        assert_eq!(case(None, None), expect(None));
        // Only TERMINFO_DIRS inherited: untouched.
        assert_eq!(case(None, Some(dirs)), expect(None));
        // Only TERMINFO: kept first, then the empty "system default" element.
        assert_eq!(case(Some(user), None), expect(Some("/home/u/my-terminfo:")));
        // Both: TERMINFO first, then the inherited list.
        assert_eq!(
            case(Some(user), Some(dirs)),
            expect(Some("/home/u/my-terminfo:/opt/a:/opt/b"))
        );
        // An empty TERMINFO has nothing to keep.
        assert_eq!(case(Some(OsStr::new("")), None), expect(None));
        assert_eq!(case(Some(OsStr::new("")), Some(dirs)), expect(None));
        // An empty inherited TERMINFO_DIRS reads the same as an unset one.
        assert_eq!(
            case(Some(user), Some(OsStr::new(""))),
            expect(Some("/home/u/my-terminfo:"))
        );
    }

    #[test]
    fn pure_terminfo_env_does_not_chain_a_freminal_set_terminfo() {
        let dir = Path::new("/pane");
        let parent_dir = OsStr::new("/parent-pane");
        let user = OsStr::new("/home/u/my-terminfo");
        let dirs = OsStr::new("/opt/a:/opt/b");
        let expect = |terminfo_dirs: Option<&str>| TerminfoEnv {
            terminfo: PathBuf::from("/pane"),
            terminfo_dirs: terminfo_dirs.map(OsString::from),
        };

        // Bundle (or reused) directory: the inherited TERMINFO is already this pane's.
        assert_eq!(
            terminfo_env(dir, Some(dir.as_os_str()), None, Some(dirs)),
            expect(None)
        );
        assert_eq!(
            terminfo_env(dir, Some(dir.as_os_str()), Some(dir.as_os_str()), None),
            expect(None)
        );
        // Nested freminal: TERMINFO is the parent pane's directory, named by
        // FREMINAL_TERMINFO, so it is not carried over.
        assert_eq!(
            terminfo_env(dir, Some(parent_dir), Some(parent_dir), None),
            expect(None)
        );
        assert_eq!(
            terminfo_env(dir, Some(parent_dir), Some(parent_dir), Some(dirs)),
            expect(None)
        );
        // A user's TERMINFO with no FREMINAL_TERMINFO is kept.
        assert_eq!(
            terminfo_env(dir, Some(user), None, Some(dirs)),
            expect(Some("/home/u/my-terminfo:/opt/a:/opt/b"))
        );
        // Freminal in freminal, the user exported their own TERMINFO in the parent
        // pane: it differs from the parent's FREMINAL_TERMINFO, so it is kept.
        assert_eq!(
            terminfo_env(dir, Some(user), Some(parent_dir), None),
            expect(Some("/home/u/my-terminfo:"))
        );
        // An empty FREMINAL_TERMINFO never matches a non-empty TERMINFO.
        assert_eq!(
            terminfo_env(dir, Some(user), Some(OsStr::new("")), None),
            expect(Some("/home/u/my-terminfo:"))
        );
    }

    #[test]
    fn terminfo_env_names_the_pane_dir_in_freminal_terminfo() {
        let mut cmd = cmd_inheriting(Some("/parent-pane"), None);
        cmd.env(FREMINAL_TERMINFO_ENV, "/parent-pane");
        apply_terminfo_env(&mut cmd, Path::new("/tmp/x"));
        assert_eq!(cmd.get_env("TERMINFO"), Some(OsStr::new("/tmp/x")));
        assert_eq!(
            cmd.get_env(FREMINAL_TERMINFO_ENV),
            Some(OsStr::new("/tmp/x"))
        );
        assert_eq!(cmd.get_env("TERMINFO_DIRS"), None);

        let mut cmd = cmd_inheriting(Some("/home/u/my-terminfo"), None);
        cmd.env(FREMINAL_TERMINFO_ENV, "/parent-pane");
        apply_terminfo_env(&mut cmd, Path::new("/tmp/x"));
        assert_eq!(
            cmd.get_env("TERMINFO_DIRS"),
            Some(OsStr::new("/home/u/my-terminfo:"))
        );
    }

    #[test]
    fn terminfo_env_leaves_an_inherited_terminfo_dirs_alone_without_a_user_terminfo() {
        let mut cmd = cmd_inheriting(None, Some(SENTINEL_DIRS));
        apply_terminfo_env(&mut cmd, Path::new("/tmp/x"));
        assert_eq!(
            cmd.get_env("TERMINFO_DIRS"),
            Some(OsStr::new(SENTINEL_DIRS))
        );

        let mut cmd = cmd_inheriting(None, None);
        apply_terminfo_env(&mut cmd, Path::new("/tmp/x"));
        assert_eq!(cmd.get_env("TERMINFO_DIRS"), None);
    }

    #[test]
    fn terminfo_env_keeps_a_user_terminfo_reachable_through_terminfo_dirs() {
        let mut cmd = cmd_inheriting(Some("/home/u/my-terminfo"), Some(SENTINEL_DIRS));
        apply_terminfo_env(&mut cmd, Path::new("/tmp/x"));
        assert_eq!(cmd.get_env("TERMINFO"), Some(OsStr::new("/tmp/x")));
        assert_eq!(
            cmd.get_env("TERMINFO_DIRS"),
            Some(OsStr::new(
                "/home/u/my-terminfo:/sentinel/one:/sentinel/two"
            ))
        );

        let mut cmd = cmd_inheriting(Some("/home/u/my-terminfo"), None);
        apply_terminfo_env(&mut cmd, Path::new("/tmp/x"));
        assert_eq!(cmd.get_env("TERMINFO"), Some(OsStr::new("/tmp/x")));
        assert_eq!(
            cmd.get_env("TERMINFO_DIRS"),
            Some(OsStr::new("/home/u/my-terminfo:"))
        );
    }

    #[test]
    fn bundle_source_sets_terminfo_to_the_bundle_dir() {
        let dir = PathBuf::from("/Applications/Freminal.app/Contents/Resources/terminfo");
        let TerminfoSource::Bundle(chosen) =
            terminfo_source(TerminfoPlatform::MacOs, Some(dir.clone()))
        else {
            panic!("expected the bundle source");
        };
        let mut cmd = cmd_inheriting(None, None);
        apply_terminfo_env(&mut cmd, &chosen);
        assert_eq!(cmd.get_env("TERMINFO"), Some(dir.as_os_str()));
    }
}

#[cfg(test)]
mod term_program_tests {
    use super::term_program_env_pairs;

    #[test]
    fn first_pair_is_term_program_freminal() {
        let pairs = term_program_env_pairs();
        assert_eq!(pairs[0].0, "TERM_PROGRAM");
        assert_eq!(pairs[0].1, "freminal");
    }

    #[test]
    fn second_pair_is_term_program_version() {
        let pairs = term_program_env_pairs();
        assert_eq!(pairs[1].0, "TERM_PROGRAM_VERSION");
    }

    #[test]
    fn version_string_carries_cargo_pkg_version() {
        let pairs = term_program_env_pairs();
        // Substring check — the version is formatted as
        // "<CARGO_PKG_VERSION> (<VERGEN_GIT_DESCRIBE>)", and we want to
        // verify the cargo version is present without asserting the
        // exact git-describe string (which varies by checkout).
        assert!(
            pairs[1].1.starts_with(env!("CARGO_PKG_VERSION")),
            "version string {:?} should start with CARGO_PKG_VERSION {:?}",
            pairs[1].1,
            env!("CARGO_PKG_VERSION"),
        );
    }

    #[test]
    fn version_string_carries_vergen_git_describe_in_parens() {
        let pairs = term_program_env_pairs();
        let git_describe = env!("VERGEN_GIT_DESCRIBE");
        let expected_suffix = format!("({git_describe})");
        assert!(
            pairs[1].1.ends_with(&expected_suffix),
            "version string {:?} should end with VERGEN_GIT_DESCRIBE in parens: {:?}",
            pairs[1].1,
            expected_suffix,
        );
    }

    #[test]
    fn returns_exactly_two_pairs() {
        let pairs = term_program_env_pairs();
        assert_eq!(pairs.len(), 2);
    }
}

#[cfg(test)]
mod locale_tests {
    use super::normalize_locale;

    #[test]
    fn locale_with_codeset_is_returned_unchanged() {
        assert_eq!(normalize_locale("en_US.UTF-8"), "en_US.UTF-8");
    }

    #[test]
    fn locale_with_non_utf8_codeset_is_returned_unchanged() {
        assert_eq!(normalize_locale("ja_JP.EUC-JP"), "ja_JP.EUC-JP");
    }

    #[test]
    fn locale_without_codeset_gets_utf8_appended() {
        assert_eq!(normalize_locale("en_US"), "en_US.UTF-8");
    }

    #[test]
    fn locale_with_dash_separator_is_normalised_to_underscore() {
        assert_eq!(normalize_locale("en-US"), "en_US.UTF-8");
    }

    #[test]
    fn locale_with_already_underscore_separator_unchanged_apart_from_codeset() {
        assert_eq!(normalize_locale("fr_FR"), "fr_FR.UTF-8");
    }

    #[test]
    fn empty_locale_gets_utf8_appended() {
        assert_eq!(normalize_locale(""), ".UTF-8");
    }

    #[test]
    fn locale_with_modifier_inserts_codeset_before_modifier() {
        assert_eq!(normalize_locale("en_US@euro"), "en_US.UTF-8@euro");
    }

    #[test]
    fn locale_with_dash_and_modifier_normalises_and_inserts_codeset() {
        assert_eq!(normalize_locale("en-GB@euro"), "en_GB.UTF-8@euro");
    }

    #[test]
    fn locale_with_codeset_and_modifier_returned_unchanged() {
        assert_eq!(normalize_locale("en_US.UTF-8@euro"), "en_US.UTF-8@euro");
    }
}

#[cfg(test)]
mod reader_send_failure_tests {
    use super::{ReaderSendFailure, classify_reader_send_failure};

    #[test]
    fn shutdown_signalled_is_expected_teardown() {
        // The consumer thread set the flag before exiting (GUI dropped the
        // pane). A failed send is the expected end-of-life event, not an
        // error.
        assert_eq!(
            classify_reader_send_failure(true),
            ReaderSendFailure::ExpectedShutdown
        );
    }

    #[test]
    fn no_shutdown_signal_is_anomalous() {
        // The receiver vanished while the reader was supposed to keep
        // running — a real teardown-ordering bug worth an error log.
        assert_eq!(
            classify_reader_send_failure(false),
            ReaderSendFailure::Anomalous
        );
    }
}

#[cfg(test)]
mod term_env_tests {
    use super::{TermName, apply_extra_env, apply_term_env};
    use freminal_common::{config::ShellConfig, term_name::TermPlatform};
    use portable_pty::CommandBuilder;
    use std::collections::HashMap;
    use std::ffi::OsStr;

    fn child_term(shell: &ShellConfig, pane_env: Option<&HashMap<String, String>>) -> String {
        let term = TermName::resolve(shell, TermPlatform::Other, pane_env);
        let mut cmd = CommandBuilder::new("/bin/sh");
        apply_term_env(&mut cmd, &term);
        if let Some(env) = pane_env {
            apply_extra_env(&mut cmd, env);
        }
        let Some(value) = cmd.get_env("TERM") else {
            panic!("TERM was not set");
        };
        assert_eq!(value, OsStr::new(term.as_str()), "child TERM != effective");
        term.as_str().to_owned()
    }

    #[test]
    fn config_default_sets_xterm_freminal() {
        assert_eq!(child_term(&ShellConfig::default(), None), "xterm-freminal");
    }

    #[test]
    fn config_override_sets_the_configured_term() {
        let shell = ShellConfig {
            term: Some("xterm-256color".to_owned()),
            ..ShellConfig::default()
        };
        assert_eq!(child_term(&shell, None), "xterm-256color");
    }

    #[test]
    fn pane_env_term_wins_and_is_not_set_twice() {
        let shell = ShellConfig {
            term: Some("xterm-256color".to_owned()),
            ..ShellConfig::default()
        };
        let env = HashMap::from([
            ("TERM".to_owned(), "screen-256color".to_owned()),
            ("OTHER".to_owned(), "kept".to_owned()),
        ]);
        assert_eq!(child_term(&shell, Some(&env)), "screen-256color");

        let mut cmd = CommandBuilder::new("/bin/sh");
        apply_extra_env(&mut cmd, &env);
        assert_eq!(cmd.get_env("OTHER"), Some(OsStr::new("kept")));
        // `get_env` falls back to the parent's environment, so look at the
        // explicit overrides only.
        assert!(
            cmd.iter_extra_env_as_str().all(|(key, _)| key != "TERM"),
            "the env loop must leave TERM to the resolved value"
        );
    }

    #[test]
    fn extra_env_cannot_override_a_different_resolved_term() {
        let mut cmd = CommandBuilder::new("/bin/sh");
        apply_term_env(&mut cmd, &TermName::platform_default(TermPlatform::Other));
        let env = HashMap::from([("TERM".to_owned(), "dumb".to_owned())]);
        apply_extra_env(&mut cmd, &env);
        assert_eq!(cmd.get_env("TERM"), Some(OsStr::new("xterm-freminal")));
    }
}

/// A real child must see exactly the resolved `TERM`.
#[cfg(all(test, unix))]
mod child_term_real_pty_tests {
    use super::{PtySpawnConfig, ReplyQueue, run_terminal};
    use crate::io::{PtyRead, PtyWrite, SudoTerminfo, TermProgramEnv};
    use freminal_common::{
        config::ShellConfig,
        pty_write::FreminalTerminalSize,
        term_name::{TermName, TermPlatform},
    };
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    fn term_seen_by_child(
        shell: &ShellConfig,
        pane_env: Option<&HashMap<String, String>>,
    ) -> String {
        let term = TermName::resolve(shell, TermPlatform::Other, pane_env);
        // An explicit working directory: with none, portable-pty starts the child in
        // `$HOME`, which does not exist in a build sandbox (Nix's `/homeless-shelter`).
        let Ok(workdir) = freminal_common::test_temp::tempdir() else {
            panic!("tempdir");
        };
        let (_write_tx, write_rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let (_reply_tx, reply_rx) = crossbeam_channel::bounded::<PtyWrite>(1);
        let (send_tx, send_rx) = crossbeam_channel::unbounded::<PtyRead>();
        let spawn_cfg = PtySpawnConfig {
            command: Some((
                String::from("/bin/sh"),
                vec![
                    String::from("-c"),
                    String::from("printf 'TERM=<%s>' \"$TERM\""),
                ],
            )),
            shell: None,
            cwd: Some(workdir.path()),
            extra_env: pane_env,
            term: &term,
            term_program: TermProgramEnv::Omit,
            sudo_terminfo: SudoTerminfo::Unchanged,
        };
        let _result = match run_terminal(
            write_rx,
            ReplyQueue {
                rx: reply_rx,
                queued_bytes: Arc::new(AtomicUsize::new(0)),
                pending_resize: Arc::new(arc_swap::ArcSwapOption::const_empty()),
            },
            send_tx,
            spawn_cfg,
            None,
            &FreminalTerminalSize {
                width: 80,
                height: 24,
                pixel_width: 0,
                pixel_height: 0,
            },
            0,
        ) {
            Ok(result) => result,
            Err(e) => panic!("run_terminal failed: {e}"),
        };

        // The child prints and exits by itself, so nothing outlives the test.  Read
        // until the marker shows up or the reader hangs up (child gone, output
        // drained), with a generous overall deadline.
        let mut collected = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let text = String::from_utf8_lossy(&collected).into_owned();
            if let Some(start) = text.find("TERM=<")
                && let Some(len) = text[start..].find('>')
            {
                return text[start + "TERM=<".len()..start + len].to_owned();
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            match send_rx.recv_timeout(remaining) {
                Ok(read) => collected.extend_from_slice(&read.buf),
                Err(_) => break,
            }
        }
        panic!(
            "child never reported TERM; got {:?}",
            String::from_utf8_lossy(&collected)
        );
    }

    #[test]
    fn child_sees_the_default_the_override_and_the_pane_env_term() {
        assert_eq!(
            term_seen_by_child(&ShellConfig::default(), None),
            "xterm-freminal"
        );

        let shell = ShellConfig {
            term: Some("xterm-256color".to_owned()),
            ..ShellConfig::default()
        };
        assert_eq!(term_seen_by_child(&shell, None), "xterm-256color");

        let env = HashMap::from([("TERM".to_owned(), "screen-256color".to_owned())]);
        assert_eq!(term_seen_by_child(&shell, Some(&env)), "screen-256color");
    }
}

#[cfg(test)]
mod shell_integration_injection_tests {
    #[cfg(unix)]
    use super::resolve_shell_program;
    use super::{
        BashInjection, BashLaunch, BashLogin, HostOs, Shell, ShellInjection, SpawnedProgramKind,
        SudoTerminfo, TermPlatform, TermProgramEnv, apply_extra_env, apply_pane_env,
        apply_spawn_shell_features, declines_bash_injection, detect_shell, effective_env_value,
        escape_env_path, inject_shell_integration_env, is_apple_system_bash_login, pane_env_names,
        plan_shell_integration, remove_inherited_sentinels,
    };
    use crate::io::shell_features::SHELL_FEATURES_ENV;
    use portable_pty::CommandBuilder;
    use std::collections::HashMap;
    use std::ffi::{OsStr, OsString};
    use std::path::Path;

    fn features_after(
        inherited: Option<&str>,
        injected: Option<Shell>,
        requested: SudoTerminfo,
    ) -> Option<String> {
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.env_remove(SHELL_FEATURES_ENV);
        if let Some(value) = inherited {
            cmd.env(SHELL_FEATURES_ENV, value);
        }
        apply_spawn_shell_features(&mut cmd, injected, requested);
        cmd.get_env(SHELL_FEATURES_ENV)
            .map(OsStr::to_string_lossy)
            .map(std::borrow::Cow::into_owned)
    }

    #[test]
    fn an_injected_spawn_turns_the_feature_on_only_when_requested() {
        for shell in [Shell::Bash, Shell::Zsh, Shell::Fish] {
            for inherited in [None, Some("sudo")] {
                assert_eq!(
                    features_after(inherited, Some(shell), SudoTerminfo::Preserve).as_deref(),
                    Some("sudo")
                );
                assert_eq!(
                    features_after(inherited, Some(shell), SudoTerminfo::Unchanged),
                    None
                );
            }
        }
    }

    #[test]
    fn a_spawn_without_injection_drops_an_inherited_feature_list() {
        // term_program Omit, an unknown shell and a positional command all
        // reach here as `injected == None`, whatever the toggle says.
        for requested in [SudoTerminfo::Preserve, SudoTerminfo::Unchanged] {
            assert_eq!(features_after(Some("sudo"), None, requested), None);
            assert_eq!(features_after(None, None, requested), None);
        }
    }

    #[test]
    fn detect_shell_matches_basename() {
        assert_eq!(detect_shell("/usr/bin/bash"), Some(Shell::Bash));
        assert_eq!(detect_shell("/bin/bash"), Some(Shell::Bash));
        assert_eq!(detect_shell("/usr/bin/zsh"), Some(Shell::Zsh));
        assert_eq!(detect_shell("/usr/bin/fish"), Some(Shell::Fish));
        assert_eq!(detect_shell("/bin/sh"), None);
        assert_eq!(detect_shell("/usr/bin/nu"), None);
    }

    /// An executable file named `name` in `dir`; detection is by basename, so
    /// the content does not matter.
    #[cfg(unix)]
    fn fixture_shell(dir: &Path, name: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, "#!/bin/sh\n").expect("write fixture");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fixture");
        path.to_string_lossy().into_owned()
    }

    /// What `run_terminal` does for a default-program builder whose `SHELL` is
    /// `builder_shell`: the same planning helper, then the injection.  Returns
    /// the plan (shell and program) and the resulting argv.
    #[cfg(unix)]
    fn plan_default_prog(
        builder_shell: &str,
        pane_env: Option<&HashMap<String, String>>,
    ) -> (Option<(Shell, String)>, Vec<String>) {
        let mut cmd = CommandBuilder::new_default_prog();
        cmd.env("SHELL", builder_shell);
        let plan = plan_shell_integration(
            &cmd,
            SpawnedProgramKind::Shell,
            TermProgramEnv::Advertise,
            None,
            pane_env,
        );
        if let Some((shell, program)) = &plan {
            inject_shell_integration_env(&mut cmd, *shell, Path::new(RESOURCES), program);
        }
        (plan, argv_of(&cmd))
    }

    /// Anything but a shell spawn with `TERM_PROGRAM` advertised is not
    /// planned, and the program is not even resolved (so a non-executable
    /// `SHELL` is not probed, and its warning not logged, for nothing).
    #[cfg(unix)]
    #[test]
    fn integration_is_planned_only_for_an_advertised_shell_spawn() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let bash = fixture_shell(dir.path(), "bash");
        let mut cmd = CommandBuilder::new_default_prog();
        cmd.env("SHELL", &bash);
        let plan =
            |kind, term_program| plan_shell_integration(&cmd, kind, term_program, None, None);
        assert_eq!(
            plan(SpawnedProgramKind::Shell, TermProgramEnv::Advertise),
            Some((Shell::Bash, bash))
        );
        assert_eq!(
            plan(SpawnedProgramKind::Command, TermProgramEnv::Advertise),
            None
        );
        assert_eq!(plan(SpawnedProgramKind::Shell, TermProgramEnv::Omit), None);
        assert_eq!(
            plan(SpawnedProgramKind::Command, TermProgramEnv::Omit),
            None
        );
    }

    /// An explicit shell is the program as given, even when the builder's
    /// `SHELL` names another.
    #[cfg(unix)]
    #[test]
    fn integration_plan_uses_an_explicit_shell_as_given() {
        let mut cmd = CommandBuilder::new("/usr/bin/fish");
        cmd.env("SHELL", "/bin/sh");
        assert_eq!(
            plan_shell_integration(
                &cmd,
                SpawnedProgramKind::Shell,
                TermProgramEnv::Advertise,
                Some("/usr/bin/fish"),
                None,
            ),
            Some((Shell::Fish, "/usr/bin/fish".to_owned()))
        );
    }

    /// The builder's `SHELL`, not freminal's own, decides the shell kind and is
    /// the bash that is run (as the login argv).
    #[cfg(unix)]
    #[test]
    fn default_prog_detects_the_builders_shell() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let bash = fixture_shell(dir.path(), "bash");
        let (plan, argv) = plan_default_prog(&bash, None);
        assert_eq!(plan, Some((Shell::Bash, bash.clone())));
        assert_eq!(argv, [bash.as_str(), "--posix", "--login"]);

        for (name, kind) in [("zsh", Shell::Zsh), ("fish", Shell::Fish)] {
            let path = fixture_shell(dir.path(), name);
            let (plan, _) = plan_default_prog(&path, None);
            assert_eq!(plan, Some((kind, path)));
        }
    }

    /// A pane `env` `SHELL` overrides the builder's.
    #[cfg(unix)]
    #[test]
    fn default_prog_pane_shell_overrides_the_builders() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let dash = fixture_shell(dir.path(), "dash");
        let fish = fixture_shell(dir.path(), "fish");
        let pane = HashMap::from([("SHELL".to_owned(), fish.clone())]);
        let (plan, _) = plan_default_prog(&dash, Some(&pane));
        assert_eq!(plan, Some((Shell::Fish, fish)));

        let bash = fixture_shell(dir.path(), "bash");
        let pane = HashMap::from([("SHELL".to_owned(), dash.clone())]);
        let (plan, argv) = plan_default_prog(&bash, Some(&pane));
        assert_eq!(plan, None);
        assert!(argv.is_empty(), "no injection into a default-prog builder");
        let mut cmd = CommandBuilder::new_default_prog();
        cmd.env("SHELL", &bash);
        assert_eq!(resolve_shell_program(&cmd, None, Some(&pane)), dash);
    }

    /// A builder `SHELL` naming another shell gets no injection, whatever
    /// freminal's own `SHELL` is.
    #[cfg(unix)]
    #[test]
    fn default_prog_other_shell_is_not_injected() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let dash = fixture_shell(dir.path(), "dash");
        let (plan, argv) = plan_default_prog(&dash, None);
        assert_eq!(plan, None);
        assert_eq!(argv, Vec::<String>::new(), "no injection");
    }

    /// A `SHELL` that is not executable is not the program, as with
    /// `CommandBuilder::get_shell`; the account's login shell (host-specific,
    /// `/bin/sh` when the password database has none) stands in, and it is an
    /// executable file.
    #[cfg(unix)]
    #[test]
    fn default_prog_non_executable_shell_is_not_chosen() {
        use std::os::unix::fs::PermissionsExt;

        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("bash");
        std::fs::write(&path, "").expect("write fixture");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
            .expect("chmod fixture");
        let mut cmd = CommandBuilder::new_default_prog();
        cmd.env("SHELL", &path);
        let chosen = resolve_shell_program(&cmd, None, None);
        assert_ne!(Path::new(&chosen), path);
        let mode = std::fs::metadata(&chosen)
            .unwrap_or_else(|e| panic!("chosen shell {chosen:?} does not exist: {e}"))
            .permissions()
            .mode();
        assert_ne!(mode & 0o111, 0, "chosen shell {chosen:?} is not executable");
    }

    /// An explicit shell is used as given, not replaced by the builder's `SHELL`.
    #[cfg(unix)]
    #[test]
    fn explicit_shell_is_used_as_given() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let zsh = fixture_shell(dir.path(), "zsh");
        let mut cmd = CommandBuilder::new("/usr/bin/fish");
        cmd.env("SHELL", &zsh);
        let pane = HashMap::from([("SHELL".to_owned(), zsh)]);
        assert_eq!(
            resolve_shell_program(&cmd, Some("/usr/bin/fish"), Some(&pane)),
            "/usr/bin/fish"
        );
    }

    /// Regression test for the blank-window-on-bash bug.
    ///
    /// A login bash needs `--posix` and `--login` as spawn-time arguments.
    /// Calling `cmd.arg("--posix")` on a default-prog builder makes
    /// `args[0] == "--posix"` — `portable_pty` then tries to spawn a program
    /// literally named `--posix`, fails with "doesn't exist on the
    /// filesystem", and the pane never starts (blank window).  zsh users were
    /// unaffected because their branch adds no args.  The builder is promoted
    /// to `[shell, "--posix", "--login"]` so the shell stays `args[0]`.
    #[cfg(unix)]
    #[test]
    fn bash_injection_keeps_shell_as_argv0_not_posix_flag() {
        let mut cmd = CommandBuilder::new_default_prog();
        assert!(cmd.is_default_prog());

        inject_bash(&mut cmd);

        assert_eq!(
            argv_of(&cmd),
            ["/usr/bin/bash", "--posix", "--login"],
            "args[0] must be the shell executable, never a flag"
        );
        assert_eq!(env_of(&cmd, "ENV"), Some(escaped_script()));
        assert_eq!(
            env_of(&cmd, "__FREMINAL_BASH_RESTORE_ENV").as_deref(),
            Some("1")
        );
    }

    const RESOURCES: &str = "/tmp/freminal-resources";

    /// The integration script as the injection builds it (platform separators).
    fn script_path() -> std::path::PathBuf {
        Path::new(RESOURCES).join("bash").join("freminal-init.bash")
    }

    fn script() -> String {
        script_path().to_string_lossy().into_owned()
    }

    /// The script as the login launch puts it in `ENV` (escaped for bash).
    fn escaped_script() -> String {
        escape_env_path(&script_path())
            .to_string_lossy()
            .into_owned()
    }

    fn argv_of(cmd: &CommandBuilder) -> Vec<String> {
        cmd.get_argv()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn env_of(cmd: &CommandBuilder, key: &str) -> Option<String> {
        cmd.get_env(key).map(|v| v.to_string_lossy().into_owned())
    }

    fn inject_bash(cmd: &mut CommandBuilder) -> Option<BashInjection> {
        match inject_shell_integration_env(cmd, Shell::Bash, Path::new(RESOURCES), "/usr/bin/bash")
        {
            ShellInjection::Bash(injection) => Some(injection),
            ShellInjection::Zsh(_) | ShellInjection::Fish(_) => None,
        }
    }

    /// The Unix default program is a login shell; the saved `ENV` mirrors the
    /// builder's (set, empty, or unset).
    #[cfg(unix)]
    #[test]
    fn bash_login_saves_the_builders_env() {
        for (before, saved) in [
            (Some("/home/u/.shrc"), Some("/home/u/.shrc")),
            (Some(""), Some("")),
            (None, None),
        ] {
            let mut cmd = CommandBuilder::new_default_prog();
            cmd.env_remove("ENV");
            cmd.env("__FREMINAL_BASH_ENV", "stale");
            if let Some(value) = before {
                cmd.env("ENV", value);
            }
            assert!(inject_bash(&mut cmd).is_some());
            assert_eq!(env_of(&cmd, "ENV"), Some(escaped_script()));
            assert_eq!(env_of(&cmd, "__FREMINAL_BASH_ENV").as_deref(), saved);
            assert_eq!(
                env_of(&cmd, "__FREMINAL_BASH_RESTORE_ENV").as_deref(),
                Some("1")
            );
        }
    }

    /// An explicit shell is non-login: `--rcfile`, `ENV` untouched, sentinels gone.
    #[test]
    fn bash_explicit_shell_uses_rcfile_and_leaves_env_alone() {
        for before in [Some("/home/u/.shrc"), None] {
            let mut cmd = CommandBuilder::new("/usr/bin/bash");
            cmd.env_remove("ENV");
            cmd.env("__FREMINAL_BASH_ENV", "stale");
            cmd.env("__FREMINAL_BASH_RESTORE_ENV", "1");
            if let Some(value) = before {
                cmd.env("ENV", value);
            }
            assert_eq!(inject_bash(&mut cmd), Some(BashInjection::NonLogin));
            assert_eq!(argv_of(&cmd), ["/usr/bin/bash", "--rcfile", &script()]);
            assert_eq!(env_of(&cmd, "ENV").as_deref(), before);
            assert_eq!(env_of(&cmd, "__FREMINAL_BASH_ENV"), None);
            assert_eq!(env_of(&cmd, "__FREMINAL_BASH_RESTORE_ENV"), None);
        }
    }

    /// The launch kind for each platform and program: login only for the
    /// default program on a non-Windows platform.
    #[test]
    fn bash_launch_kind_follows_platform_and_program() {
        let default_prog = CommandBuilder::new_default_prog();
        let explicit = CommandBuilder::new("/usr/bin/bash");
        assert_eq!(
            BashLaunch::select(TermPlatform::Other, &default_prog),
            BashLaunch::Login
        );
        assert_eq!(
            BashLaunch::select(TermPlatform::Other, &explicit),
            BashLaunch::NonLogin
        );
        assert_eq!(
            BashLaunch::select(TermPlatform::Windows, &default_prog),
            BashLaunch::NonLogin
        );
        assert_eq!(
            BashLaunch::select(TermPlatform::Windows, &explicit),
            BashLaunch::NonLogin
        );
    }

    /// Only the macOS login launch of Apple's `/bin/bash` is declined; an
    /// explicit `/bin/bash` keeps the non-login `--rcfile` launch, and any other
    /// bash or OS keeps its launch.
    #[test]
    fn apple_system_bash_login_is_declined_only_on_macos() {
        let bin_bash = Path::new("/bin/bash");
        let brew = Path::new("/opt/homebrew/bin/bash");
        let launch = |os, kind, path: &Path| is_apple_system_bash_login(os, kind, path);
        assert!(launch(HostOs::MacOs, BashLaunch::Login, bin_bash));
        assert!(!launch(HostOs::MacOs, BashLaunch::NonLogin, bin_bash));
        assert!(!launch(HostOs::MacOs, BashLaunch::Login, brew));
        assert!(!launch(HostOs::Other, BashLaunch::Login, bin_bash));
        assert!(!launch(HostOs::Windows, BashLaunch::Login, bin_bash));
        assert!(!launch(HostOs::Windows, BashLaunch::NonLogin, bin_bash));
    }

    /// The impure wrapper never canonicalizes (or declines) off macOS, and an
    /// unresolvable program is compared as given.
    #[test]
    fn declining_resolves_the_program_only_for_the_macos_login_launch() {
        assert!(!declines_bash_injection(
            HostOs::Other,
            BashLaunch::Login,
            "/bin/bash"
        ));
        assert!(!declines_bash_injection(
            HostOs::MacOs,
            BashLaunch::NonLogin,
            "/bin/bash"
        ));
        assert!(!declines_bash_injection(
            HostOs::MacOs,
            BashLaunch::Login,
            "/nonexistent-dir/bash"
        ));
    }

    /// Windows' default program is `ComSpec` (`cmd.exe`), so freminal's `SHELL`
    /// naming a bash gets no injection, whether it is set on the builder or in
    /// the pane's `env`; a pane `ComSpec` naming bash is what would run, so it
    /// counts.
    #[cfg(windows)]
    #[test]
    fn windows_default_program_is_cmd_and_gets_no_injection() {
        let plan = |cmd: &CommandBuilder, pane: Option<&HashMap<String, String>>| {
            plan_shell_integration(
                cmd,
                SpawnedProgramKind::Shell,
                TermProgramEnv::Advertise,
                None,
                pane,
            )
        };
        let mut cmd = CommandBuilder::new_default_prog();
        cmd.env("ComSpec", r"C:\Windows\System32\cmd.exe");
        cmd.env("SHELL", r"C:\Git\bin\bash.exe");
        assert_eq!(plan(&cmd, None), None);
        let pane = HashMap::from([("SHELL".to_owned(), r"C:\Git\bin\bash.exe".to_owned())]);
        assert_eq!(plan(&cmd, Some(&pane)), None);

        let pane = HashMap::from([("ComSpec".to_owned(), r"C:\Git\bin\bash.exe".to_owned())]);
        assert_eq!(
            plan(&cmd, Some(&pane)),
            Some((Shell::Bash, r"C:\Git\bin\bash.exe".to_owned()))
        );
    }

    /// An explicit bash on Windows is non-login and gets `--rcfile`.
    #[cfg(windows)]
    #[test]
    fn windows_explicit_bash_gets_rcfile() {
        let program = r"C:\Git\bin\bash.exe";
        let mut cmd = CommandBuilder::new(program);
        let plan = plan_shell_integration(
            &cmd,
            SpawnedProgramKind::Shell,
            TermProgramEnv::Advertise,
            Some(program),
            None,
        );
        assert_eq!(plan, Some((Shell::Bash, program.to_owned())));
        assert_eq!(
            inject_shell_integration_env(&mut cmd, Shell::Bash, Path::new(RESOURCES), program),
            ShellInjection::Bash(BashInjection::NonLogin)
        );
        assert_eq!(argv_of(&cmd), [program, "--rcfile", &script()]);
        assert_eq!(env_of(&cmd, "__FREMINAL_BASH_RESTORE_ENV"), None);
    }

    /// A pane `env` `ENV` must not replace the script: it becomes the saved
    /// user `ENV`.  Sentinel names in the pane env cannot disable the restore.
    #[test]
    fn bash_login_pane_env_is_moved_into_the_sentinel() {
        let login = BashLogin {
            script: script_path(),
            user_env: Some("/builder/env".into()),
        };
        let mut cmd = CommandBuilder::new_default_prog();
        let pane = HashMap::from([
            ("ENV".to_owned(), "/pane/env".to_owned()),
            ("__FREMINAL_BASH_ENV".to_owned(), "/evil".to_owned()),
            ("__FREMINAL_BASH_RESTORE_ENV".to_owned(), "0".to_owned()),
        ]);
        apply_extra_env(&mut cmd, &pane);
        login.apply(&mut cmd, Some(&pane));
        assert_eq!(env_of(&cmd, "ENV"), Some(escaped_script()));
        assert_eq!(
            env_of(&cmd, "__FREMINAL_BASH_ENV").as_deref(),
            Some("/pane/env")
        );
        assert_eq!(
            env_of(&cmd, "__FREMINAL_BASH_RESTORE_ENV").as_deref(),
            Some("1")
        );

        // Without a pane `ENV`, the builder's value is restored even if the
        // pane env overwrote the sentinel.
        let pane = HashMap::from([("__FREMINAL_BASH_ENV".to_owned(), "/evil".to_owned())]);
        apply_extra_env(&mut cmd, &pane);
        login.apply(&mut cmd, Some(&pane));
        assert_eq!(
            env_of(&cmd, "__FREMINAL_BASH_ENV").as_deref(),
            Some("/builder/env")
        );
    }

    /// A non-login bash does not read `ENV`, so a pane's `ENV` simply passes
    /// through the re-assertion.
    #[test]
    fn bash_non_login_pane_env_passes_through() {
        let mut cmd = CommandBuilder::new("/usr/bin/bash");
        let injection = inject_bash(&mut cmd).expect("bash injection");
        let pane = HashMap::from([("ENV".to_owned(), "/pane/env".to_owned())]);
        apply_extra_env(&mut cmd, &pane);
        injection.apply(&mut cmd, Some(&pane));
        assert_eq!(env_of(&cmd, "ENV").as_deref(), Some("/pane/env"));
    }

    /// A pane `env` naming the login-only sentinels must not reach a non-login
    /// bash: the script would run its login-only steps.  The re-assertion after
    /// the pane env removes them again.
    #[test]
    fn bash_non_login_pane_env_cannot_set_the_sentinels() {
        let mut cmd = CommandBuilder::new("/usr/bin/bash");
        let injection = inject_bash(&mut cmd).expect("bash injection");
        let pane = HashMap::from([
            ("__FREMINAL_BASH_ENV".to_owned(), "/evil".to_owned()),
            ("__FREMINAL_BASH_RESTORE_ENV".to_owned(), "1".to_owned()),
        ]);
        apply_extra_env(&mut cmd, &pane);
        assert_eq!(
            env_of(&cmd, "__FREMINAL_BASH_RESTORE_ENV").as_deref(),
            Some("1"),
            "the pane env does set them before the re-assertion"
        );
        injection.apply(&mut cmd, Some(&pane));
        assert_eq!(env_of(&cmd, "__FREMINAL_BASH_ENV"), None);
        assert_eq!(env_of(&cmd, "__FREMINAL_BASH_RESTORE_ENV"), None);
    }

    /// The login launch carries the `BASHOPTS` the child will get: the
    /// builder's, replaced by the pane's when the pane sets one, and removed
    /// (even a stale sentinel) when there is none.
    #[test]
    fn bash_login_carries_the_inherited_bashopts() {
        let login = BashLogin {
            script: script_path(),
            user_env: None,
        };

        let mut cmd = CommandBuilder::new_default_prog();
        cmd.env("BASHOPTS", "cmdhist:inherit_errexit");
        cmd.env("__FREMINAL_BASH_OPTS", "stale");
        login.apply(&mut cmd, None);
        assert_eq!(
            env_of(&cmd, "__FREMINAL_BASH_OPTS").as_deref(),
            Some("cmdhist:inherit_errexit")
        );

        let pane = HashMap::from([
            ("BASHOPTS".to_owned(), "shift_verbose".to_owned()),
            ("__FREMINAL_BASH_OPTS".to_owned(), "evil".to_owned()),
        ]);
        apply_extra_env(&mut cmd, &pane);
        login.apply(&mut cmd, Some(&pane));
        assert_eq!(
            env_of(&cmd, "__FREMINAL_BASH_OPTS").as_deref(),
            Some("shift_verbose"),
            "the pane's BASHOPTS is the one the child gets"
        );

        let mut cmd = CommandBuilder::new_default_prog();
        cmd.env_remove("BASHOPTS");
        cmd.env("__FREMINAL_BASH_OPTS", "stale");
        login.apply(&mut cmd, None);
        assert_eq!(env_of(&cmd, "__FREMINAL_BASH_OPTS"), None);

        // A pane env that sets only the sentinel cannot invent options.
        let pane = HashMap::from([("__FREMINAL_BASH_OPTS".to_owned(), "evil".to_owned())]);
        apply_extra_env(&mut cmd, &pane);
        login.apply(&mut cmd, Some(&pane));
        assert_eq!(env_of(&cmd, "__FREMINAL_BASH_OPTS"), None);
    }

    /// The login injection sets the sentinel at spawn from the builder's
    /// `BASHOPTS`; a non-login launch never carries it, whether a stale value
    /// was on the builder or the pane env names it.
    #[cfg(unix)]
    #[test]
    fn bash_inherited_bashopts_sentinel_follows_the_launch_kind() {
        let mut cmd = CommandBuilder::new_default_prog();
        cmd.env("BASHOPTS", "extglob");
        assert!(matches!(
            inject_bash(&mut cmd),
            Some(BashInjection::Login(_))
        ));
        assert_eq!(
            env_of(&cmd, "__FREMINAL_BASH_OPTS").as_deref(),
            Some("extglob")
        );

        let mut cmd = CommandBuilder::new("/usr/bin/bash");
        cmd.env("BASHOPTS", "extglob");
        cmd.env("__FREMINAL_BASH_OPTS", "stale");
        let injection = inject_bash(&mut cmd).expect("bash injection");
        assert_eq!(env_of(&cmd, "__FREMINAL_BASH_OPTS"), None);
        let pane = HashMap::from([("__FREMINAL_BASH_OPTS".to_owned(), "evil".to_owned())]);
        apply_extra_env(&mut cmd, &pane);
        assert_eq!(
            env_of(&cmd, "__FREMINAL_BASH_OPTS").as_deref(),
            Some("evil"),
            "the pane env does set it before the re-assertion"
        );
        injection.apply(&mut cmd, Some(&pane));
        assert_eq!(env_of(&cmd, "__FREMINAL_BASH_OPTS"), None);
        assert_eq!(env_of(&cmd, "BASHOPTS").as_deref(), Some("extglob"));
    }

    /// Bash expands `$ENV` like the inside of double quotes, so `\`, `$` and a
    /// backtick in the script path each get a backslash; other characters,
    /// double quotes and spaces included, are left alone.
    #[test]
    fn env_path_escapes_expansion_characters_only() {
        for (path, escaped) in [
            ("/plain/dir/s.bash", "/plain/dir/s.bash"),
            ("/a$x/s", "/a\\$x/s"),
            ("/a`b/s", "/a\\`b/s"),
            ("/a\\b/s", "/a\\\\b/s"),
            ("/a\\$x/s", "/a\\\\\\$x/s"),
            ("/a \"q\" ~!{b}*/s", "/a \"q\" ~!{b}*/s"),
        ] {
            assert_eq!(escape_env_path(Path::new(path)), OsString::from(escaped));
        }
    }

    /// Only ASCII bytes are escaped: a path that is not valid UTF-8 keeps its bytes.
    #[cfg(unix)]
    #[test]
    fn env_path_keeps_non_utf8_bytes() {
        use std::os::unix::ffi::OsStrExt;

        let path = Path::new(OsStr::from_bytes(b"/a\xff$\xfe/s"));
        assert_eq!(
            escape_env_path(path).as_os_str().as_bytes(),
            b"/a\xff\\$\xfe/s"
        );
    }

    /// The script path in `ENV` is escaped, and the saved user `ENV` is not: the
    /// script puts that one back verbatim.
    #[cfg(unix)]
    #[test]
    fn bash_login_escapes_the_script_path_but_not_the_saved_env() {
        let login = BashLogin {
            script: std::path::PathBuf::from("/res/$a`b\\c/freminal-init.bash"),
            user_env: Some("/home/u/$HOME/.shrc".into()),
        };
        let mut cmd = CommandBuilder::new_default_prog();
        login.apply(&mut cmd, None);
        assert_eq!(
            env_of(&cmd, "ENV").as_deref(),
            Some("/res/\\$a\\`b\\\\c/freminal-init.bash")
        );
        assert_eq!(
            env_of(&cmd, "__FREMINAL_BASH_ENV").as_deref(),
            Some("/home/u/$HOME/.shrc")
        );
    }

    /// A real `bash --posix -i` opens the script named by the injected `ENV`
    /// even when its directory holds `$x`, a backtick and a backslash, which
    /// bash would otherwise expand into another path.
    #[cfg(unix)]
    #[test]
    fn bash_opens_an_env_script_whose_directory_needs_escaping() {
        use std::process::{Command, Stdio};

        let bash_works = Command::new("bash")
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success());
        if !bash_works {
            eprintln!("SKIP: bash is not installed");
            return;
        }
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");

        // macOS's built-in bash never reads `$ENV` in POSIX mode.  The fixture
        // builds its marker at run time, so an echoed `ENV` could not match it.
        let probe = tmp.path().join("probe-env");
        std::fs::write(&probe, "printf 'ENV%sREAD\\n' _\n").expect("write probe");
        let mut probe_cmd = Command::new("bash");
        probe_cmd
            .args(["--posix", "--noediting", "-i"])
            .env_clear()
            .env("ENV", &probe)
            .env("HOME", tmp.path())
            .env("TERM", "dumb")
            .stdin(Stdio::null());
        if let Some(path) = std::env::var_os("PATH") {
            probe_cmd.env("PATH", path);
        }
        let probed = probe_cmd.output().expect("run bash probe");
        if !String::from_utf8_lossy(&probed.stdout).contains("ENV_READ") {
            // Only Apple's bash is known to ignore `ENV` here; elsewhere a failed
            // probe must fail the test rather than skip it.
            if cfg!(target_os = "macos") {
                eprintln!("SKIP: this bash ignores ENV in POSIX mode (macOS's built-in bash)");
                return;
            }
            panic!("bash did not read ENV in POSIX mode: {probed:?}");
        }

        let dir = tmp.path().join("a$x`b\\c");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let script = dir.join("freminal-init.bash");
        std::fs::write(&script, "printf 'ENV_SCRIPT_RAN\\n'\n").expect("write script");

        let login = BashLogin {
            script,
            user_env: None,
        };
        let mut cmd = CommandBuilder::new_default_prog();
        login.apply(&mut cmd, None);
        let env_value = cmd.get_env("ENV").expect("ENV is set").to_os_string();

        let mut bash = Command::new("bash");
        bash.args(["--posix", "-i"])
            .env_clear()
            .env("ENV", env_value)
            .env("HOME", tmp.path())
            .env("TERM", "dumb")
            .stdin(Stdio::null());
        if let Some(path) = std::env::var_os("PATH") {
            bash.env("PATH", path);
        }
        let output = bash.output().expect("run bash");
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            combined.contains("ENV_SCRIPT_RAN"),
            "bash did not read the ENV script: {combined:?}"
        );
    }

    /// zsh injection must not add any args (so the builder remains a
    /// default-prog builder and spawns the login shell normally).
    #[test]
    fn zsh_injection_adds_no_args_and_sets_zdotdir() {
        let mut cmd = CommandBuilder::new_default_prog();
        inject_shell_integration_env(
            &mut cmd,
            Shell::Zsh,
            Path::new("/tmp/freminal-resources"),
            "/usr/bin/zsh",
        );
        assert!(
            cmd.is_default_prog(),
            "zsh injection must leave the builder as a default-prog builder"
        );
        assert!(
            cmd.get_env("ZDOTDIR").is_some(),
            "zsh integration must set $ZDOTDIR"
        );
    }

    /// fish injection must not add any args either.
    #[test]
    fn fish_injection_adds_no_args_and_sets_xdg_data_dirs() {
        let mut cmd = CommandBuilder::new_default_prog();
        inject_shell_integration_env(
            &mut cmd,
            Shell::Fish,
            Path::new("/tmp/freminal-resources"),
            "/usr/bin/fish",
        );
        assert!(
            cmd.is_default_prog(),
            "fish injection must leave the builder as a default-prog builder"
        );
        assert!(
            cmd.get_env("XDG_DATA_DIRS").is_some(),
            "fish integration must set $XDG_DATA_DIRS"
        );
    }

    const ZSH_SENTINEL: &str = "__FREMINAL_ZSH_ZDOTDIR";
    const FISH_DIR_SENTINEL: &str = "__FREMINAL_FISH_DATA_DIR";
    const FISH_SAVED_SENTINEL: &str = "__FREMINAL_FISH_XDG_DATA_DIRS";
    const SPAWN_RESOURCES: &str = "/tmp/freminal-resources";

    /// The `ZDOTDIR` the zsh injection sets, joined the way the injection joins it.
    fn injected_zsh_dir() -> std::path::PathBuf {
        Path::new(SPAWN_RESOURCES).join("zsh")
    }

    /// What `run_terminal` does for a shell: inject, then settle the pane env.
    fn spawn_env(
        shell: Shell,
        mut cmd: CommandBuilder,
        pane: Option<&HashMap<String, String>>,
    ) -> CommandBuilder {
        let injection = inject_shell_integration_env(
            &mut cmd,
            shell,
            Path::new(SPAWN_RESOURCES),
            "/usr/bin/shell",
        );
        apply_pane_env(&mut cmd, pane, Some(&injection));
        cmd
    }

    const ALL_SENTINELS: [&str; 6] = [
        "__FREMINAL_BASH_ENV",
        "__FREMINAL_BASH_RESTORE_ENV",
        "__FREMINAL_BASH_OPTS",
        ZSH_SENTINEL,
        FISH_DIR_SENTINEL,
        FISH_SAVED_SENTINEL,
    ];

    /// Give the builder every sentinel, as if inherited from an earlier freminal shell.
    fn inherit_sentinels(cmd: &mut CommandBuilder) {
        for sentinel in ALL_SENTINELS {
            cmd.env(sentinel, "inherited");
        }
    }

    fn assert_no_sentinels(cmd: &CommandBuilder) {
        for sentinel in ALL_SENTINELS {
            assert_eq!(env_of(cmd, sentinel), None, "{sentinel} must be absent");
        }
    }

    #[test]
    fn inherited_sentinels_are_removed() {
        let mut cmd = CommandBuilder::new("/usr/bin/htop");
        inherit_sentinels(&mut cmd);
        remove_inherited_sentinels(&mut cmd);
        assert_no_sentinels(&cmd);
    }

    /// A spawn with no injection (an explicit command, or `TermProgramEnv::Omit`,
    /// which plans none) carries no sentinel, including one the pane env names.
    #[test]
    fn a_spawn_without_injection_carries_no_sentinel() {
        let mut cmd = CommandBuilder::new("/usr/bin/htop");
        let plan = plan_shell_integration(
            &cmd,
            SpawnedProgramKind::Shell,
            TermProgramEnv::Omit,
            Some("/usr/bin/zsh"),
            None,
        );
        assert_eq!(plan, None);
        inherit_sentinels(&mut cmd);
        apply_pane_env(&mut cmd, None, None);
        assert_no_sentinels(&cmd);

        let pane: HashMap<String, String> = ALL_SENTINELS
            .iter()
            .map(|name| ((*name).to_owned(), "evil".to_owned()))
            .collect();
        let mut cmd = CommandBuilder::new("/usr/bin/htop");
        apply_pane_env(&mut cmd, Some(&pane), None);
        assert_no_sentinels(&cmd);
    }

    /// A zsh spawn does not pass on the fish sentinels (or the bash ones), whether
    /// inherited or named by the pane env, and still sets its own.
    #[test]
    fn a_zsh_spawn_drops_the_other_shells_sentinels() {
        let mut cmd = zsh_builder(Some("/home/u/zdot"));
        inherit_sentinels(&mut cmd);
        let pane: HashMap<String, String> = [FISH_DIR_SENTINEL, FISH_SAVED_SENTINEL]
            .iter()
            .map(|name| ((*name).to_owned(), "evil".to_owned()))
            .collect();
        let cmd = spawn_env(Shell::Zsh, cmd, Some(&pane));
        assert_eq!(env_of(&cmd, FISH_DIR_SENTINEL), None);
        assert_eq!(env_of(&cmd, FISH_SAVED_SENTINEL), None);
        assert_eq!(env_of(&cmd, "__FREMINAL_BASH_ENV"), None);
        assert_eq!(env_of(&cmd, ZSH_SENTINEL).as_deref(), Some("/home/u/zdot"));
    }

    #[test]
    fn a_pane_key_is_named_exactly_on_unix_and_in_any_case_on_windows() {
        let pane = HashMap::from([("Zdotdir".to_owned(), "/pane".to_owned())]);
        assert!(pane_env_names(
            TermPlatform::Windows,
            Some(&pane),
            "ZDOTDIR"
        ));
        assert!(!pane_env_names(TermPlatform::Other, Some(&pane), "ZDOTDIR"));
        let pane = HashMap::from([("ZDOTDIR".to_owned(), "/pane".to_owned())]);
        assert!(pane_env_names(
            TermPlatform::Windows,
            Some(&pane),
            "ZDOTDIR"
        ));
        assert!(pane_env_names(TermPlatform::Other, Some(&pane), "ZDOTDIR"));
        assert!(!pane_env_names(TermPlatform::Windows, None, "ZDOTDIR"));
        assert!(!pane_env_names(
            TermPlatform::Windows,
            Some(&pane),
            "XDG_DATA_DIRS"
        ));
    }

    /// The effective value is the builder's once the pane env names the key
    /// (the builder holds the pane's value then, whatever the key's case on
    /// Windows), otherwise the saved one.
    #[test]
    fn the_effective_value_is_read_back_from_the_builder_when_the_pane_names_the_key() {
        let mut cmd = CommandBuilder::new_default_prog();
        cmd.env("ZDOTDIR", "/pane/zdot");
        let saved = OsString::from("/saved");
        let pane = HashMap::from([("ZDOTDIR".to_owned(), "/pane/zdot".to_owned())]);
        assert_eq!(
            effective_env_value(&cmd, "ZDOTDIR", Some(&saved), Some(&pane)).as_deref(),
            Some(OsStr::new("/pane/zdot"))
        );
        assert_eq!(
            effective_env_value(&cmd, "ZDOTDIR", Some(&saved), None).as_deref(),
            Some(OsStr::new("/saved"))
        );
        let other = HashMap::from([("OTHER".to_owned(), "x".to_owned())]);
        assert_eq!(
            effective_env_value(&cmd, "ZDOTDIR", None, Some(&other)),
            None
        );
    }

    fn zsh_builder(zdotdir: Option<&str>) -> CommandBuilder {
        let mut cmd = CommandBuilder::new_default_prog();
        cmd.env_remove("ZDOTDIR");
        cmd.env_remove(ZSH_SENTINEL);
        if let Some(value) = zdotdir {
            cmd.env("ZDOTDIR", value);
        }
        cmd
    }

    fn fish_builder(xdg: Option<&str>) -> CommandBuilder {
        let mut cmd = CommandBuilder::new_default_prog();
        cmd.env_remove("XDG_DATA_DIRS");
        cmd.env_remove(FISH_DIR_SENTINEL);
        cmd.env_remove(FISH_SAVED_SENTINEL);
        if let Some(value) = xdg {
            cmd.env("XDG_DATA_DIRS", value);
        }
        cmd
    }

    #[test]
    fn zsh_saves_the_builders_zdotdir_and_points_zdotdir_at_the_resources() {
        for (before, saved) in [
            (Some("/home/u/zdot"), Some("/home/u/zdot")),
            (Some(""), Some("")),
            (None, None),
        ] {
            let mut cmd = zsh_builder(before);
            cmd.env(ZSH_SENTINEL, "stale");
            let cmd = spawn_env(Shell::Zsh, cmd, None);
            assert_eq!(env_of(&cmd, ZSH_SENTINEL).as_deref(), saved);
            assert_eq!(cmd.get_env("ZDOTDIR"), Some(injected_zsh_dir().as_os_str()));
        }
    }

    #[test]
    fn zsh_pane_zdotdir_wins_and_is_saved_without_replacing_the_injected_one() {
        let pane = HashMap::from([("ZDOTDIR".to_owned(), "/pane/zdot".to_owned())]);
        let cmd = spawn_env(Shell::Zsh, zsh_builder(Some("/home/u/zdot")), Some(&pane));
        assert_eq!(env_of(&cmd, ZSH_SENTINEL).as_deref(), Some("/pane/zdot"));
        assert_eq!(cmd.get_env("ZDOTDIR"), Some(injected_zsh_dir().as_os_str()));

        let pane = HashMap::from([("ZDOTDIR".to_owned(), String::new())]);
        let cmd = spawn_env(Shell::Zsh, zsh_builder(Some("/home/u/zdot")), Some(&pane));
        assert_eq!(env_of(&cmd, ZSH_SENTINEL).as_deref(), Some(""));
    }

    #[test]
    fn zsh_pane_env_naming_the_sentinel_cannot_set_or_keep_it() {
        let pane = HashMap::from([(ZSH_SENTINEL.to_owned(), "/evil".to_owned())]);
        let cmd = spawn_env(Shell::Zsh, zsh_builder(Some("/home/u/zdot")), Some(&pane));
        assert_eq!(env_of(&cmd, ZSH_SENTINEL).as_deref(), Some("/home/u/zdot"));
        let cmd = spawn_env(Shell::Zsh, zsh_builder(None), Some(&pane));
        assert_eq!(env_of(&cmd, ZSH_SENTINEL), None);
    }

    #[cfg(unix)]
    #[test]
    fn zsh_keeps_a_zdotdir_that_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;

        let raw = OsStr::from_bytes(b"/home/\xff/zdot");
        let mut cmd = CommandBuilder::new_default_prog();
        cmd.env("ZDOTDIR", raw);
        let cmd = spawn_env(Shell::Zsh, cmd, None);
        assert_eq!(cmd.get_env(ZSH_SENTINEL), Some(raw));
    }

    #[test]
    fn fish_saves_the_builders_xdg_data_dirs_and_prepends_the_resources() {
        for (before, saved, full) in [
            (
                Some("/home/u/share:/usr/share"),
                Some("/home/u/share:/usr/share"),
                "/tmp/freminal-resources:/home/u/share:/usr/share",
            ),
            (
                Some(""),
                Some(""),
                "/tmp/freminal-resources:/usr/local/share:/usr/share",
            ),
            (
                None,
                None,
                "/tmp/freminal-resources:/usr/local/share:/usr/share",
            ),
        ] {
            let mut cmd = fish_builder(before);
            cmd.env(FISH_SAVED_SENTINEL, "stale");
            let cmd = spawn_env(Shell::Fish, cmd, None);
            assert_eq!(env_of(&cmd, FISH_SAVED_SENTINEL).as_deref(), saved);
            assert_eq!(
                env_of(&cmd, FISH_DIR_SENTINEL).as_deref(),
                Some(SPAWN_RESOURCES)
            );
            assert_eq!(env_of(&cmd, "XDG_DATA_DIRS").as_deref(), Some(full));
        }
    }

    #[test]
    fn fish_pane_xdg_data_dirs_wins_and_is_saved_without_replacing_the_injected_one() {
        let pane = HashMap::from([("XDG_DATA_DIRS".to_owned(), "/pane/share".to_owned())]);
        let cmd = spawn_env(
            Shell::Fish,
            fish_builder(Some("/home/u/share")),
            Some(&pane),
        );
        assert_eq!(
            env_of(&cmd, FISH_SAVED_SENTINEL).as_deref(),
            Some("/pane/share")
        );
        assert_eq!(
            env_of(&cmd, "XDG_DATA_DIRS").as_deref(),
            Some("/tmp/freminal-resources:/pane/share")
        );

        let pane = HashMap::from([("XDG_DATA_DIRS".to_owned(), String::new())]);
        let cmd = spawn_env(
            Shell::Fish,
            fish_builder(Some("/home/u/share")),
            Some(&pane),
        );
        assert_eq!(env_of(&cmd, FISH_SAVED_SENTINEL).as_deref(), Some(""));
        assert_eq!(
            env_of(&cmd, "XDG_DATA_DIRS").as_deref(),
            Some("/tmp/freminal-resources:/usr/local/share:/usr/share")
        );
    }

    #[test]
    fn fish_pane_env_naming_a_sentinel_cannot_set_or_keep_it() {
        let pane = HashMap::from([
            (FISH_DIR_SENTINEL.to_owned(), "/evil".to_owned()),
            (FISH_SAVED_SENTINEL.to_owned(), "/evil".to_owned()),
        ]);
        let cmd = spawn_env(
            Shell::Fish,
            fish_builder(Some("/home/u/share")),
            Some(&pane),
        );
        assert_eq!(
            env_of(&cmd, FISH_DIR_SENTINEL).as_deref(),
            Some(SPAWN_RESOURCES)
        );
        assert_eq!(
            env_of(&cmd, FISH_SAVED_SENTINEL).as_deref(),
            Some("/home/u/share")
        );
        let cmd = spawn_env(Shell::Fish, fish_builder(None), Some(&pane));
        assert_eq!(env_of(&cmd, FISH_SAVED_SENTINEL), None);
    }

    #[cfg(unix)]
    #[test]
    fn fish_keeps_an_xdg_data_dirs_that_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;

        let raw = OsStr::from_bytes(b"/home/\xff/share");
        let mut cmd = CommandBuilder::new_default_prog();
        cmd.env("XDG_DATA_DIRS", raw);
        let cmd = spawn_env(Shell::Fish, cmd, None);
        assert_eq!(cmd.get_env(FISH_SAVED_SENTINEL), Some(raw));
        assert_eq!(
            cmd.get_env("XDG_DATA_DIRS"),
            Some(OsStr::from_bytes(
                b"/tmp/freminal-resources:/home/\xff/share"
            ))
        );
    }
}

/// Real-PTY integration tests for the event-driven echo-off detection.
///
/// These spawn an actual shell via [`run_terminal`], so they are Unix-only
/// (Windows `ConPTY` has no termios). They assert the reader-thread,
/// output-triggered termios check (which replaced the old 100 ms writer-thread
/// poll) flips `echo_off` when a child disables `ECHO` while keeping `ICANON`,
/// and that resize still reaches the child after the re-architecture.
///
/// Every child starts in `/`: with no working directory it would start in
/// `$HOME`, which does not exist in a build sandbox, and the spawn would fail.
#[cfg(all(test, unix))]
mod echo_off_event_driven_tests {
    use super::{PtySpawnConfig, PtyWrite, ReplyQueue, RunTerminalResult, run_terminal};
    use crate::io::{ChildExitStatus, PtyRead, SudoTerminfo, TermProgramEnv};
    use freminal_common::{pty_write::FreminalTerminalSize, term_name::TermName};
    use nix::errno::Errno;
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    const fn small_size() -> FreminalTerminalSize {
        FreminalTerminalSize {
            width: 80,
            height: 24,
            pixel_width: 0,
            pixel_height: 0,
        }
    }

    // The PTY child a test spawned, killed and reaped before the test returns.
    //
    // Dropping a `run_terminal` result does not stop the child, so a test that
    // leaves it running leaves a process behind until the whole test run
    // exits. `kill_and_reap` ends the child and then proves it is gone; the
    // `Drop` impl covers a test that panics first, so a failed assertion does
    // not leak the child either.
    //
    // The child must be the process `run_terminal` spawned, not a grandchild
    // of it: the commands the tests use end in `exec sleep`, so the shell is
    // replaced by the sleeper and the pid this signals is the sleeper's.
    struct SpawnedChild {
        pid: Pid,
        exit_rx: crossbeam_channel::Receiver<ChildExitStatus>,
        reaped: bool,
    }

    impl SpawnedChild {
        fn of(result: &RunTerminalResult) -> Self {
            let Some(raw) = result.child_pid else {
                panic!("run_terminal must report the child pid");
            };
            let Ok(raw) = i32::try_from(raw) else {
                panic!("pid {raw} does not fit an i32");
            };
            Self {
                pid: Pid::from_raw(raw),
                exit_rx: result.child_exit_rx.clone(),
                reaped: false,
            }
        }

        // SIGKILL the child, wait for the watcher thread's `child.wait()` to
        // reap it (it signals `child_exit_rx` once `wait` returns), then check
        // the pid no longer names a process: signal 0 to a reaped pid fails
        // with `ESRCH`. The wait is an upper bound, not a pause.
        fn kill_and_reap(mut self) {
            self.reaped = true;
            match kill(self.pid, Signal::SIGKILL) {
                Ok(()) | Err(Errno::ESRCH) => {}
                Err(e) => panic!("failed to signal the child: {e}"),
            }
            assert!(
                self.exit_rx.recv_timeout(Duration::from_secs(10)).is_ok(),
                "the child must be reaped after SIGKILL"
            );
            assert_eq!(
                kill(self.pid, None),
                Err(Errno::ESRCH),
                "no process may remain at the child's pid"
            );
        }
    }

    impl Drop for SpawnedChild {
        fn drop(&mut self) {
            if !self.reaped {
                // Best effort on the panic path: ending the child is what
                // matters, and the watcher thread reaps it.
                let _ = kill(self.pid, Signal::SIGKILL);
            }
        }
    }

    // Drain PtyRead bytes until either `deadline` passes or `pred(echo_off)`
    // holds. Returns the final observed value. Draining the read channel keeps
    // the reader thread from blocking on a full channel, so its per-burst
    // termios check keeps running.
    fn wait_for_echo_off(
        send_rx: &crossbeam_channel::Receiver<PtyRead>,
        echo_off: &std::sync::Arc<std::sync::atomic::AtomicBool>,
        want: bool,
        deadline: Instant,
    ) -> bool {
        loop {
            // Drain any pending output (each burst drives a termios check on
            // the reader thread).
            while send_rx.try_recv().is_ok() {}
            let current = echo_off.load(Ordering::Relaxed);
            if current == want {
                return current;
            }
            if Instant::now() >= deadline {
                return current;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn echo_off_flips_true_when_child_disables_echo_keeps_icanon() {
        let (_write_tx, write_rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let (_reply_tx, reply_rx) = crossbeam_channel::bounded::<PtyWrite>(1);
        let (send_tx, send_rx) = crossbeam_channel::unbounded::<PtyRead>();

        // `stty -echo icanon` sets the password-prompt shape (!ECHO && ICANON),
        // then `printf x` produces a read burst that triggers the reader
        // thread's termios check, then `exec sleep` holds the pty open (`exec`
        // so the sleeper is the spawned process itself, see `SpawnedChild`).
        let spawn_cfg = PtySpawnConfig {
            command: Some((
                String::from("/bin/sh"),
                vec![
                    String::from("-c"),
                    String::from("stty -echo icanon 2>/dev/null; printf x; exec sleep 30"),
                ],
            )),
            shell: None,
            cwd: Some(std::path::Path::new("/")),
            extra_env: None,
            term: &TermName::default(),
            term_program: TermProgramEnv::Omit,
            sudo_terminfo: SudoTerminfo::Unchanged,
        };

        let result = run_terminal(
            write_rx,
            ReplyQueue {
                rx: reply_rx,
                queued_bytes: Arc::new(AtomicUsize::new(0)),
                pending_resize: Arc::new(arc_swap::ArcSwapOption::const_empty()),
            },
            send_tx,
            spawn_cfg,
            None,
            &small_size(),
            0,
        )
        .expect("run_terminal");

        let child = SpawnedChild::of(&result);
        let deadline = Instant::now() + Duration::from_secs(10);
        let observed = wait_for_echo_off(&send_rx, &result.echo_off, true, deadline);
        child.kill_and_reap();
        assert!(
            observed,
            "echo_off should flip to true after the child disables ECHO and \
             produces output (event-driven reader-thread check)"
        );
    }

    // One spawn of a child that sets the password-prompt shape *before*
    // printing a marker byte, so every burst carrying the marker is produced
    // under `!ECHO && ICANON`. Samples the flag the instant that burst reaches
    // the consumer and returns it.
    //
    // The receiver spins on `try_recv` rather than parking in `recv`: a parked
    // receiver wakes microseconds after the send, long enough for a reader
    // that stores *after* announcing to win the race and hide the defect. The
    // deadline is a generous upper bound only.
    fn echo_off_when_marker_burst_arrives() -> bool {
        let (_write_tx, write_rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let (_reply_tx, reply_rx) = crossbeam_channel::bounded::<PtyWrite>(1);
        let (send_tx, send_rx) = crossbeam_channel::unbounded::<PtyRead>();

        let spawn_cfg = PtySpawnConfig {
            command: Some((
                String::from("/bin/sh"),
                vec![
                    String::from("-c"),
                    // `exec` makes the sleeper the spawned process itself, so
                    // killing the pid ends it (see `SpawnedChild`). The marker
                    // is printed at once; the test kills the child as soon as
                    // it has been read, and the sleep is only a backstop.
                    String::from("stty -echo icanon 2>/dev/null; printf x; exec sleep 30"),
                ],
            )),
            shell: None,
            cwd: Some(std::path::Path::new("/")),
            extra_env: None,
            term: &TermName::default(),
            term_program: TermProgramEnv::Omit,
            sudo_terminfo: SudoTerminfo::Unchanged,
        };

        let Ok(result) = run_terminal(
            write_rx,
            ReplyQueue {
                rx: reply_rx,
                queued_bytes: Arc::new(AtomicUsize::new(0)),
                pending_resize: Arc::new(arc_swap::ArcSwapOption::const_empty()),
            },
            send_tx,
            spawn_cfg,
            None,
            &small_size(),
            0,
        ) else {
            panic!("run_terminal failed to spawn the child");
        };

        let child = SpawnedChild::of(&result);
        let deadline = Instant::now() + Duration::from_secs(10);
        let echo_off = loop {
            match send_rx.try_recv() {
                Ok(read) if read.buf.contains(&b'x') => {
                    break result.echo_off.load(Ordering::Relaxed);
                }
                Ok(_) | Err(crossbeam_channel::TryRecvError::Empty) => {
                    assert!(
                        Instant::now() < deadline,
                        "the marker burst must arrive before the deadline"
                    );
                    std::hint::spin_loop();
                }
                Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    panic!("the read channel closed before the marker burst arrived");
                }
            }
        };
        child.kill_and_reap();
        echo_off
    }

    // The flag must already reflect the termios read for a burst by the time
    // that burst's `PtyRead` reaches the consumer. With the store ordered
    // before the send this holds on every run; a reader that announced first
    // loses the race only some of the time, so the scenario is repeated to
    // make that regression show up reliably.
    #[test]
    fn echo_off_is_stored_before_the_read_is_announced() {
        const ATTEMPTS: usize = 30;
        for attempt in 0..ATTEMPTS {
            assert!(
                echo_off_when_marker_burst_arrives(),
                "attempt {attempt}: echo_off must already be true when the \
                 burst produced under !ECHO && ICANON is delivered"
            );
        }
    }

    #[test]
    fn echo_off_stays_false_in_normal_cooked_mode() {
        let (_write_tx, write_rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let (_reply_tx, reply_rx) = crossbeam_channel::bounded::<PtyWrite>(1);
        let (send_tx, send_rx) = crossbeam_channel::unbounded::<PtyRead>();

        // Normal cooked mode (ECHO + ICANON both set) must NOT be flagged as a
        // password prompt. Emit output to drive several reader-thread checks.
        let spawn_cfg = PtySpawnConfig {
            command: Some((
                String::from("/bin/sh"),
                vec![
                    String::from("-c"),
                    // `exec` so the sleeper is the spawned process itself and
                    // killing the pid ends it (see `SpawnedChild`).
                    String::from("printf 'hello\\n'; exec sleep 30"),
                ],
            )),
            shell: None,
            cwd: Some(std::path::Path::new("/")),
            extra_env: None,
            term: &TermName::default(),
            term_program: TermProgramEnv::Omit,
            sudo_terminfo: SudoTerminfo::Unchanged,
        };

        let result = run_terminal(
            write_rx,
            ReplyQueue {
                rx: reply_rx,
                queued_bytes: Arc::new(AtomicUsize::new(0)),
                pending_resize: Arc::new(arc_swap::ArcSwapOption::const_empty()),
            },
            send_tx,
            spawn_cfg,
            None,
            &small_size(),
            0,
        )
        .expect("run_terminal");

        let child = SpawnedChild::of(&result);

        // Give the reader thread ample time / bursts to (not) set the flag.
        let deadline = Instant::now() + Duration::from_secs(2);
        let observed = wait_for_echo_off(&send_rx, &result.echo_off, true, deadline);
        child.kill_and_reap();
        assert!(
            !observed,
            "echo_off must stay false in normal cooked mode (ECHO + ICANON set)"
        );
    }

    #[test]
    fn resize_then_write_still_reaches_child_after_rearchitecture() {
        let (write_tx, write_rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let (_reply_tx, reply_rx) = crossbeam_channel::bounded::<PtyWrite>(1);
        let (send_tx, send_rx) = crossbeam_channel::unbounded::<PtyRead>();

        // `cat` echoes back whatever is written to it. The writer thread now
        // owns `master` and handles BOTH `Resize` (via `master.resize()`) and
        // `Write` in one drain loop. This test interleaves a resize before a
        // write and asserts the write still round-trips — proving the resize
        // did not break or stall the writer loop after the re-architecture
        // (resize deliberately stayed on the writer thread, not the reader).
        let spawn_cfg = PtySpawnConfig {
            command: Some((
                String::from("/bin/sh"),
                vec![String::from("-c"), String::from("exec cat")],
            )),
            shell: None,
            cwd: Some(std::path::Path::new("/")),
            extra_env: None,
            term: &TermName::default(),
            term_program: TermProgramEnv::Omit,
            sudo_terminfo: SudoTerminfo::Unchanged,
        };

        // Keep the result bound so its channels/handles live for the whole
        // test; the writer/reader threads must stay alive. `cat` is the
        // spawned process itself (`exec`), so the guard signals it directly.
        let result = run_terminal(
            write_rx,
            ReplyQueue {
                rx: reply_rx,
                queued_bytes: Arc::new(AtomicUsize::new(0)),
                pending_resize: Arc::new(arc_swap::ArcSwapOption::const_empty()),
            },
            send_tx,
            spawn_cfg,
            None,
            &small_size(),
            0,
        )
        .expect("run_terminal");
        let child = SpawnedChild::of(&result);

        // Interleave a resize (must be accepted by the writer's drain loop)
        // followed by a write that `cat` will echo back.
        write_tx
            .send(PtyWrite::Resize(FreminalTerminalSize {
                width: 100,
                height: 40,
                pixel_width: 0,
                pixel_height: 0,
            }))
            .expect("send resize");
        write_tx
            .send(PtyWrite::Write(b"freminal-roundtrip\n".to_vec()))
            .expect("send write");

        let mut collected: Vec<u8> = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_echo = false;
        while Instant::now() < deadline && !saw_echo {
            while let Ok(read) = send_rx.try_recv() {
                collected.extend_from_slice(&read.buf);
            }
            if collected
                .windows(b"freminal-roundtrip".len())
                .any(|w| w == b"freminal-roundtrip")
            {
                saw_echo = true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        child.kill_and_reap();
        assert!(
            saw_echo,
            "a write following a resize must still round-trip through the \
             writer thread; collected output was {:?}",
            String::from_utf8_lossy(&collected)
        );
    }
}

/// Tests of [`run_writer_loop`], the two-channel PTY writer loop. They need no PTY: the loop takes a closure as its
/// sink, and the tests gate that closure with channels, never with sleeps.
#[cfg(test)]
mod writer_loop_tests {
    use super::{PtyWrite, ReplyQueue, run_writer_loop};
    use crate::interface::{MAX_QUEUED_REPLY_BYTES, REPLY_QUEUE_CAPACITY};
    use crate::terminal_handler::TerminalHandler;
    use crossbeam_channel::{bounded, unbounded};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn payload(msg: &PtyWrite) -> Vec<u8> {
        match msg {
            PtyWrite::Write(bytes) => bytes.clone(),
            PtyWrite::Resize(_) => b"<resize>".to_vec(),
            PtyWrite::ApplyPendingResize => b"<marker>".to_vec(),
        }
    }

    /// A reply flood against a blocked sink stays within the reply queue
    /// capacity, drops the excess, and a keystroke sent while blocked is
    /// written before every queued reply once the sink unblocks.
    #[test]
    fn blocked_sink_bounds_reply_queue_and_user_input_goes_first() {
        const FLOOD: usize = 10_000;

        let (user_tx, user_rx) = unbounded::<PtyWrite>();
        let (reply_tx, reply_rx) = bounded::<PtyWrite>(REPLY_QUEUE_CAPACITY);
        let (started_tx, started_rx) = unbounded::<()>();
        let (release_tx, release_rx) = unbounded::<()>();
        let (written_tx, written_rx) = unbounded::<Vec<u8>>();

        let mut handler = TerminalHandler::new(80, 24);
        handler.set_write_tx(reply_tx);

        // The first reply is what the writer picks up and blocks on.
        handler.write_csi_response("first");

        let loop_replies = ReplyQueue {
            rx: reply_rx.clone(),
            queued_bytes: Arc::new(AtomicUsize::new(0)),
            pending_resize: Arc::new(arc_swap::ArcSwapOption::const_empty()),
        };
        let writer = std::thread::spawn(move || {
            let mut first = true;
            run_writer_loop(&user_rx, &loop_replies, |msg| {
                if first {
                    first = false;
                    started_tx.send(()).expect("signal blocked sink");
                    // Block exactly like a `write_all` on an unread tty.
                    release_rx.recv().expect("release the sink");
                }
                written_tx.send(payload(msg)).expect("record write");
            });
        });

        started_rx.recv().expect("writer picked up the first reply");
        assert_eq!(reply_rx.len(), 0, "the writer owns the first reply now");

        for _ in 0..FLOOD {
            handler.write_csi_response("flood");
            assert!(
                reply_rx.len() <= REPLY_QUEUE_CAPACITY,
                "reply queue exceeded its capacity"
            );
        }
        assert_eq!(reply_rx.len(), REPLY_QUEUE_CAPACITY);
        assert_eq!(
            handler.dropped_replies(),
            u64::try_from(FLOOD - REPLY_QUEUE_CAPACITY).expect("fits in u64"),
        );

        // A keystroke sent while the sink is blocked must not queue behind the
        // replies.
        user_tx
            .send(PtyWrite::Write(b"key".to_vec()))
            .expect("send user input");

        release_tx.send(()).expect("release");
        drop(user_tx);
        writer
            .join()
            .expect("writer loop exits when user channel closes");

        let written: Vec<Vec<u8>> = written_rx.try_iter().collect();
        assert_eq!(
            written[0],
            b"\x1b[first".to_vec(),
            "blocked write finishes first"
        );
        assert_eq!(
            written[1],
            b"key".to_vec(),
            "user input precedes queued replies"
        );
        assert_eq!(
            written.len(),
            2 + REPLY_QUEUE_CAPACITY,
            "every reply that fit in the queue is written after the keystroke"
        );
        assert!(written[2..].iter().all(|w| w == b"\x1b[flood"));
    }

    /// A `PtyWrite::ApplyPendingResize` marker applies the latest size in the
    /// pending-resize slot, and a second marker with the slot already taken is
    /// a no-op.
    #[test]
    fn pending_resize_marker_applies_latest_size_once() {
        use freminal_common::pty_write::FreminalTerminalSize;

        let (user_tx, user_rx) = unbounded::<PtyWrite>();
        let (_reply_tx, reply_rx) = bounded::<PtyWrite>(REPLY_QUEUE_CAPACITY);
        let (applied_tx, applied_rx) = unbounded::<usize>();
        let pending_resize = Arc::new(arc_swap::ArcSwapOption::const_empty());

        // Two requests land before the writer runs; the second replaces the
        // first, and two markers are queued (the most the handler can queue).
        for width in [80_usize, 132] {
            pending_resize.store(Some(Arc::new(FreminalTerminalSize {
                width,
                height: 24,
                pixel_width: 0,
                pixel_height: 0,
            })));
        }
        user_tx
            .send(PtyWrite::ApplyPendingResize)
            .expect("marker 1");
        user_tx
            .send(PtyWrite::ApplyPendingResize)
            .expect("marker 2");
        drop(user_tx);

        let replies = ReplyQueue {
            rx: reply_rx,
            queued_bytes: Arc::new(AtomicUsize::new(0)),
            pending_resize: Arc::clone(&pending_resize),
        };
        // The loop returns once the user channel is drained and disconnected.
        run_writer_loop(&user_rx, &replies, |msg| match msg {
            PtyWrite::Resize(size) => applied_tx.send(size.width).expect("record resize"),
            PtyWrite::Write(_) | PtyWrite::ApplyPendingResize => {
                panic!("only a resolved Resize may reach the sink")
            }
        });

        let applied: Vec<usize> = applied_rx.try_iter().collect();
        assert_eq!(applied, vec![132], "latest size applied exactly once");
        assert!(pending_resize.load().is_none(), "the slot was taken");
    }

    /// A disconnected reply channel must neither end the loop nor make it spin;
    /// user writes still flow, and the loop still ends on user disconnect.
    #[test]
    fn disconnected_reply_channel_does_not_end_the_loop() {
        let (user_tx, user_rx) = unbounded::<PtyWrite>();
        let (reply_tx, reply_rx) = bounded::<PtyWrite>(REPLY_QUEUE_CAPACITY);
        let (written_tx, written_rx) = unbounded::<Vec<u8>>();

        drop(reply_tx);
        let replies = ReplyQueue {
            rx: reply_rx,
            queued_bytes: Arc::new(AtomicUsize::new(0)),
            pending_resize: Arc::new(arc_swap::ArcSwapOption::const_empty()),
        };
        let writer = std::thread::spawn(move || {
            run_writer_loop(&user_rx, &replies, |msg| {
                written_tx.send(payload(msg)).expect("record write");
            });
        });

        user_tx.send(PtyWrite::Write(b"a".to_vec())).expect("send");
        // Receiving the write proves the loop survived the closed reply side.
        assert_eq!(written_rx.recv().expect("first write"), b"a".to_vec());
        user_tx.send(PtyWrite::Write(b"b".to_vec())).expect("send");
        assert_eq!(written_rx.recv().expect("second write"), b"b".to_vec());

        drop(user_tx);
        writer
            .join()
            .expect("loop ends when the user channel closes");
    }

    /// Replies queued with no user traffic are still written (the reply arm of
    /// the select is live), and the loop ends when the user channel closes.
    #[test]
    fn replies_are_written_without_user_traffic() {
        let (user_tx, user_rx) = unbounded::<PtyWrite>();
        let (reply_tx, reply_rx) = bounded::<PtyWrite>(REPLY_QUEUE_CAPACITY);
        let (written_tx, written_rx) = unbounded::<Vec<u8>>();

        let replies = ReplyQueue {
            rx: reply_rx,
            queued_bytes: Arc::new(AtomicUsize::new(0)),
            pending_resize: Arc::new(arc_swap::ArcSwapOption::const_empty()),
        };
        let writer = std::thread::spawn(move || {
            run_writer_loop(&user_rx, &replies, |msg| {
                written_tx.send(payload(msg)).expect("record write");
            });
        });

        reply_tx
            .send(PtyWrite::Write(b"reply".to_vec()))
            .expect("send reply");
        assert_eq!(written_rx.recv().expect("reply written"), b"reply".to_vec());

        drop(user_tx);
        writer
            .join()
            .expect("loop ends when the user channel closes");
    }

    /// The writer releases a reply's bytes from the shared counter after it has
    /// written the reply, and a user-channel message never touches the counter.
    #[test]
    fn writer_releases_reply_bytes_and_ignores_user_messages() {
        let (user_tx, user_rx) = unbounded::<PtyWrite>();
        let (reply_tx, reply_rx) = bounded::<PtyWrite>(REPLY_QUEUE_CAPACITY);
        let (written_tx, written_rx) = unbounded::<Vec<u8>>();
        let queued_bytes = Arc::new(AtomicUsize::new(0));

        // Queue three replies, accounting for them as the handler would.
        for reply in [&b"aaaa"[..], &b"bb"[..], &b"cccccc"[..]] {
            queued_bytes.fetch_add(reply.len(), Ordering::Relaxed);
            reply_tx
                .send(PtyWrite::Write(reply.to_vec()))
                .expect("send reply");
        }
        assert_eq!(queued_bytes.load(Ordering::Relaxed), 12);

        // A user message of unrelated size must leave the counter alone.
        user_tx
            .send(PtyWrite::Write(vec![b'u'; 100]))
            .expect("send user input");

        let replies = ReplyQueue {
            rx: reply_rx,
            queued_bytes: Arc::clone(&queued_bytes),
            pending_resize: Arc::new(arc_swap::ArcSwapOption::const_empty()),
        };
        let writer = std::thread::spawn(move || {
            run_writer_loop(&user_rx, &replies, |msg| {
                written_tx.send(payload(msg)).expect("record write");
            });
        });

        // Four writes: the user message and the three replies.
        for _ in 0..4 {
            written_rx.recv().expect("write recorded");
        }
        drop(user_tx);
        writer
            .join()
            .expect("writer loop exits when user channel closes");

        assert_eq!(
            queued_bytes.load(Ordering::Relaxed),
            0,
            "every reply byte released; the user message's 100 bytes untouched"
        );
    }

    /// A release larger than the counter (a mismatch) saturates at zero
    /// instead of wrapping around to a huge value.
    #[test]
    fn release_saturates_at_zero() {
        let queued_bytes = AtomicUsize::new(3);
        super::release_reply_bytes(&queued_bytes, &PtyWrite::Write(vec![0; 10]));
        assert_eq!(queued_bytes.load(Ordering::Relaxed), 0);
        super::release_reply_bytes(&queued_bytes, &PtyWrite::Write(vec![0; 10]));
        assert_eq!(queued_bytes.load(Ordering::Relaxed), 0);
    }

    /// End to end with the handler: while the writer is blocked, the handler's
    /// byte budget refuses a reply past the budget; once the writer finishes,
    /// the counter is back to zero and replies are accepted again.
    #[test]
    fn handler_budget_and_writer_release_round_trip() {
        let (user_tx, user_rx) = unbounded::<PtyWrite>();
        let (reply_tx, reply_rx) = bounded::<PtyWrite>(REPLY_QUEUE_CAPACITY);
        let (started_tx, started_rx) = unbounded::<()>();
        let (release_tx, release_rx) = unbounded::<()>();
        let queued_bytes = Arc::new(AtomicUsize::new(0));

        let mut handler = TerminalHandler::new(80, 24);
        handler.set_write_tx(reply_tx);
        handler.set_reply_budget(Arc::clone(&queued_bytes));

        let replies = ReplyQueue {
            rx: reply_rx,
            queued_bytes: Arc::clone(&queued_bytes),
            pending_resize: Arc::new(arc_swap::ArcSwapOption::const_empty()),
        };
        let writer = std::thread::spawn(move || {
            let mut first = true;
            run_writer_loop(&user_rx, &replies, |_msg| {
                if first {
                    first = false;
                    started_tx.send(()).expect("signal blocked sink");
                    release_rx.recv().expect("release the sink");
                }
            });
        });

        // The writer takes the first reply and blocks on it; its bytes stay
        // counted while it is held.
        handler.write_csi_response("first");
        started_rx.recv().expect("writer picked up the first reply");
        assert_eq!(queued_bytes.load(Ordering::Relaxed), 7);

        // Fill the budget with one big reply, then be refused another.
        let big = "x".repeat(MAX_QUEUED_REPLY_BYTES - 7 - 2);
        handler.write_csi_response(&big);
        assert_eq!(queued_bytes.load(Ordering::Relaxed), MAX_QUEUED_REPLY_BYTES);
        handler.write_csi_response("refused");
        assert_eq!(handler.dropped_replies(), 1);
        assert_eq!(queued_bytes.load(Ordering::Relaxed), MAX_QUEUED_REPLY_BYTES);

        release_tx.send(()).expect("release");
        // Dropping the user sender ends the loop once both queues are drained.
        drop(user_tx);
        writer.join().expect("writer loop exits");

        assert_eq!(queued_bytes.load(Ordering::Relaxed), 0);
        handler.write_csi_response("accepted again");
        assert_eq!(handler.dropped_replies(), 1);
    }
}

#[cfg(test)]
mod pty_size_tests {
    use super::{
        DEFAULT_HEIGHT, DEFAULT_WIDTH, default_grid_pty_size, pty_size_from_terminal_size,
    };
    use freminal_common::pty_write::FreminalTerminalSize;

    const fn size(
        width: usize,
        height: usize,
        pixel_width: usize,
        pixel_height: usize,
    ) -> FreminalTerminalSize {
        FreminalTerminalSize {
            width,
            height,
            pixel_width,
            pixel_height,
        }
    }

    #[test]
    fn a_fitting_size_converts_exactly() {
        let pty = pty_size_from_terminal_size(&size(80, 24, 720, 408)).unwrap();
        assert_eq!(
            (pty.cols, pty.rows, pty.pixel_width, pty.pixel_height),
            (80, 24, 720, 408)
        );
    }

    #[test]
    fn an_oversize_pixel_width_is_sent_as_unknown_and_keeps_the_grid() {
        let pty = pty_size_from_terminal_size(&size(80, 24, 70_000, 408)).unwrap();
        assert_eq!((pty.cols, pty.rows), (80, 24), "rows and cols still apply");
        assert_eq!(pty.pixel_width, 0, "an unrepresentable width is unknown");
        assert_eq!(pty.pixel_height, 408, "the other axis is unaffected");
    }

    #[test]
    fn an_oversize_pixel_height_is_sent_as_unknown_and_keeps_the_grid() {
        let pty = pty_size_from_terminal_size(&size(80, 24, 720, 70_000)).unwrap();
        assert_eq!((pty.cols, pty.rows), (80, 24));
        assert_eq!((pty.pixel_width, pty.pixel_height), (720, 0));
    }

    #[test]
    fn an_oversize_grid_is_still_refused() {
        assert!(pty_size_from_terminal_size(&size(70_000, 24, 0, 0)).is_err());
        assert!(pty_size_from_terminal_size(&size(80, 70_000, 0, 0)).is_err());
    }

    #[test]
    fn the_default_grid_fallback_keeps_the_implied_cell_size() {
        // 9x17 pixel cells: the fallback is the default grid of cells that size.
        let pty = default_grid_pty_size(&size(70_000, 24, 70_000 * 9, 24 * 17));
        assert_eq!((pty.cols, pty.rows), (DEFAULT_WIDTH, DEFAULT_HEIGHT));
        assert_eq!(pty.pixel_width, 9 * DEFAULT_WIDTH);
        assert_eq!(pty.pixel_height, 17 * DEFAULT_HEIGHT);
    }

    #[test]
    fn the_default_grid_fallback_without_a_cell_size_is_unknown() {
        let pty = default_grid_pty_size(&size(70_000, 24, 0, 0));
        assert_eq!((pty.cols, pty.rows), (DEFAULT_WIDTH, DEFAULT_HEIGHT));
        assert_eq!((pty.pixel_width, pty.pixel_height), (0, 0));
    }
}

/// Real-PTY tests for a shell or command that cannot be started.
///
/// Every child starts in `/` so the directory the child starts in, and so the
/// probe's resolution of a relative program, is deterministic.
#[cfg(all(test, unix))]
mod start_program_failure_tests {
    use super::{PtyInitError, PtySpawnConfig, PtyWrite, ReplyQueue, run_terminal};
    use crate::io::{
        PtyRead, SpawnFailureReason, SpawnedProgramKind, SudoTerminfo, TermProgramEnv,
    };
    use freminal_common::{pty_write::FreminalTerminalSize, term_name::TermName};
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    const fn small_size() -> FreminalTerminalSize {
        FreminalTerminalSize {
            width: 80,
            height: 24,
            pixel_width: 0,
            pixel_height: 0,
        }
    }

    /// Run `run_terminal` for `program` as the command, from `/`, and return
    /// the error it must fail with.
    fn run_failing_command(program: &str) -> PtyInitError {
        let (_write_tx, write_rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let (_reply_tx, reply_rx) = crossbeam_channel::bounded::<PtyWrite>(1);
        let (send_tx, _send_rx) = crossbeam_channel::unbounded::<PtyRead>();

        let spawn_cfg = PtySpawnConfig {
            command: Some((String::from(program), Vec::new())),
            shell: None,
            cwd: Some(std::path::Path::new("/")),
            extra_env: None,
            term: &TermName::default(),
            term_program: TermProgramEnv::Omit,
            sudo_terminfo: SudoTerminfo::Unchanged,
        };

        match run_terminal(
            write_rx,
            ReplyQueue {
                rx: reply_rx,
                queued_bytes: Arc::new(AtomicUsize::new(0)),
                pending_resize: Arc::new(arc_swap::ArcSwapOption::const_empty()),
            },
            send_tx,
            spawn_cfg,
            None,
            &small_size(),
            0,
        ) {
            Ok(result) => {
                drop(result);
                panic!("starting {program:?} should have failed");
            }
            Err(error) => error,
        }
    }

    #[test]
    fn run_terminal_reports_a_command_missing_from_path_by_name() {
        let program = "freminal-nonexistent-program-for-test";
        let error = run_failing_command(program);

        let PtyInitError::StartProgram(failure) = &error else {
            panic!("expected StartProgram, got {error:?}");
        };
        assert_eq!(failure.kind(), SpawnedProgramKind::Command);
        assert_eq!(failure.program(), program);
        assert!(matches!(failure.reason(), SpawnFailureReason::NotInPath));
        let text = error.to_string();
        assert!(text.contains(program), "{text}");
        assert!(text.contains("not found"), "{text}");
        assert!(error.spawn_failure().is_some());
    }

    #[test]
    fn run_terminal_reports_an_absolute_missing_command_as_no_such_file() {
        let program = "/nonexistent-dir-for-test/no-such-program";
        let error = run_failing_command(program);

        let PtyInitError::StartProgram(failure) = &error else {
            panic!("expected StartProgram, got {error:?}");
        };
        assert_eq!(failure.program(), program);
        assert!(matches!(failure.reason(), SpawnFailureReason::NoSuchFile));
    }

    /// A script whose `#!` interpreter does not exist passes every check made
    /// before the fork (it exists and is executable), so only the exec fails.
    /// The error names the script and keeps the operating system's reason.
    #[test]
    fn run_terminal_reports_an_exec_failure_with_the_os_error() {
        use std::os::unix::fs::PermissionsExt;

        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let script = dir.path().join("missing-interpreter.sh");
        // Written by a separate `sh` process, never by this one: a descriptor
        // this process held open for writing could be inherited by a child a
        // concurrent test forks, and the exec below would then fail with
        // `ETXTBSY` instead of the error under test.
        let status = std::process::Command::new("sh")
            .arg("-c")
            .arg(r#"printf '%s\n' "$1" > "$2""#)
            .arg("sh")
            .arg("#!/nonexistent/interpreter-for-freminal-test")
            .arg(&script)
            .status()
            .expect("run sh to write the script");
        assert!(status.success(), "writing the script failed: {status:?}");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("make the script executable");
        let program = script.to_str().expect("a UTF-8 temporary path");

        let error = run_failing_command(program);

        let PtyInitError::StartProgram(failure) = &error else {
            panic!("expected StartProgram, got {error:?}");
        };
        assert_eq!(failure.kind(), SpawnedProgramKind::Command);
        assert_eq!(failure.program(), program);
        let SpawnFailureReason::Os(os_error) = failure.reason() else {
            panic!("expected the OS error, got {:?}", failure.reason());
        };
        assert_eq!(
            os_error.kind(),
            std::io::ErrorKind::NotFound,
            "{os_error:?}"
        );
        let text = error.to_string();
        assert!(text.contains(program), "{text}");
        assert!(text.contains("os error"), "{text}");
    }
}

/// The reader thread's channel to the consumer is bounded, so a consumer that
/// does not receive stalls the reader (and, through the kernel's buffer, the
/// child), and a dropped receiver ends a reader that is blocked that way.
///
/// Every channel here comes from `pty_read_channel`, the constructor
/// production uses. The waits are hang guards, never what a test asserts on.
#[cfg(all(test, unix))]
mod read_backpressure_tests {
    use super::{PtySpawnConfig, PtyWrite, ReplyQueue, run_terminal};
    use crate::io::{
        ChildExitStatus, PTY_READ_QUEUE_CAPACITY, PtyRead, SudoTerminfo, TermProgramEnv,
        pty_read_channel,
    };
    use crossbeam_channel::{Receiver, Sender};
    use freminal_common::{pty_write::FreminalTerminalSize, term_name::TermName};
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    /// How long a test waits for something that must happen before it calls the
    /// run hung.
    const HANG_GUARD: Duration = Duration::from_secs(30);

    /// A child that writes `0`, `1`, `2`, ... one per line, for as long as it
    /// can write.
    const COUNTER: &str = "i=0; while :; do echo $i; i=$((i+1)); done";

    /// Ends the flooding child when the test ends, even if an assertion failed.
    struct KillOnDrop(Pid);

    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = kill(self.0, Signal::SIGKILL);
        }
    }

    /// A flooding child and the ends of its pane's channels.
    struct Flood {
        reads: Receiver<PtyRead>,
        close: Sender<PtyWrite>,
        exit: Receiver<ChildExitStatus>,
        reader_shutdown: Arc<AtomicBool>,
        _guard: KillOnDrop,
    }

    impl Flood {
        /// `None` when the pane cannot be started.
        fn start() -> Option<Self> {
            let (close, write_rx) = crossbeam_channel::unbounded::<PtyWrite>();
            let (_reply_tx, reply_rx) = crossbeam_channel::bounded::<PtyWrite>(1);
            let (send_tx, reads) = pty_read_channel();
            let spawn_cfg = PtySpawnConfig {
                command: Some((
                    String::from("/bin/sh"),
                    vec![String::from("-c"), String::from(COUNTER)],
                )),
                shell: None,
                cwd: Some(std::path::Path::new("/")),
                extra_env: None,
                term: &TermName::default(),
                term_program: TermProgramEnv::Omit,
                sudo_terminfo: SudoTerminfo::Unchanged,
            };
            let result = run_terminal(
                write_rx,
                ReplyQueue {
                    rx: reply_rx,
                    queued_bytes: Arc::new(AtomicUsize::new(0)),
                    pending_resize: Arc::new(arc_swap::ArcSwapOption::const_empty()),
                },
                send_tx,
                spawn_cfg,
                None,
                &FreminalTerminalSize {
                    width: 80,
                    height: 24,
                    pixel_width: 0,
                    pixel_height: 0,
                },
                0,
            )
            .ok()?;
            let raw = result.child_pid?;
            let pid = Pid::from_raw(i32::try_from(raw).ok()?);
            Some(Self {
                reads,
                close,
                exit: result.child_exit_rx,
                reader_shutdown: result.reader_shutdown,
                _guard: KillOnDrop(pid),
            })
        }

        /// Wait until the channel is full, checking after every look that it
        /// never holds more than its bound.
        fn wait_until_full(&self) {
            // The bound is part of the channel itself: an unbounded one has no
            // capacity, whatever it happens to hold when it is looked at.
            assert_eq!(self.reads.capacity(), Some(PTY_READ_QUEUE_CAPACITY));
            let deadline = Instant::now() + HANG_GUARD;
            loop {
                let queued = self.reads.len();
                assert!(queued <= PTY_READ_QUEUE_CAPACITY, "{queued} queued");
                if queued == PTY_READ_QUEUE_CAPACITY {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "the flood never filled the channel"
                );
                std::thread::yield_now();
            }
        }
    }

    /// The whole numbers in `bytes`, in order; a partial last line is left out.
    fn numbers(bytes: &[u8]) -> Vec<u64> {
        let text = String::from_utf8_lossy(bytes);
        let mut lines: Vec<&str> = text.split("\r\n").collect();
        lines.pop();
        lines
            .iter()
            .filter_map(|line| line.trim().parse::<u64>().ok())
            .collect()
    }

    #[test]
    fn a_consumer_that_does_not_receive_leaves_the_flood_at_the_bound_and_loses_nothing() {
        let Some(flood) = Flood::start() else {
            panic!("the flooding pane must start");
        };
        flood.wait_until_full();

        // Take far more than the bound while the child keeps writing: every read
        // arrives, in order, so the channel only made the child wait.
        let mut bytes = Vec::new();
        let deadline = Instant::now() + HANG_GUARD;
        for _ in 0..4 * PTY_READ_QUEUE_CAPACITY {
            let read = flood
                .reads
                .recv_deadline(deadline)
                .expect("the flood goes on once the consumer receives again");
            assert!(flood.reads.len() <= PTY_READ_QUEUE_CAPACITY);
            bytes.extend_from_slice(&read.buf[..read.read_amount]);
        }
        let seen = numbers(&bytes);
        assert!(seen.len() > 100, "{} numbers", seen.len());
        for pair in seen.windows(2) {
            assert_eq!(pair[0] + 1, pair[1], "output went missing");
        }
    }

    #[test]
    fn dropping_the_receiver_ends_a_reader_blocked_on_a_full_channel_and_the_pane_closes() {
        let Some(flood) = Flood::start() else {
            panic!("the flooding pane must start");
        };
        flood.wait_until_full();
        // What the consumer does before it exits: the failed send is then an
        // expected teardown.
        flood.reader_shutdown.store(true, Ordering::Release);
        let Flood {
            reads, close, exit, ..
        } = flood;

        // The pane closes while the reader is blocked in `send` and the
        // receiver is still alive and not receiving. The close wake cannot
        // reach a thread parked there, so the writer thread now waits for it.
        drop(close);
        // The receiver's drop fails the blocked send. The reader then discards
        // until the close wakes it, and the writer thread goes on to hang the
        // child up: the child's end by SIGHUP is how that is seen from outside.
        drop(reads);

        let status = exit.recv_timeout(HANG_GUARD);
        let hung_up = matches!(
            status,
            Ok(ChildExitStatus::Signalled(number)) if Signal::try_from(number) == Ok(Signal::SIGHUP)
        );
        assert!(hung_up, "the child was not hung up: {status:?}");
    }
}
