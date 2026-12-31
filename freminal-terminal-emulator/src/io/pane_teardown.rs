// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Ending a pane's child process when the pane closes.
//!
//! A pane closes when every sender of its write channel is gone, and the PTY
//! writer thread then drops the writer and the master. The reader thread holds
//! its own copy of the master descriptor, so on Unix the writer first wakes the
//! reader, which lets go of its copy, and the master's drop is then normally
//! the last close: the kernel hangs the line up. A child being forked at that
//! moment (another pane spawning) holds a copy of every descriptor until it
//! execs, so the hangup can come that much later; that is harmless. A process
//! still holding the terminal (a job that ignores `SIGHUP` with `trap '' HUP`
//! or `disown -h`) then reads end of file and its writes fail with `EIO`, and
//! the reader thread ends (see `reader_wake`).
//!
//! The kernel signals on that close: `SIGHUP` to the session leader (POSIX,
//! "General Terminal Interface", modem disconnect). Linux also sends `SIGCONT`
//! (`tty_signal_session_leader`); XNU's `ttymodem` sends only `SIGHUP`. On
//! Linux the same pair goes to the terminal's foreground process group once
//! the leader exits (`disassociate_ctty`); XNU sends that group only `SIGHUP`.
//! Freminal then repeats the signals itself, once the line is closed: the
//! foreground group first, when it is not the child's own, then the child,
//! which is skipped if it has already been reaped. A leader such as `su` that
//! blocks `SIGHUP` waits for that group and would never exit. A child that
//! ignores `SIGHUP` is killed after [`HANGUP_GRACE`]. Nothing is ever written
//! into the terminal: a newline written on close completes the line the user
//! was still typing, and the shell would run it.
//!
//! [`ChildTeardown`] is the state the reader, writer and child-watcher threads
//! share so a child's pid is never signalled once it has been reaped, and so
//! the watcher can tell an exit freminal caused from one it did not.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
#[cfg(unix)]
use std::time::Duration;

/// How long a child freminal hung up gets to exit before it is killed.
///
/// Long enough for a shell to save its history (bash does so on `SIGHUP`);
/// the wait runs on the pane's PTY writer thread, never on the GUI thread.
#[cfg(unix)]
pub const HANGUP_GRACE: Duration = Duration::from_secs(5);

/// Whether freminal hung a pane's child up because the pane closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hangup {
    /// Freminal did not hang the child up: it ended on its own, or something
    /// else ended it.
    NotSent,
    /// Freminal hung the child up because its pane, tab or window closed.
    SentOnClose,
}

/// Log how a pane's child ended, using freminal's own reading of the status
/// (`portable-pty` reports a signal death with a made-up exit code of 1). An
/// exit freminal caused by closing the pane is routine and logs at `debug`;
/// any other exit is worth seeing and logs at `info`.
pub fn log_child_exit(status: super::ChildExitStatus, hangup: Hangup) {
    let line = status.status_line();
    match hangup {
        Hangup::SentOnClose => debug!("Child process ended after its pane closed: {line}"),
        Hangup::NotSent => info!("Child process ended: {line}"),
    }
}

/// Where a pane's child is in its life, as far as the teardown is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildStage {
    /// Running, and its terminal output has not ended.
    Running,
    /// The reader saw end of file: every slave descriptor is closed and the
    /// reader thread is about to let go of its master clone, so dropping the
    /// master is a real hangup and freminal sends nothing.
    OutputEnded,
    /// Freminal hung the child up because its pane closed.
    HungUp,
    /// The child-watcher thread has reaped the child.
    Reaped,
}

/// How [`ChildTeardown::hang_up`] ended.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HangupOutcome {
    /// The child had already been reaped or its output had ended; nothing was
    /// sent.
    NotNeeded,
    /// The child was hung up and reaped within the grace period.
    Exited,
    /// The child was still running after the grace period and was sent
    /// `SIGKILL`.
    Killed,
}

/// The teardown state one pane's reader, writer and child-watcher threads
/// share.
#[derive(Debug)]
pub struct ChildTeardown {
    stage: Mutex<ChildStage>,
    reaped: Condvar,
}

impl Default for ChildTeardown {
    fn default() -> Self {
        Self {
            stage: Mutex::new(ChildStage::Running),
            reaped: Condvar::new(),
        }
    }
}

impl ChildTeardown {
    /// The stage, even if a thread panicked while holding the lock: the stage
    /// is a plain value and is never left half-written.
    fn lock(&self) -> MutexGuard<'_, ChildStage> {
        self.stage.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the child-watcher thread has reaped the child. A reader that
    /// cannot be woken when its pane closes keeps draining the terminal until
    /// then.
    #[must_use]
    pub fn child_reaped(&self) -> bool {
        *self.lock() == ChildStage::Reaped
    }

    /// The reader thread saw end of file on the terminal.
    pub fn output_ended(&self) {
        let mut stage = self.lock();
        if *stage == ChildStage::Running {
            *stage = ChildStage::OutputEnded;
        }
    }

    /// The child-watcher thread has reaped the child; returns whether freminal
    /// had hung it up.
    pub fn mark_reaped(&self) -> Hangup {
        let hangup = Self::record_reap(&mut self.lock());
        self.reaped.notify_all();
        hangup
    }

    /// Move to [`ChildStage::Reaped`]; returns whether freminal had hung the
    /// child up.
    fn record_reap(stage: &mut ChildStage) -> Hangup {
        let hangup = if *stage == ChildStage::HungUp {
            Hangup::SentOnClose
        } else {
            Hangup::NotSent
        };
        *stage = ChildStage::Reaped;
        hangup
    }

    /// The child-watcher thread's whole job: wait for the child to exit, reap
    /// it with `reap`, and record the reap. Returns what `reap` returned and
    /// whether freminal had hung the child up.
    ///
    /// Where the platform can wait for an exit without reaping (`waitid` with
    /// `WNOWAIT` on Linux, Android and FreeBSD; a kqueue `NOTE_EXIT` watch on
    /// macOS), the child stays a zombie until `reap` runs under the teardown
    /// lock. A zombie's pid cannot be given to another process, and
    /// [`Self::hang_up`] signals only under that lock and only before the
    /// reap is recorded, so it never signals a freed pid. `exit_seen` runs
    /// between the two steps (a test hook; production passes a no-op).
    ///
    /// On the remaining platforms (Windows, and the BSDs other than FreeBSD)
    /// `reap` blocks until the exit and runs before the lock is taken, so a
    /// pane closing in that instant can signal a pid that was just freed.
    /// `reap` must not run under the lock there: on Windows the child ends
    /// only once the writer thread, which needs the lock, has dropped the
    /// master.
    pub fn wait_and_reap<T>(
        &self,
        child_pid: Option<u32>,
        reap: impl FnOnce() -> T,
        exit_seen: impl FnOnce(),
    ) -> (T, Hangup) {
        if wait_for_exit_without_reaping(child_pid) {
            exit_seen();
            let (reaped, hangup) = {
                let mut stage = self.lock();
                let reaped = reap();
                (reaped, Self::record_reap(&mut stage))
            };
            self.reaped.notify_all();
            return (reaped, hangup);
        }
        let reaped = reap();
        exit_seen();
        (reaped, self.mark_reaped())
    }

    /// Record that the pane closed while the child was still running and its
    /// output had not ended, so its exit is logged as one freminal caused.
    ///
    /// On Windows this is all the writer thread does: dropping the master
    /// closes the pseudoconsole, which ends the processes attached to it.
    #[cfg(not(unix))]
    pub fn pane_closed(&self) {
        let _ = Self::close(&mut self.lock());
    }

    /// Move a running child to [`ChildStage::HungUp`]; `true` when it was
    /// running.
    fn close(stage: &mut ChildStage) -> bool {
        if *stage == ChildStage::Running {
            *stage = ChildStage::HungUp;
            true
        } else {
            false
        }
    }

    /// Wait, releasing the lock, until the child is reaped or `grace` passes.
    #[cfg(unix)]
    fn wait_for_reap<'a>(
        &self,
        stage: MutexGuard<'a, ChildStage>,
        grace: Duration,
    ) -> MutexGuard<'a, ChildStage> {
        self.reaped
            .wait_timeout_while(stage, grace, |stage| *stage != ChildStage::Reaped)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    /// Close the line to the child because its pane closed, hang the child up,
    /// then wait up to `grace` for the child-watcher thread to reap it, and
    /// kill it if it is still running.
    ///
    /// The stage is marked first, so an exit during the close is recorded as
    /// one freminal caused. `close_line` then runs outside the lock: the
    /// reader thread's [`Self::output_ended`] takes the lock, and the close
    /// can be what lets that thread see end of file. Signals go out only if
    /// the child is still not reaped once the line is closed; a child that
    /// ended while the line closed is not signalled.
    ///
    /// `child` is the pid of the process the pane spawned, the session leader
    /// of its terminal. `foreground` is the terminal's foreground process
    /// group, read from the master before it is dropped. It gets `SIGHUP` as
    /// well when it is not the child's own group: a program such as `su` that
    /// blocks `SIGHUP` would otherwise leave the shell it started running.
    /// Each also gets `SIGCONT`, as the kernel pairs the two, so a stopped
    /// process can act on the `SIGHUP`.
    ///
    /// Signals go out under the lock the child-watcher thread holds while it
    /// reaps and records the reap (see [`Self::wait_and_reap`]), so the child
    /// signalled is running or a zombie, never a freed pid, wherever the
    /// platform can wait without reaping (Linux, Android, FreeBSD and macOS).
    /// On the BSDs other than FreeBSD the watcher reaps before it takes the
    /// lock, which leaves an instant in which a just-freed pid can be
    /// signalled.
    ///
    /// The line close sends the kernel's own `SIGHUP` to the leader, which can
    /// exit and be reaped before freminal's signals go out. The signals aimed
    /// at the child's pid (and the later `SIGKILL`) are then skipped, because a
    /// reap frees that pid. The foreground group still gets its `SIGHUP` and
    /// `SIGCONT`: on macOS a leader's exit sends its foreground group only
    /// `SIGHUP` (`proc_exit` in XNU), and `SIGCONT` reaches only an orphaned
    /// group with a stopped member (`orphanpg`), whereas Linux sends both
    /// (`disassociate_ctty`). A stopped foreground group that is not orphaned
    /// would otherwise stay stopped. A process group id is not handed out as a
    /// new pid while the group has members (XNU `forkproc` checks
    /// `pghash_exists_locked`; Linux keeps the group's `struct pid`), and the
    /// child's pid does not pin that id, so signalling the group after a reap
    /// carries the exposure the group signal always had.
    #[cfg(unix)]
    pub fn hang_up(
        &self,
        child: Option<nix::unistd::Pid>,
        foreground: Option<nix::unistd::Pid>,
        grace: Duration,
        close_line: impl FnOnce(),
    ) -> HangupOutcome {
        let running = Self::close(&mut self.lock());
        close_line();
        if !running {
            return HangupOutcome::NotNeeded;
        }
        self.signal_and_wait(self.lock(), child, foreground, grace)
    }

    /// The second half of [`Self::hang_up`], with the lock already taken: the
    /// guard is held while the signals go out and released only while
    /// waiting. A child reaped while the line closed is not signalled, though
    /// the foreground group still is; the wait then returns at once and
    /// reports the child as exited.
    #[cfg(unix)]
    fn signal_and_wait(
        &self,
        stage: MutexGuard<'_, ChildStage>,
        child: Option<nix::unistd::Pid>,
        foreground: Option<nix::unistd::Pid>,
        grace: Duration,
    ) -> HangupOutcome {
        // The group is signalled either way; the child's pid only while it is
        // not reaped.
        send_foreground_hangup(child, foreground);
        if *stage != ChildStage::Reaped {
            send_child_hangup(child);
        }
        kill_unless_reaped(self.wait_for_reap(stage, grace), child, grace)
    }
}

/// Block until the child exits without reaping it, where the platform can
/// (`waitid` with `WNOWAIT`). Returns `false` when it cannot, or the wait
/// failed, and the caller must reap without the guarantee.
#[cfg(any(
    target_os = "android",
    target_os = "freebsd",
    all(target_os = "linux", not(target_env = "uclibc"))
))]
fn wait_for_exit_without_reaping(child_pid: Option<u32>) -> bool {
    use nix::errno::Errno;
    use nix::sys::wait::{Id, WaitPidFlag, waitid};

    let Some(pid) = child_pid.and_then(|pid| i32::try_from(pid).ok()) else {
        return false;
    };
    let pid = nix::unistd::Pid::from_raw(pid);
    loop {
        match waitid(Id::Pid(pid), WaitPidFlag::WEXITED | WaitPidFlag::WNOWAIT) {
            Ok(_) => return true,
            Err(Errno::EINTR) => {}
            Err(e) => {
                debug!("waiting for the child without reaping failed: {e}");
                return false;
            }
        }
    }
}

/// Block until the child exits without reaping it, using a kqueue
/// `EVFILT_PROC` / `NOTE_EXIT` watch on the child's pid. Returns `false` when
/// the watch cannot be set up or fails, and the caller must reap without the
/// guarantee.
///
/// Only this watcher reaps the child, so a process that has already exited is
/// still a zombie and its pid still names it. XNU refuses to attach
/// `EVFILT_PROC` to a process that has exited (a zombie) and answers `ESRCH`,
/// reported either as the call's error or as an `EV_ERROR` event; the code
/// reads that `ESRCH` as "already exited", and its correctness rests on it.
/// A real `NOTE_EXIT` is accepted as well. Were the registration instead to
/// succeed and never fire for a zombie, the wait would hang: the watcher would
/// never report the exit, so the pane would neither close nor hold and the
/// child would stay a zombie. The macOS CI test for a child that exited before
/// the wait covers this.
#[cfg(target_os = "macos")]
fn wait_for_exit_without_reaping(child_pid: Option<u32>) -> bool {
    use conv2::ValueFrom;
    use nix::errno::Errno;
    use nix::sys::event::{EvFlags, EventFilter, FilterFlag, KEvent, Kqueue};

    let Some(ident) = child_pid.and_then(|pid| usize::value_from(pid).ok()) else {
        return false;
    };
    let kq = match Kqueue::new() {
        Ok(kq) => kq,
        Err(e) => {
            debug!("creating a kqueue to wait for the child failed: {e}");
            return false;
        }
    };
    // The error number an `EV_ERROR` event carries in `data`.
    let data_of = |errno: nix::libc::c_int| isize::value_from(errno).ok();
    let esrch = data_of(nix::libc::ESRCH);
    let eintr = data_of(nix::libc::EINTR);
    let mut events = [KEvent::new(
        0,
        EventFilter::EVFILT_PROC,
        EvFlags::empty(),
        FilterFlag::empty(),
        0,
        0,
    )];
    loop {
        let change = KEvent::new(
            ident,
            EventFilter::EVFILT_PROC,
            EvFlags::EV_ADD | EvFlags::EV_ONESHOT,
            FilterFlag::NOTE_EXIT,
            0,
            0,
        );
        match kq.kevent(&[change], &mut events, None) {
            Ok(0) | Err(Errno::EINTR) => {}
            Err(Errno::ESRCH) => return true,
            Err(e) => {
                debug!("waiting for the child with a kqueue failed: {e}");
                return false;
            }
            Ok(_) => {
                let event = &events[0];
                if event.flags().contains(EvFlags::EV_ERROR) {
                    let data = Some(event.data());
                    if data == esrch {
                        return true;
                    }
                    if data == eintr {
                        continue;
                    }
                    debug!(
                        "registering the child with a kqueue failed: errno {}",
                        event.data()
                    );
                    return false;
                }
                if event.fflags().contains(FilterFlag::NOTE_EXIT) {
                    return true;
                }
            }
        }
    }
}

/// This platform cannot wait for an exit without reaping.
#[cfg(not(any(
    target_os = "android",
    target_os = "freebsd",
    target_os = "macos",
    all(target_os = "linux", not(target_env = "uclibc"))
)))]
const fn wait_for_exit_without_reaping(_child_pid: Option<u32>) -> bool {
    false
}

/// Send `SIGHUP` and `SIGCONT` to the foreground process group when it is not
/// the child's own (see the module docs for how this differs from a real
/// hangup). The caller holds the teardown lock.
#[cfg(unix)]
fn send_foreground_hangup(child: Option<nix::unistd::Pid>, foreground: Option<nix::unistd::Pid>) {
    use nix::sys::signal::{Signal, killpg};

    if let Some(group) = foreground
        && group.as_raw() > 1
        && Some(group) != child
    {
        if let Err(e) = killpg(group, Signal::SIGHUP) {
            debug!("SIGHUP to the foreground process group failed: {e}");
        }
        let _ = killpg(group, Signal::SIGCONT);
    }
}

/// Send `SIGHUP` and `SIGCONT` to the child. The caller holds the teardown
/// lock and has seen that the child is not reaped, so its pid is still its own.
#[cfg(unix)]
fn send_child_hangup(child: Option<nix::unistd::Pid>) {
    use nix::sys::signal::{Signal, kill};

    if let Some(pid) = child {
        if let Err(e) = kill(pid, Signal::SIGHUP) {
            debug!("SIGHUP to the child failed: {e}");
        }
        let _ = kill(pid, Signal::SIGCONT);
    }
}

/// After the grace period: report the reap, or send `SIGKILL` to a child that
/// is still running. Takes the guard so the kill goes out before the
/// child-watcher thread can record a reap.
#[cfg(unix)]
fn kill_unless_reaped(
    stage: MutexGuard<'_, ChildStage>,
    child: Option<nix::unistd::Pid>,
    grace: Duration,
) -> HangupOutcome {
    use nix::sys::signal::{Signal, kill};

    if *stage == ChildStage::Reaped {
        return HangupOutcome::Exited;
    }
    if let Some(pid) = child {
        debug!("Child still running {grace:?} after its pane closed; killing it");
        if let Err(e) = kill(pid, Signal::SIGKILL) {
            debug!("SIGKILL to the child failed: {e}");
        }
    }
    drop(stage);
    HangupOutcome::Killed
}

/// Real-PTY tests of closing a pane while its shell is still running.
///
/// They spawn a shell through [`run_terminal`] and tear the pane
/// down the way the PTY consumer thread does when the GUI drops the pane: set
/// the reader shutdown flag, drop the output receiver, drop every write
/// sender. Every child starts in `/` (see the echo-off tests in `pty.rs`).
#[cfg(all(test, unix))]
mod pane_close_tests {
    use crate::io::pty::{PtySpawnConfig, ReplyQueue, RunTerminalResult, run_terminal};
    use crate::io::{ChildExitStatus, PtyRead, PtyWrite, SudoTerminfo, TermProgramEnv};
    use crossbeam_channel::{Receiver, Sender};
    use freminal_common::{pty_write::FreminalTerminalSize, term_name::TermName};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    /// Upper bound on every wait in these tests; never a pause.
    const DEADLINE: Duration = Duration::from_secs(10);

    struct Pane {
        result: RunTerminalResult,
        write_tx: Sender<PtyWrite>,
        reply_tx: Sender<PtyWrite>,
        read_rx: Receiver<PtyRead>,
        output: Vec<u8>,
    }

    impl Pane {
        fn spawn(
            program: &str,
            args: &[&str],
            extra_env: Option<&std::collections::HashMap<String, String>>,
        ) -> Self {
            let (write_tx, write_rx) = crossbeam_channel::unbounded::<PtyWrite>();
            let (reply_tx, reply_rx) = crossbeam_channel::bounded::<PtyWrite>(1);
            let (send_tx, read_rx) = crossbeam_channel::unbounded::<PtyRead>();
            let spawn_cfg = PtySpawnConfig {
                command: Some((
                    String::from(program),
                    args.iter().map(|a| String::from(*a)).collect(),
                )),
                shell: None,
                cwd: Some(std::path::Path::new("/")),
                extra_env,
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
                // Wide enough that the prompt and a long temporary path fit on
                // one line, so readline echoes the typed text verbatim.
                &FreminalTerminalSize {
                    width: 400,
                    height: 24,
                    pixel_width: 0,
                    pixel_height: 0,
                },
                0,
            ) else {
                panic!("run_terminal failed to spawn {program}");
            };
            Self {
                result,
                write_tx,
                reply_tx,
                read_rx,
                output: Vec::new(),
            }
        }

        fn type_text(&self, text: &str) {
            if self
                .write_tx
                .send(PtyWrite::Write(text.as_bytes().to_vec()))
                .is_err()
            {
                panic!("the pane's writer thread is gone");
            }
        }

        /// Read output until it contains `needle` after everything already
        /// matched, or panic at the deadline.
        fn wait_for_output(&mut self, needle: &str) {
            let start = self.output.len();
            let deadline = Instant::now() + DEADLINE;
            loop {
                if self.output[start..]
                    .windows(needle.len())
                    .any(|w| w == needle.as_bytes())
                {
                    return;
                }
                let left = deadline.saturating_duration_since(Instant::now());
                match self.read_rx.recv_timeout(left) {
                    Ok(read) => self.output.extend_from_slice(&read.buf[..read.read_amount]),
                    Err(e) => panic!(
                        "waiting for {needle:?}: {e}; output so far {:?}",
                        String::from_utf8_lossy(&self.output)
                    ),
                }
            }
        }

        /// Read output until the background job has announced `armed` (it
        /// ignores `SIGHUP` from then on) and its pid as `job=<pid>`, and
        /// return the pid. Panics at the deadline.
        fn wait_for_armed_job(&mut self) -> i32 {
            let deadline = Instant::now() + DEADLINE;
            loop {
                let text = String::from_utf8_lossy(&self.output).into_owned();
                if text.contains("armed")
                    && let Some(start) = text.find("job=")
                {
                    let rest = &text[start + "job=".len()..];
                    if let Some(end) = rest.find(|c: char| !c.is_ascii_digit())
                        && let Ok(pid) = rest[..end].parse()
                    {
                        return pid;
                    }
                }
                let left = deadline.saturating_duration_since(Instant::now());
                match self.read_rx.recv_timeout(left) {
                    Ok(read) => self.output.extend_from_slice(&read.buf[..read.read_amount]),
                    Err(e) => panic!("waiting for the job: {e}; output so far {text:?}"),
                }
            }
        }

        /// Wait for the child to end after the pane closed, and kill it if it
        /// is still running at the deadline.
        fn exit_status(result: &RunTerminalResult) -> Option<ChildExitStatus> {
            let status = result.child_exit_rx.recv_timeout(DEADLINE).ok();
            if status.is_none()
                && let Some(pid) = result.child_pid.and_then(|p| i32::try_from(p).ok())
            {
                // Do not leave the shell behind when the assertion fails.
                let _ = nix::sys::signal::kill(
                    nix::unistd::Pid::from_raw(pid),
                    nix::sys::signal::Signal::SIGKILL,
                );
            }
            status
        }

        /// Close the pane the way the PTY consumer thread does when the GUI
        /// drops it, and return how the child ended, or `None` if it was still
        /// running at the deadline.
        fn close(self) -> Option<ChildExitStatus> {
            let Self {
                result,
                write_tx,
                reply_tx,
                read_rx,
                ..
            } = self;
            result.reader_shutdown.store(true, Ordering::Release);
            drop(read_rx);
            drop(write_tx);
            drop(reply_tx);
            Self::exit_status(&result)
        }

        /// Close the pane as [`Self::close`] does, but keep the output
        /// receiver, so the reader's sends keep succeeding and only its own
        /// exit ends the channel.
        fn close_keeping_output(self) -> (Option<ChildExitStatus>, Receiver<PtyRead>) {
            let Self {
                result,
                write_tx,
                reply_tx,
                read_rx,
                ..
            } = self;
            drop(write_tx);
            drop(reply_tx);
            (Self::exit_status(&result), read_rx)
        }
    }

    /// Kills a background job a test started, when dropped armed, so a failing
    /// test leaves nothing behind. If a test fails after the job exited by
    /// itself and its pid was reused, the kill reaches an unrelated process;
    /// that small risk is accepted for tests. The job's process group is
    /// signalled as well: a job that leads a group of its own (under `set -m`)
    /// has children that would otherwise outlive the test. For a job that is
    /// not a group leader the group signal finds nothing.
    struct JobGuard(Option<nix::unistd::Pid>);

    impl JobGuard {
        const fn new(pid: i32) -> Self {
            Self(Some(nix::unistd::Pid::from_raw(pid)))
        }

        /// The job has ended on its own, or has reported and has nothing left
        /// to do but exit. Its pid may be reused, so it must not be signalled.
        const fn disarm(&mut self) {
            self.0 = None;
        }
    }

    impl Drop for JobGuard {
        fn drop(&mut self) {
            if let Some(pid) = self.0 {
                let _ = nix::sys::signal::killpg(pid, nix::sys::signal::Signal::SIGKILL);
                let _ = nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGKILL);
            }
        }
    }

    /// Read one line of a job's report, newline included, without waiting for the
    /// report to end. On macOS a FIFO is a pair of Unix sockets, and a read can
    /// miss the last writer's close and sleep for ever, but not data that
    /// arrives.
    fn read_report_line(report: impl std::io::Read) -> std::io::Result<String> {
        use std::io::BufRead as _;

        let mut line = String::new();
        std::io::BufReader::new(report).read_line(&mut line)?;
        Ok(line)
    }

    // A line typed but not entered must not reach the program as a line when
    // the pane closes. The child reads with echo off, the way `ssh` or `tmux`
    // pass keystrokes on: it writes nothing back, so the pane's reader stays
    // blocked and nothing but freminal's own teardown can end the child.
    // Writing a newline and the end-of-file character into the terminal on
    // close used to hand the program the whole line, and it ran it.
    #[test]
    fn closing_a_pane_does_not_send_the_line_being_typed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("ran");

        let mut pane = Pane::spawn(
            "/bin/sh",
            &[
                "-c",
                "stty -echo; printf 'rea''dy\\n'; IFS= read -r line; eval \"$line\"",
            ],
            None,
        );
        pane.wait_for_output("ready");
        pane.type_text(&format!("touch {}", marker.display()));

        let status = pane.close();

        assert!(status.is_some(), "the child must end when its pane closes");
        assert!(
            !marker.exists(),
            "closing the pane sent the unfinished line to the program"
        );
    }

    // A line typed at the prompt but not entered must not run when the pane
    // closes. Writing a newline and the end-of-file character into the
    // terminal on close used to submit it, so the shell ran the command and
    // only then exited.
    #[test]
    fn closing_a_pane_does_not_run_the_line_being_typed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("ran");

        // bash saves its history on `SIGHUP`; keep it out of the real one.
        let env = std::collections::HashMap::from([
            (String::from("HISTFILE"), String::from("/dev/null")),
            (String::from("HOME"), dir.path().display().to_string()),
        ]);
        let mut pane = Pane::spawn("bash", &["--norc", "--noprofile", "-i"], Some(&env));
        pane.type_text("PS1='rea''dy> '\n");
        pane.wait_for_output("ready> ");
        let typed = format!("touch {}", marker.display());
        pane.type_text(&typed);
        // Readline echoes the line once it has read it, so the shell holds
        // the whole partial line when the pane closes.
        pane.wait_for_output(&typed);

        let status = pane.close();

        assert!(status.is_some(), "the shell must end when its pane closes");
        assert!(
            !marker.exists(),
            "closing the pane ran the unfinished command line"
        );
    }

    // A child that writes to the terminal while it exits must still be able to
    // exit. The line is hung up when the pane closes, so its writes fail with
    // `EIO` instead of filling the terminal's buffer and blocking it.
    #[test]
    fn a_child_writing_while_it_exits_still_exits_after_the_close() {
        let mut pane = Pane::spawn(
            "/bin/sh",
            &[
                "-c",
                "trap 'yes output | head -n 200000; exit 3' HUP; \
                 printf 'rea''dy\\n'; while :; do sleep 0.05; done",
            ],
            None,
        );
        pane.wait_for_output("ready");

        let status = pane.close();

        assert_eq!(status, Some(ChildExitStatus::Exited(3)));
    }

    // Closing the pane must hang its terminal up for a process that ignores
    // `SIGHUP` (`trap '' HUP`, `disown -h`) and still has the terminal open,
    // which no signal ends: its next read returns end of file and its next
    // write fails. The job waits on a FIFO until the pane has closed, then
    // reads the terminal (standard output, which is the terminal's slave: a
    // background job's standard input is `/dev/null`) and writes only after
    // that read has returned. The read blocks until the hangup, which can
    // come later than the pane's close when a concurrently forked child holds
    // a copy of the master until it execs; a write first could land before the
    // hangup. The write runs in a subshell: a shell's `printf` builtin writes
    // through stdio, and macOS's stdio keeps bytes it failed to write in the
    // buffer (glibc drops them), so in the job's own shell the failed `x` would
    // be flushed into the report by the next `printf`.
    #[test]
    fn closing_a_pane_hangs_up_a_job_that_ignores_sighup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let go = dir.path().join("go");
        let report = dir.path().join("report");
        for fifo in [&go, &report] {
            nix::unistd::mkfifo(fifo, nix::sys::stat::Mode::from_bits_truncate(0o600))
                .expect("mkfifo");
        }
        let script = format!(
            "( trap '' HUP; printf 'arm''ed\\n'; IFS= read -r _ < '{go}'; \
               if IFS= read -r _ <&1; then r=line; else r=eof; fi; \
               if ( printf x ) 2>/dev/null; then w=wrote; else w=failed; fi; \
               printf '%s %s\\n' \"$r\" \"$w\" > '{report}' ) & \
             echo job=$!; exec sleep 600",
            go = go.display(),
            report = report.display(),
        );
        let mut pane = Pane::spawn("/bin/sh", &["-c", &script], None);
        let mut job = JobGuard::new(pane.wait_for_armed_job());

        let status = pane.close();
        assert!(status.is_some(), "the child must end when its pane closes");

        let (report_tx, report_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = report_tx.send(std::fs::File::open(&report).and_then(read_report_line));
        });
        std::thread::spawn(move || {
            let _ = std::fs::write(&go, "go\n");
        });
        let Ok(Ok(text)) = report_rx.recv_timeout(DEADLINE) else {
            panic!("the job never reported what the terminal did after the close");
        };
        job.disarm();

        assert_eq!(text, "eof failed\n");
    }

    // The session leader does not trap `SIGHUP`, so the kernel's hangup on the
    // line close ends it, and it can be reaped before freminal's own signals
    // go out. The foreground job, in a process group of its own, then has to
    // get its `SIGHUP` either from freminal or from the kernel, which signals
    // the terminal's old foreground group when the session leader exits.
    // Either way the job's trap runs and reports.
    //
    // The report must not depend on signal timing. The `SIGHUP` that reaches
    // the job's group also ends its `sleep`, and the `SIGCHLD` that follows
    // can interrupt a blocking `open()` of a FIFO: busybox ash installs its
    // handlers without `SA_RESTART` and does not retry an interrupted
    // redirect. So the test opens the FIFO's read end first, the job opens the
    // write end once, before it reports `armed`, and the trap only writes to
    // that descriptor. Both signals can run the trap (the second may already
    // be pending when it starts), so a flag makes it report once. `sleep`
    // runs without the descriptor, so the job holds the only write end.
    #[test]
    fn a_foreground_job_is_hung_up_when_the_session_leader_exits_on_the_kernels_hangup() {
        use std::os::unix::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let report = dir.path().join("report");
        nix::unistd::mkfifo(&report, nix::sys::stat::Mode::from_bits_truncate(0o600))
            .expect("mkfifo");
        // Open the read end without waiting for a writer, then make reads
        // block, so the job's open of the write end never waits.
        let reader = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NONBLOCK)
            .open(&report)
            .expect("open the report FIFO");
        nix::fcntl::fcntl(
            &reader,
            nix::fcntl::FcntlArg::F_SETFL(nix::fcntl::OFlag::empty()),
        )
        .expect("make the report FIFO blocking");
        // `set -m` gives the foreground job its own process group and makes it
        // the terminal's foreground group. The job reports its pid as
        // `job=<pid>` (a group leader's pid is its group id) once its trap is
        // installed and its report descriptor is open.
        let script = format!(
            "set -m; /bin/sh -c \"exec 3>\\\"{report}\\\"; \
             onhup() {{ trap '' HUP; [ -n \\\"\\$hupped\\\" ] && return; hupped=1; \
             printf 'hup\\\\n' >&3; kill \\$!; exit 0; }}; trap onhup HUP; \
             printf 'arm''ed job=%s\\\\n' \\$\\$; sleep 600 3>&- & wait \\$!\"; exit 0",
            report = report.display(),
        );
        let mut pane = Pane::spawn("/bin/sh", &["-c", &script], None);
        let mut job = JobGuard::new(pane.wait_for_armed_job());

        // The report is one line, so the read does not wait for the job's write
        // end to close.
        let (report_tx, report_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = report_tx.send(read_report_line(reader));
        });
        let status = pane.close();
        assert!(status.is_some(), "the child must end when its pane closes");

        let Ok(Ok(text)) = report_rx.recv_timeout(DEADLINE) else {
            panic!("the foreground job neither reported nor ended after the pane closed");
        };
        job.disarm();

        assert_eq!(
            text, "hup\n",
            "the foreground job ended without its hangup trap"
        );
    }

    // A background job that keeps writing after its child exited must neither
    // block nor make the reader give up: once the consumer stops receiving
    // (and has flagged the reader), the reader discards the output, and the
    // job's writes only fail when the pane closes and the line is hung up.
    #[test]
    fn a_job_still_writing_after_its_child_exits_is_hung_up_when_the_pane_closes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let go = dir.path().join("go");
        let report = dir.path().join("report");
        let armed = dir.path().join("armed");
        for fifo in [&go, &report, &armed] {
            nix::unistd::mkfifo(fifo, nix::sys::stat::Mode::from_bits_truncate(0o600))
                .expect("mkfifo");
        }
        // The child leaves only once the job has written `armed`, so the
        // job's first line is already in the terminal when the child exits.
        // Each write to the terminal runs in a subshell, so the `bg` that
        // finally fails stays in that subshell's stdio buffer (macOS keeps
        // unwritten bytes there) instead of reaching the report.
        let script = format!(
            "( trap '' HUP; printf 'arm''ed\\n'; printf 'x\\n' > '{armed}'; \
               IFS= read -r _ < '{go}'; \
               while ( printf bg ) 2>/dev/null; do :; done; \
               printf 'ended\\n' > '{report}' ) & \
             echo job=$!; IFS= read -r _ < '{armed}'; exit 0",
            go = go.display(),
            armed = armed.display(),
            report = report.display(),
        );
        let mut pane = Pane::spawn("/bin/sh", &["-c", &script], None);
        let mut job = JobGuard::new(pane.wait_for_armed_job());

        let Pane {
            result,
            write_tx,
            reply_tx,
            read_rx,
            ..
        } = pane;
        assert_eq!(
            result.child_exit_rx.recv_timeout(DEADLINE),
            Ok(ChildExitStatus::Exited(0)),
            "the child must exit on its own"
        );

        // What the consumer does when it stops receiving.
        result.reader_shutdown.store(true, Ordering::Release);
        drop(read_rx);

        let (report_tx, report_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = report_tx.send(std::fs::File::open(&report).and_then(read_report_line));
        });
        std::thread::spawn(move || {
            let _ = std::fs::write(&go, "go\n");
        });

        // The pane closes: the writer wakes the reader and drops the master.
        drop(write_tx);
        drop(reply_tx);

        let Ok(Ok(text)) = report_rx.recv_timeout(DEADLINE) else {
            panic!("the job was never hung up after the pane closed");
        };
        job.disarm();

        assert_eq!(text, "ended\n");
    }

    // The reader thread must end once its pane closes even when a process
    // that ignores `SIGHUP` still holds the terminal and writes nothing:
    // waiting for the child to write or for every slave descriptor to close
    // would never end.
    #[test]
    fn the_reader_thread_ends_after_the_close_while_a_job_holds_the_terminal() {
        let mut pane = Pane::spawn(
            "/bin/sh",
            &[
                "-c",
                "( trap '' HUP; printf 'arm''ed\\n'; exec sleep 600 ) & echo job=$!; exec sleep 600",
            ],
            None,
        );
        let _job = JobGuard::new(pane.wait_for_armed_job());

        let (status, output) = pane.close_keeping_output();
        assert!(status.is_some(), "the child must end when its pane closes");

        let deadline = Instant::now() + DEADLINE;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match output.recv_timeout(left) {
                Ok(_) => {}
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    panic!("the reader thread was still running after its pane closed");
                }
            }
        }
    }
}

#[cfg(test)]
mod teardown_state_tests {
    use super::{ChildTeardown, Hangup, log_child_exit};
    use crate::io::ChildExitStatus;
    use tracing::Level;

    #[test]
    fn the_exit_log_uses_freminals_reading_of_the_status_at_the_chosen_level() {
        let events = crate::log_capture::capture(|| {
            log_child_exit(ChildExitStatus::Signalled(1), Hangup::SentOnClose);
            log_child_exit(ChildExitStatus::Exited(0), Hangup::NotSent);
        });
        let levels: Vec<Level> = events.iter().map(|(level, _)| *level).collect();
        assert_eq!(levels, vec![Level::DEBUG, Level::INFO]);
        assert!(
            events[0].1.contains("[process exited with signal SIGHUP]")
                || events[0].1.contains("[process exited with signal 1]"),
            "{events:?}"
        );
        assert!(
            events[1].1.contains("[process exited with status 0]"),
            "{events:?}"
        );
    }

    #[test]
    fn a_child_reaped_without_a_close_was_not_hung_up() {
        let teardown = ChildTeardown::default();
        assert_eq!(teardown.mark_reaped(), Hangup::NotSent);
    }

    #[test]
    fn a_child_whose_output_ended_is_not_hung_up_on_close() {
        let teardown = ChildTeardown::default();
        teardown.output_ended();
        assert!(!ChildTeardown::close(&mut teardown.lock()));
        assert_eq!(teardown.mark_reaped(), Hangup::NotSent);
    }

    #[test]
    fn a_child_reaped_before_the_close_is_not_hung_up() {
        let teardown = ChildTeardown::default();
        let _ = teardown.mark_reaped();
        assert!(!ChildTeardown::close(&mut teardown.lock()));
    }

    #[test]
    fn a_running_child_is_hung_up_on_close_and_its_exit_is_marked() {
        let teardown = ChildTeardown::default();
        assert!(ChildTeardown::close(&mut teardown.lock()));
        // A second close finds nothing left to do.
        assert!(!ChildTeardown::close(&mut teardown.lock()));
        assert_eq!(teardown.mark_reaped(), Hangup::SentOnClose);
    }

    #[test]
    fn output_ending_after_the_close_keeps_the_hangup_mark() {
        let teardown = ChildTeardown::default();
        assert!(ChildTeardown::close(&mut teardown.lock()));
        teardown.output_ended();
        assert_eq!(teardown.mark_reaped(), Hangup::SentOnClose);
    }
}

/// [`ChildTeardown::hang_up`] against real processes. A thread stands in for
/// the child-watcher: it reaps the child and records the reap.
#[cfg(all(test, unix))]
mod hang_up_tests {
    use super::{ChildTeardown, Hangup, HangupOutcome};
    use nix::sys::signal::{Signal, kill, killpg};
    use nix::unistd::Pid;
    use std::io::{BufRead, BufReader, Read};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Command, ExitStatus, Stdio};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// Upper bound on every wait in these tests; never a pause.
    const DEADLINE: Duration = Duration::from_secs(10);

    /// Processes and process groups a test started, killed if the test
    /// fails or panics, so a failing assertion leaves nothing running. A pid
    /// is removed as soon as it is reaped, and a passing test calls
    /// [`Leftovers::disarm`]: a group number recorded long ago may name an
    /// unrelated group by the time the test ends, so it is signalled only on
    /// the failure path.
    #[derive(Default)]
    struct Leftovers {
        pids: Vec<Pid>,
        groups: Vec<Pid>,
    }

    impl Leftovers {
        /// The test passed: signal nothing on drop.
        fn disarm(&mut self) {
            self.pids.clear();
            self.groups.clear();
        }
    }

    impl Drop for Leftovers {
        fn drop(&mut self) {
            for group in &self.groups {
                let _ = killpg(*group, Signal::SIGKILL);
            }
            for pid in &self.pids {
                let _ = kill(*pid, Signal::SIGKILL);
            }
        }
    }

    fn pid_of(raw: u32) -> Pid {
        let Ok(raw) = i32::try_from(raw) else {
            panic!("pid {raw} does not fit an i32");
        };
        Pid::from_raw(raw)
    }

    /// Spawn `sh -c script` (in its own process group when `own_group`), wait
    /// for the script to print a line (its sign that it is ready), and start a
    /// watcher thread that reaps it.
    fn spawn_ready(
        script: &str,
        own_group: bool,
        teardown: &Arc<ChildTeardown>,
        leftovers: &mut Leftovers,
    ) -> (Pid, crossbeam_channel::Receiver<(ExitStatus, Hangup)>) {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        if own_group {
            command.process_group(0);
        }
        let Ok(mut child) = command.spawn() else {
            panic!("failed to spawn /bin/sh");
        };
        let pid = pid_of(child.id());
        leftovers.pids.push(pid);
        if own_group {
            leftovers.groups.push(pid);
        }
        let Some(stdout) = child.stdout.take() else {
            panic!("the child's stdout must be piped");
        };
        let mut line = String::new();
        assert!(
            BufReader::new(stdout).read_line(&mut line).is_ok(),
            "failed to read the ready line"
        );
        assert_eq!(line.trim(), "ready");
        let (tx, rx) = crossbeam_channel::bounded(1);
        let watcher = Arc::clone(teardown);
        std::thread::spawn(move || {
            let Ok(status) = child.wait() else {
                panic!("failed to wait on the child");
            };
            let hangup = watcher.mark_reaped();
            let _ = tx.send((status, hangup));
        });
        (pid, rx)
    }

    /// Poll `ready` until it holds, failing at the deadline. Used only for
    /// state no event announces (a process stopping, a job taking the
    /// terminal); the pause between polls is not what the test relies on.
    fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + DEADLINE;
        while !ready() {
            assert!(Instant::now() < deadline, "timed out waiting until {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_child_that_exits_on_sighup_is_reaped_within_the_grace_period() {
        let mut leftovers = Leftovers::default();
        let teardown = Arc::new(ChildTeardown::default());
        let (pid, reaped) = spawn_ready(
            "echo ready; exec sleep 600",
            false,
            &teardown,
            &mut leftovers,
        );

        let outcome = teardown.hang_up(Some(pid), None, DEADLINE, || {});

        assert_eq!(outcome, HangupOutcome::Exited);
        let (status, hangup) = reaped.recv_timeout(DEADLINE).expect("reaped");
        leftovers.pids.clear();
        assert_eq!(status.signal(), Some(nix::libc::SIGHUP));
        assert_eq!(hangup, Hangup::SentOnClose);
    }

    #[test]
    fn a_child_that_ignores_sighup_is_killed_after_the_grace_period() {
        let mut leftovers = Leftovers::default();
        let teardown = Arc::new(ChildTeardown::default());
        // An ignored signal stays ignored across `exec`.
        let (pid, reaped) = spawn_ready(
            "trap '' HUP; echo ready; exec sleep 600",
            false,
            &teardown,
            &mut leftovers,
        );

        let outcome = teardown.hang_up(Some(pid), None, Duration::from_millis(100), || {});

        assert_eq!(outcome, HangupOutcome::Killed);
        let (status, hangup) = reaped.recv_timeout(DEADLINE).expect("reaped");
        leftovers.pids.clear();
        assert_eq!(status.signal(), Some(nix::libc::SIGKILL));
        assert_eq!(hangup, Hangup::SentOnClose);
    }

    #[test]
    fn a_child_that_was_already_reaped_is_not_signalled() {
        let mut leftovers = Leftovers::default();
        let teardown = Arc::new(ChildTeardown::default());
        let (pid, reaped) = spawn_ready("echo ready", false, &teardown, &mut leftovers);
        let (status, hangup) = reaped.recv_timeout(DEADLINE).expect("reaped");
        // Reaped: the pid is no longer ours to signal.
        leftovers.pids.clear();
        assert!(status.success());
        assert_eq!(hangup, Hangup::NotSent);

        assert_eq!(
            teardown.hang_up(Some(pid), None, DEADLINE, || {}),
            HangupOutcome::NotNeeded
        );
    }

    // The line is closed after the stage is marked and before any signal, and
    // outside the lock: the closure takes the lock itself, as the reader
    // thread does when it sees end of file.
    #[test]
    fn the_line_is_closed_before_any_signal_and_outside_the_lock() {
        let mut leftovers = Leftovers::default();
        let teardown = Arc::new(ChildTeardown::default());
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("hup");
        let script = format!(
            "trap 'kill $!; touch \"{}\"; exit 3' HUP; echo ready; sleep 60 & wait $!; exit 0",
            marker.display()
        );
        let (pid, reaped) = spawn_ready(&script, false, &teardown, &mut leftovers);

        // On a helper thread, so a `hang_up` that blocks fails the test at the
        // deadline instead of hanging it.
        let (done_tx, done_rx) = crossbeam_channel::bounded(1);
        let closer = Arc::clone(&teardown);
        let closer_marker = marker.clone();
        std::thread::spawn(move || {
            let mut observed = None;
            let outcome = closer.hang_up(Some(pid), None, DEADLINE, || {
                closer.output_ended();
                observed = Some((kill(pid, None).is_ok(), closer_marker.exists()));
            });
            let _ = done_tx.send((outcome, observed));
        });
        let Ok((outcome, observed)) = done_rx.recv_timeout(DEADLINE * 2) else {
            panic!("hang_up did not return: the line close must run outside the lock");
        };

        assert_eq!(outcome, HangupOutcome::Exited);
        assert_eq!(
            observed,
            Some((true, false)),
            "the child must be alive and unsignalled while the line closes"
        );
        let (status, hangup) = reaped.recv_timeout(DEADLINE).expect("reaped");
        leftovers.disarm();
        assert_eq!(status.code(), Some(3), "{status:?}");
        assert!(marker.exists(), "the child must be hung up afterwards");
        assert_eq!(hangup, Hangup::SentOnClose);
    }

    // A child that ends while the line closes needs no signal.
    #[test]
    fn a_child_reaped_while_the_line_closes_is_not_signalled() {
        let mut leftovers = Leftovers::default();
        let teardown = Arc::new(ChildTeardown::default());
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("hup");
        let script = format!(
            "trap 'touch \"{}\"' HUP; echo ready; while :; do sleep 60 >/dev/null 2>&1 & wait $!; done",
            marker.display()
        );
        // Its own group: the `sleep` outlives the shell the test ends, and the
        // group is how the test reaches it. The own group is only for cleanup:
        // the foreground argument is still `None`, so this checks the same
        // thing as without it.
        let (pid, reaped) = spawn_ready(&script, true, &teardown, &mut leftovers);

        let mut reap_seen = None;
        let outcome = teardown.hang_up(Some(pid), None, DEADLINE, || {
            let _ = kill(pid, Signal::SIGTERM);
            reap_seen = Some(reaped.recv_timeout(DEADLINE));
        });

        assert_eq!(outcome, HangupOutcome::Exited);
        let Some(Ok((status, hangup))) = reap_seen else {
            panic!("the child was not reaped while the line closed: {reap_seen:?}");
        };
        leftovers.disarm();
        // The orphaned `sleep` is a member of the group, so the group id is
        // still ours: it cannot have been reused while the `sleep` lives.
        let _ = killpg(pid, Signal::SIGKILL);
        assert_eq!(status.signal(), Some(nix::libc::SIGTERM));
        assert!(!marker.exists(), "no SIGHUP may be sent to a reaped child");
        assert_eq!(hangup, Hangup::SentOnClose);
    }

    // A foreground group still gets `SIGHUP` and `SIGCONT` when the child was
    // reaped while the line closed: a stopped group that is not orphaned would
    // otherwise stay stopped (macOS sends the old foreground group only
    // `SIGHUP` when the leader exits). The group's `HUP` trap can run only if
    // the group received both signals, so its marker proves it.
    #[test]
    fn a_stopped_foreground_group_is_continued_and_hung_up_even_if_the_child_is_reaped_first() {
        use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};

        let mut leftovers = Leftovers::default();
        let teardown = Arc::new(ChildTeardown::default());
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("hup");
        let child_script =
            "echo ready; while :; do sleep 60 >/dev/null 2>&1 & wait $!; done".to_owned();
        let (child, child_reaped) = spawn_ready(&child_script, true, &teardown, &mut leftovers);

        // The group is a separate process; its own teardown only records its
        // reap, which is the event the test waits for.
        let group_teardown = Arc::new(ChildTeardown::default());
        let group_script = format!(
            "trap 'touch \"{}\"; exit 0' HUP; echo ready; \
             while :; do sleep 60 >/dev/null 2>&1 & wait $!; done",
            marker.display()
        );
        let (group, group_reaped) =
            spawn_ready(&group_script, true, &group_teardown, &mut leftovers);

        killpg(group, Signal::SIGSTOP).expect("stop the group");
        // The stop is reported to a `WUNTRACED` wait, which the watcher's plain
        // wait neither takes nor hides.
        let (stopped_tx, stopped_rx) = crossbeam_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = stopped_tx.send(waitpid(group, Some(WaitPidFlag::WUNTRACED)));
        });
        assert!(
            matches!(
                stopped_rx.recv_timeout(DEADLINE),
                Ok(Ok(WaitStatus::Stopped(..)))
            ),
            "the group must be stopped before the pane closes"
        );

        let mut child_seen = None;
        let outcome = teardown.hang_up(Some(child), Some(group), DEADLINE, || {
            let _ = kill(child, Signal::SIGTERM);
            child_seen = Some(child_reaped.recv_timeout(DEADLINE));
        });

        assert_eq!(outcome, HangupOutcome::Exited);
        assert!(
            matches!(child_seen, Some(Ok(_))),
            "the child was not reaped while the line closed: {child_seen:?}"
        );
        let Ok((_, _)) = group_reaped.recv_timeout(DEADLINE) else {
            panic!("the stopped group never ran its hangup trap");
        };
        assert!(marker.exists(), "the group's hangup trap must have run");
        leftovers.disarm();
        // Orphaned `sleep` processes keep both group ids alive, so the ids
        // cannot have been reused.
        let _ = killpg(group, Signal::SIGKILL);
        let _ = killpg(child, Signal::SIGKILL);
    }

    // The watcher reaps under the teardown lock, so while a pane closing
    // holds that lock, a child that has exited stays a zombie: its pid still
    // names it and cannot be given to another process. Reaping first and
    // taking the lock afterwards would free the pid before the record.
    #[cfg(any(
        target_os = "android",
        target_os = "freebsd",
        target_os = "macos",
        all(target_os = "linux", not(target_env = "uclibc"))
    ))]
    #[test]
    fn an_exited_child_stays_a_zombie_until_its_reap_is_recorded() {
        let mut leftovers = Leftovers::default();
        let teardown = Arc::new(ChildTeardown::default());
        let Ok(mut child) = Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
        else {
            panic!("failed to spawn /bin/sh");
        };
        let pid = pid_of(child.id());
        leftovers.pids.push(pid);

        // Held as a closing pane holds it while it signals.
        let held = teardown.lock();
        let (seen_tx, seen_rx) = crossbeam_channel::bounded(1);
        let (done_tx, done_rx) = crossbeam_channel::bounded(1);
        let watcher = Arc::clone(&teardown);
        std::thread::spawn(move || {
            let (status, hangup) = watcher.wait_and_reap(
                Some(child.id()),
                || child.wait(),
                || {
                    let _ = seen_tx.send(());
                },
            );
            let _ = done_tx.send((status.is_ok_and(|s| s.success()), hangup));
        });

        seen_rx
            .recv_timeout(DEADLINE)
            .expect("the watcher sees the exit");
        assert_eq!(
            kill(pid, None),
            Ok(()),
            "the exited child must still be a zombie"
        );
        assert_ne!(*held, super::ChildStage::Reaped);
        drop(held);

        let (success, hangup) = done_rx.recv_timeout(DEADLINE).expect("reaped");
        leftovers.pids.clear();
        assert!(success);
        assert_eq!(hangup, Hangup::NotSent);
        assert_eq!(
            kill(pid, None),
            Err(nix::errno::Errno::ESRCH),
            "the pid is released once the reap is recorded"
        );
    }

    // The kqueue wait must also see a child that exited before it started
    // watching (kevent refuses to attach to the zombie and answers `ESRCH`),
    // and must leave it a zombie. A wait that hung here would leave the
    // watcher never reporting the exit. macOS only: the other platforms wait
    // with `waitid`.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_child_that_exited_before_the_wait_is_still_seen_and_left_a_zombie() {
        let mut leftovers = Leftovers::default();
        let Ok(mut child) = Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
        else {
            panic!("failed to spawn /bin/sh");
        };
        let raw = child.id();
        let pid = pid_of(raw);
        leftovers.pids.push(pid);

        let (tx, rx) = crossbeam_channel::bounded(2);
        std::thread::spawn(move || {
            for _ in 0..2 {
                let _ = tx.send(super::wait_for_exit_without_reaping(Some(raw)));
            }
        });
        for _ in 0..2 {
            assert_eq!(rx.recv_timeout(DEADLINE), Ok(true), "the exit is seen");
        }
        assert_eq!(kill(pid, None), Ok(()), "the child must still be a zombie");

        assert!(child.wait().is_ok_and(|status| status.success()));
        leftovers.pids.clear();
        assert_eq!(
            kill(pid, None),
            Err(nix::errno::Errno::ESRCH),
            "the pid is released once the child is reaped"
        );
    }

    // A stopped foreground group must be continued as well as hung up: a
    // process with a `SIGHUP` handler only runs it once it is continued, so
    // without `SIGCONT` the signal would wait for the grace period to run out.
    // Linux only: it reads the process state from `/proc`.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_stopped_foreground_group_is_continued_so_it_can_act_on_sighup() {
        let mut leftovers = Leftovers::default();
        let teardown = Arc::new(ChildTeardown::default());
        let (group, reaped) = spawn_ready(
            "trap 'exit 3' HUP; echo ready; sleep 600; exit 0",
            true,
            &teardown,
            &mut leftovers,
        );
        // Stop the group only once `sh` waits on `sleep`: stopped any earlier,
        // `sh` would note the trap and start `sleep` before running it.
        let children = format!("/proc/{0}/task/{0}/children", group.as_raw());
        wait_until("`sh` has started `sleep`", || {
            std::fs::read_to_string(&children).is_ok_and(|text| {
                text.split_whitespace().any(|child| {
                    std::fs::read(format!("/proc/{child}/cmdline"))
                        .is_ok_and(|cmd| cmd.starts_with(b"sleep\0"))
                })
            })
        });
        killpg(group, Signal::SIGSTOP).expect("stop the group");
        // The state is the first field after the command name in
        // `/proc/<pid>/stat`; `T` is stopped.
        let stat = format!("/proc/{}/stat", group.as_raw());
        wait_until("the group's leader is stopped", || {
            std::fs::read_to_string(&stat).is_ok_and(|text| {
                text.rsplit_once(") ")
                    .is_some_and(|(_, rest)| rest.starts_with('T'))
            })
        });

        // No child of its own: only the foreground group is signalled, and
        // nothing is killed after the grace period.
        let outcome = teardown.hang_up(None, Some(group), DEADLINE, || {});

        assert_eq!(outcome, HangupOutcome::Exited);
        let (status, hangup) = reaped.recv_timeout(DEADLINE).expect("reaped");
        leftovers.pids.clear();
        assert_eq!(status.code(), Some(3), "{status:?}");
        assert_eq!(hangup, Hangup::SentOnClose);
        leftovers.disarm();
    }

    // A child that defers `SIGHUP` while it waits for a foreground job in its
    // own process group, as `su` does with the shell it started, only ends
    // once that job does. The job is reached only through the terminal's
    // foreground process group; without that signal the child would outlive
    // the whole grace period and be killed.
    #[test]
    fn the_terminals_foreground_group_is_hung_up_too() {
        use portable_pty::{CommandBuilder, PtySize, native_pty_system};

        let mut leftovers = Leftovers::default();
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("openpty");
        // `set -m` gives the foreground job its own process group and makes
        // it the terminal's foreground group. A trap with a handler, unlike
        // an ignored signal, is not carried across `exec`, so the job ends on
        // `SIGHUP`. The job prints `ready` once it has been exec'd: the shell
        // makes the job's group the foreground group while the forked child
        // is still a copy of the shell, trap included, and a `SIGHUP` that
        // lands then is caught and lost at the `exec`.
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args([
            "-c",
            "trap 'exit 0' HUP; set -m; /bin/sh -c 'echo ready; exec sleep 600'; exit 0",
        ])
        .expect("args");
        cmd.cwd("/");
        let mut child = pair.slave.spawn_command(cmd).expect("spawn");
        drop(pair.slave);
        let child_pid = pid_of(child.process_id().expect("pid"));
        leftovers.pids.push(child_pid);

        // The terminal is read for the whole test, as freminal's reader does:
        // on macOS an exiting session leader waits in the kernel until its
        // output (here the shell's report that the job was hung up) is read.
        let mut reader = pair.master.try_clone_reader().expect("reader");
        let (ready_tx, ready_rx) = crossbeam_channel::bounded(1);
        std::thread::spawn(move || {
            let mut ready_tx = Some(ready_tx);
            let mut seen = Vec::new();
            let mut buf = [0_u8; 256];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                if ready_tx.is_some() {
                    seen.extend_from_slice(&buf[..n]);
                    if seen.windows(5).any(|w| w == b"ready")
                        && let Some(tx) = ready_tx.take()
                    {
                        let _ = tx.send(());
                    }
                }
            }
        });
        ready_rx
            .recv_timeout(DEADLINE)
            .expect("the foreground job is running");

        let mut foreground = None;
        wait_until("the foreground job takes the terminal", || {
            foreground = pair
                .master
                .process_group_leader()
                .filter(|group| *group != child_pid.as_raw())
                .map(Pid::from_raw);
            foreground.is_some()
        });
        let foreground = foreground.expect("foreground group");
        leftovers.groups.push(foreground);

        let teardown = Arc::new(ChildTeardown::default());
        let (tx, reaped) = crossbeam_channel::bounded(1);
        let watcher = Arc::clone(&teardown);
        std::thread::spawn(move || {
            let status = child.wait().expect("wait");
            let _ = tx.send((status, watcher.mark_reaped()));
        });

        let closer = Arc::clone(&teardown);
        let closing = std::thread::spawn(move || {
            closer.hang_up(Some(child_pid), Some(foreground), DEADLINE, || {})
        });

        // A child still running halfway through the grace period has failed;
        // record the processes now, before the grace period's `SIGKILL`
        // changes them, so the failure explains itself in the CI log.
        let Ok((status, hangup)) = reaped.recv_timeout(DEADLINE / 2) else {
            let table = session_processes(child_pid, foreground);
            let tty_foreground = pair.master.process_group_leader();
            let child_alive = kill(child_pid, None).is_ok();
            let foreground_alive = killpg(foreground, None).is_ok();
            let outcome = closing.join();
            panic!(
                "the child was not reaped within {:?} of the hang-up (outcome \
                 {outcome:?}); child pid {child_pid}, foreground group \
                 {foreground}, terminal's foreground group then \
                 {tty_foreground:?}, child alive {child_alive}, foreground \
                 group alive {foreground_alive}\n{table}",
                DEADLINE / 2,
            );
        };
        leftovers.pids.clear();
        let Ok(outcome) = closing.join() else {
            panic!("the hang-up thread panicked");
        };
        assert_eq!(outcome, HangupOutcome::Exited);
        assert_eq!(status.exit_code(), 0, "{status:?}");
        assert_eq!(hangup, Hangup::SentOnClose);
        leftovers.disarm();
    }

    /// Failure diagnostics: `ps` rows for the child, its children and both
    /// process groups (state, terminal foreground group, wait channel), or
    /// why `ps` could not be run. macOS `ps` takes the first field list;
    /// toybox `ps` (some Linux dev shells) lacks `tpgid` and takes the second.
    fn session_processes(child: Pid, foreground: Pid) -> String {
        use std::fmt::Write as _;

        let mut failures = String::new();
        for fields in [
            "pid,ppid,pgid,tpgid,stat,wchan,command",
            "pid,ppid,pgid,stat,wchan,args",
        ] {
            let output = match Command::new("ps").args(["-A", "-o", fields]).output() {
                Ok(output) => output,
                Err(e) => return format!("ps could not be run: {e}"),
            };
            if !output.status.success() {
                let _ = write!(
                    failures,
                    "\nps -o {fields} exited {}: {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim()
                );
                continue;
            }
            let text = String::from_utf8_lossy(&output.stdout);
            let wanted = [child.as_raw(), foreground.as_raw()];
            let mut lines = text.lines();
            let mut table = lines.next().unwrap_or_default().to_owned();
            for line in lines {
                let ids: Vec<i32> = line
                    .split_whitespace()
                    .take(3)
                    .filter_map(|field| field.parse().ok())
                    .collect();
                if ids.iter().any(|id| wanted.contains(id)) {
                    table.push('\n');
                    table.push_str(line);
                }
            }
            return table + &failures;
        }
        failures
    }
}
