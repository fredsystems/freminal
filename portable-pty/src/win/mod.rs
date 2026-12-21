use crate::{Child, ChildKiller, ExitStatus};
use anyhow::Context as _;
use std::io::{Error as IoError, ErrorKind, Result as IoResult};
use std::os::windows::io::AsRawHandle;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use windows_sys::Win32::Foundation::{STILL_ACTIVE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessId, INFINITE, TerminateProcess, WaitForSingleObject,
};

/// `STILL_ACTIVE` as the unsigned exit code `GetExitCodeProcess` reports.
/// windows-sys types the constant as the signed `NTSTATUS` (259); the
/// reinterpretation keeps the value identical.
const STILL_ACTIVE_CODE: u32 = STILL_ACTIVE.cast_unsigned();

pub mod conpty;
mod procthreadattr;
mod pseudocon;

use filedescriptor::OwnedHandle;

#[derive(Debug)]
pub struct WinChild {
    proc: Mutex<OwnedHandle>,
    /// State shared with the single waiter thread `Future::poll` spawns.
    waiter: Arc<ProcessWaiter>,
}

/// State shared between a [`WinChild`] future and its waiter thread.
#[derive(Debug, Default)]
struct ProcessWaiter {
    /// Whether a waiter thread has been spawned. It stays `true` after the
    /// thread finishes, so a failed wait is reported rather than retried.
    spawned: AtomicBool,
    /// The waker and failure slots, behind one lock so they change together.
    slots: Mutex<WaiterSlots>,
}

#[derive(Debug, Default)]
struct WaiterSlots {
    /// The waker of the task that polled most recently; the waiter thread
    /// wakes it when the wait ends.
    waker: Option<Waker>,
    /// How the waiter thread's wait ended, once it has.
    outcome: WaitOutcome,
}

/// How the waiter thread's wait on the process ended.
#[derive(Debug, Default)]
enum WaitOutcome {
    /// The wait has not ended.
    #[default]
    Pending,
    /// The wait observed the process exit. The exit code is then genuine even
    /// when it equals `STILL_ACTIVE`.
    Exited,
    /// Waiting failed. `io::Error` is not `Clone`, so the kind and message
    /// are kept.
    Failed(ErrorKind, String),
}

impl WaiterSlots {
    fn set_waker(&mut self, waker: &Waker) {
        match &mut self.waker {
            Some(stored) if stored.will_wake(waker) => {}
            stored => *stored = Some(waker.clone()),
        }
    }
}

impl ProcessWaiter {
    /// Locks the slots, converting a poisoned mutex to `std::io::Error`.
    fn lock(&self) -> IoResult<std::sync::MutexGuard<'_, WaiterSlots>> {
        self.slots
            .lock()
            .map_err(|e| IoError::other(format!("process waiter mutex poisoned: {e}")))
    }

    /// Records the waker to wake when the wait ends, replacing the stored one
    /// only when it would not wake the same task.
    fn register(&self, waker: &Waker) -> IoResult<()> {
        self.lock()?.set_waker(waker);
        Ok(())
    }

    /// How the wait ended: `None` while it has not, otherwise whether it
    /// observed the exit or failed.
    fn outcome(&self) -> IoResult<Option<WaitEnd>> {
        Ok(match &self.lock()?.outcome {
            WaitOutcome::Pending => None,
            WaitOutcome::Exited => Some(WaitEnd::Exited),
            WaitOutcome::Failed(kind, message) => {
                Some(WaitEnd::Failed(IoError::new(*kind, message.clone())))
            }
        })
    }

    /// Called by the waiter thread when its wait ends: records the outcome
    /// (the failure, or that the exit was observed) and wakes the most
    /// recently registered waker. A poisoned lock still holds usable data,
    /// so it is recovered rather than skipped.
    fn finish(&self, failure: Option<IoError>) {
        let waker = {
            let mut slots = self
                .slots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            slots.outcome = failure.map_or(WaitOutcome::Exited, |err| {
                WaitOutcome::Failed(err.kind(), err.to_string())
            });
            slots.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

/// Reads a process's exit code with `GetExitCodeProcess`. The value is
/// `STILL_ACTIVE` while the process runs, so it is only an exit code once an
/// exit is known.
fn query_exit_code(proc: &OwnedHandle) -> IoResult<u32> {
    let mut status: u32 = 0;
    // SAFETY: `GetExitCodeProcess` requires an open process handle with the
    // `PROCESS_QUERY_LIMITED_INFORMATION` right and a writable `u32`. `proc`
    // is borrowed for the call, so it stays open, and a `CreateProcessW`
    // handle has full access; `status` is a local.
    let res = unsafe { GetExitCodeProcess(proc.as_raw_handle(), &raw mut status) };
    if res != 0 {
        Ok(status)
    } else {
        Err(IoError::last_os_error())
    }
}

/// A finished wait, as reported to a poll.
enum WaitEnd {
    Exited,
    Failed(IoError),
}

/// Helper to lock the process handle mutex, converting a poisoned-mutex error
/// to `std::io::Error`.
fn lock_proc(proc: &Mutex<OwnedHandle>) -> IoResult<std::sync::MutexGuard<'_, OwnedHandle>> {
    proc.lock()
        .map_err(|e| IoError::other(format!("process handle mutex poisoned: {e}")))
}

impl WinChild {
    fn clone_proc(&self) -> IoResult<OwnedHandle> {
        lock_proc(&self.proc)?
            .try_clone()
            .map_err(|e| IoError::other(format!("failed to clone process handle: {e}")))
    }

    /// `Ok(None)` when the process looks still running: its exit code is
    /// `STILL_ACTIVE`, or the code could not be read. A process that really
    /// exited with 259 is indistinguishable here, which is why the future's
    /// poll consults the waiter's outcome as well.
    fn is_complete(&self) -> IoResult<Option<ExitStatus>> {
        let proc = self.clone_proc()?;
        match query_exit_code(&proc) {
            Ok(status) if status != STILL_ACTIVE_CODE => {
                Ok(Some(ExitStatus::with_exit_code(status)))
            }
            Ok(_) | Err(_) => Ok(None),
        }
    }

    /// The exit code of a process the waiter has seen exit, where
    /// `STILL_ACTIVE` is a genuine code.
    fn exit_code_after_wait(&self) -> IoResult<u32> {
        query_exit_code(&self.clone_proc()?)
    }

    fn do_kill(&self) -> IoResult<()> {
        let proc = lock_proc(&self.proc)?
            .try_clone()
            .map_err(|e| IoError::other(format!("failed to clone process handle: {e}")))?;
        // SAFETY: `TerminateProcess` requires an open process handle with the
        // `PROCESS_TERMINATE` right. `proc` is an `OwnedHandle` that stays
        // open for this whole call, and the handle `CreateProcessW` returned
        // was duplicated with the same access rights as the original.
        let res = unsafe { TerminateProcess(proc.as_raw_handle(), 1) };
        let err = IoError::last_os_error();
        if res == 0 { Err(err) } else { Ok(()) }
    }
}

impl ChildKiller for WinChild {
    fn kill(&mut self) -> IoResult<()> {
        self.do_kill()
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        // Best-effort: if the lock is poisoned or the clone fails, return a
        // no-op killer rather than panicking.
        let proc_handle = lock_proc(&self.proc)
            .ok()
            .and_then(|guard| guard.try_clone().ok());
        Box::new(WinChildKiller { proc: proc_handle })
    }
}

#[derive(Debug)]
pub struct WinChildKiller {
    proc: Option<OwnedHandle>,
}

impl ChildKiller for WinChildKiller {
    fn kill(&mut self) -> IoResult<()> {
        let Some(proc) = &self.proc else {
            return Err(IoError::other("no process handle available to kill"));
        };
        // SAFETY: `TerminateProcess` requires an open process handle with the
        // `PROCESS_TERMINATE` right. `proc` is an `OwnedHandle` that stays
        // open for this whole call, and the handle `CreateProcessW` returned
        // was duplicated with the same access rights as the original.
        let res = unsafe { TerminateProcess(proc.as_raw_handle(), 1) };
        let err = IoError::last_os_error();
        if res == 0 { Err(err) } else { Ok(()) }
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        let handle = self.proc.as_ref().and_then(|h| h.try_clone().ok());
        Box::new(Self { proc: handle })
    }
}

impl Child for WinChild {
    fn try_wait(&mut self) -> IoResult<Option<ExitStatus>> {
        self.is_complete()
    }

    fn wait(&mut self) -> IoResult<ExitStatus> {
        if let Ok(Some(status)) = self.try_wait() {
            return Ok(status);
        }
        let proc = lock_proc(&self.proc)?
            .try_clone()
            .map_err(|e| IoError::other(format!("failed to clone process handle: {e}")))?;
        // SAFETY: `WaitForSingleObject` requires an open handle with the
        // `SYNCHRONIZE` right. `proc` is an owned duplicate that stays open for
        // the call (a `CreateProcessW` handle has full access).
        unsafe {
            WaitForSingleObject(proc.as_raw_handle(), INFINITE);
        }
        let mut status: u32 = 0;
        // SAFETY: `GetExitCodeProcess` requires an open process handle with the
        // `PROCESS_QUERY_LIMITED_INFORMATION` right and a writable `u32`.
        // `proc` is an owned duplicate that stays open for the call (a
        // `CreateProcessW` handle has full access), and `status` is a local.
        let res = unsafe { GetExitCodeProcess(proc.as_raw_handle(), &raw mut status) };
        if res != 0 {
            Ok(ExitStatus::with_exit_code(status))
        } else {
            Err(IoError::last_os_error())
        }
    }

    fn process_id(&self) -> Option<u32> {
        let guard = lock_proc(&self.proc).ok()?;
        // SAFETY: `GetProcessId` requires an open process handle with the
        // `PROCESS_QUERY_LIMITED_INFORMATION` right. `guard` keeps the mutex
        // locked, so the handle stays open for the call, and a handle from
        // `CreateProcessW` carries full access.
        let res = unsafe { GetProcessId(guard.as_raw_handle()) };
        if res == 0 { None } else { Some(res) }
    }

    fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
        let proc = lock_proc(&self.proc).ok()?;
        Some(proc.as_raw_handle())
    }
}

impl std::future::Future for WinChild {
    type Output = anyhow::Result<ExitStatus>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context) -> Poll<anyhow::Result<ExitStatus>> {
        // Register the waker before checking for an exit, on every poll: an
        // exit that lands after this point wakes the registered waker, and one
        // that landed before it is seen by the check below. Registering after
        // the check would lose a wake-up that arrives in between, and a stale
        // waker from an earlier poll could belong to a different task.
        if let Err(err) = self.waiter.register(cx.waker()) {
            return Poll::Ready(Err(err).context("Failed to register the process-exit waker"));
        }
        match self.is_complete() {
            Ok(Some(status)) => Poll::Ready(Ok(status)),
            Err(err) => Poll::Ready(Err(err).context("Failed to retrieve process exit status")),
            Ok(None) => {
                // A finished wait is final. A failed one would fail the same way
                // if respawned, so report it. A successful one means the process
                // exited, so its exit code is genuine even when it equals
                // `STILL_ACTIVE` (which `is_complete` treats as running), and a
                // new waiter would never be woken.
                match self.waiter.outcome() {
                    Ok(None) => {}
                    Ok(Some(WaitEnd::Exited)) => {
                        return Poll::Ready(
                            self.exit_code_after_wait()
                                .map(ExitStatus::with_exit_code)
                                .context("Failed to retrieve process exit status"),
                        );
                    }
                    Ok(Some(WaitEnd::Failed(err))) => {
                        return Poll::Ready(
                            Err(err).context("Failed to wait for the process to exit"),
                        );
                    }
                    Err(err) => {
                        return Poll::Ready(
                            Err(err).context("Failed to read the process-exit waiter state"),
                        );
                    }
                }
                // Only spawn a single waiter thread.  Previous code spawned a new
                // OS thread on every `poll`, which is wasteful and could leak
                // threads if the future is polled frequently before completion.
                if self
                    .waiter
                    .spawned
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    // The waiter thread owns its own duplicate of the process
                    // handle, so the handle stays open until the wait returns
                    // even if this future is dropped first.
                    let proc = match lock_proc(&self.proc)
                        .map_err(anyhow::Error::from)
                        .and_then(|g| g.try_clone().map_err(anyhow::Error::from))
                    {
                        Ok(p) => p,
                        Err(e) => {
                            self.waiter.spawned.store(false, Ordering::SeqCst);
                            return Poll::Ready(Err(e));
                        }
                    };

                    let shared = Arc::clone(&self.waiter);
                    match std::thread::Builder::new()
                        .name("freminal-win-proc-waiter".to_string())
                        .spawn(move || {
                            // SAFETY: `proc` is an open process handle owned by
                            // this closure, so it is valid for the whole call;
                            // `WaitForSingleObject` has no other preconditions.
                            let waited =
                                unsafe { WaitForSingleObject(proc.as_raw_handle(), INFINITE) };
                            // The error is read straight after the call, before
                            // anything else can change the thread's last error.
                            let failure = (waited != WAIT_OBJECT_0).then(IoError::last_os_error);
                            if let Some(err) = &failure {
                                log::warn!("waiting for a Windows process to exit failed: {err}");
                            }
                            // Waking makes the executor poll again, which
                            // observes either the exit code or the recorded
                            // failure. The handle is closed after the wake,
                            // when `proc` drops.
                            shared.finish(failure);
                        }) {
                        Ok(_) => {}
                        Err(e) => {
                            // Reset the flag so a subsequent poll can retry.
                            // Leaving it `true` would cause the future to hang
                            // forever because no waker would ever fire.
                            self.waiter.spawned.store(false, Ordering::SeqCst);
                            log::error!("Failed to spawn Windows process-exit waiter: {e}");
                            return Poll::Ready(Err(anyhow::Error::from(e)
                                .context("Failed to spawn Windows process-exit waiter thread")));
                        }
                    }
                }
                Poll::Pending
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::process::{Command, Stdio};
    use std::sync::atomic::AtomicUsize;
    use std::task::Wake;
    use std::time::{Duration, Instant};

    /// A waker that counts how many times it is woken.
    #[derive(Default)]
    struct CountingWake(AtomicUsize);

    impl CountingWake {
        fn count(&self) -> usize {
            self.0.load(Ordering::SeqCst)
        }
    }

    impl Wake for CountingWake {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn counting_waker() -> (Arc<CountingWake>, Waker) {
        let counter = Arc::new(CountingWake::default());
        let waker = Waker::from(Arc::clone(&counter));
        (counter, waker)
    }

    /// A waker that unparks the thread it was made on.
    struct UnparkWake(std::thread::Thread);

    impl Wake for UnparkWake {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    /// Wraps a spawned child in a `WinChild` around a duplicate of its handle.
    fn win_child(child: &std::process::Child, waiter: Arc<ProcessWaiter>) -> WinChild {
        WinChild {
            proc: Mutex::new(OwnedHandle::dup(child).unwrap()),
            waiter,
        }
    }

    #[test]
    fn a_newer_waker_replaces_the_stored_one() {
        let waiter = ProcessWaiter::default();
        let (first, first_waker) = counting_waker();
        let (second, second_waker) = counting_waker();
        waiter.register(&first_waker).unwrap();
        waiter.register(&second_waker).unwrap();

        waiter.finish(None);

        assert_eq!(first.count(), 0);
        assert_eq!(second.count(), 1);
    }

    #[test]
    fn registering_the_same_waker_twice_wakes_it_once() {
        let waiter = ProcessWaiter::default();
        let (counter, waker) = counting_waker();
        let same_task = waker.clone();
        waiter.register(&same_task).unwrap();
        waiter.register(&waker).unwrap();

        waiter.finish(None);

        assert_eq!(counter.count(), 1);
    }

    #[test]
    fn a_recorded_failure_keeps_its_kind_and_message() {
        let waiter = ProcessWaiter::default();
        assert!(waiter.outcome().unwrap().is_none());

        waiter.finish(Some(IoError::new(ErrorKind::TimedOut, "wait went wrong")));

        match waiter.outcome().unwrap() {
            Some(WaitEnd::Failed(err)) => {
                assert_eq!(err.kind(), ErrorKind::TimedOut);
                assert_eq!(err.to_string(), "wait went wrong");
            }
            _ => panic!("expected a recorded failure"),
        }
    }

    #[test]
    fn a_recorded_failure_is_reported_without_a_new_waiter() {
        let mut child = Command::new("cmd")
            .args(["/C", "ping", "-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let waiter = Arc::new(ProcessWaiter::default());
        waiter.spawned.store(true, Ordering::SeqCst);
        waiter.finish(Some(IoError::other("the wait failed")));
        let mut win = win_child(&child, waiter);

        let (counter, waker) = counting_waker();
        let polled = Pin::new(&mut win).poll(&mut Context::from_waker(&waker));

        let reported = matches!(polled, Poll::Ready(Err(_)));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(
            reported,
            "the failure should end the future, not leave it pending"
        );
        assert_eq!(counter.count(), 0);
    }

    #[test]
    fn a_process_that_exits_with_the_still_active_code_completes() {
        let mut child = Command::new("cmd")
            .args(["/C", "exit", "259"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut win = win_child(&child, Arc::default());
        let waker = Waker::from(Arc::new(UnparkWake(std::thread::current())));
        let mut cx = Context::from_waker(&waker);

        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Poll::Ready(result) = Pin::new(&mut win).poll(&mut cx) {
                break result;
            }
            assert!(
                Instant::now() < deadline,
                "the future never completed for an exit code of 259"
            );
            std::thread::park_timeout(Duration::from_millis(100));
        };

        child.wait().unwrap();
        assert_eq!(status.unwrap().exit_code(), 259);
    }
}
