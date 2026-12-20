use crate::{Child, ChildKiller, ExitStatus};
use anyhow::Context as _;
use std::io::{Error as IoError, Result as IoResult};
use std::os::windows::io::AsRawHandle;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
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
    /// Tracks whether a waiter thread has already been spawned for `Future::poll`.
    waiter_spawned: Arc<AtomicBool>,
}

/// Helper to lock the process handle mutex, converting a poisoned-mutex error
/// to `std::io::Error`.
fn lock_proc(proc: &Mutex<OwnedHandle>) -> IoResult<std::sync::MutexGuard<'_, OwnedHandle>> {
    proc.lock()
        .map_err(|e| IoError::other(format!("process handle mutex poisoned: {e}")))
}

impl WinChild {
    fn is_complete(&self) -> IoResult<Option<ExitStatus>> {
        let mut status: u32 = 0;
        let proc = lock_proc(&self.proc)?
            .try_clone()
            .map_err(|e| IoError::other(format!("failed to clone process handle: {e}")))?;
        // SAFETY: `GetExitCodeProcess` requires an open process handle with the
        // `PROCESS_QUERY_LIMITED_INFORMATION` right and a writable `u32`.
        // `proc` is an owned duplicate that stays open for the call (a
        // `CreateProcessW` handle has full access), and `status` is a local.
        let res = unsafe { GetExitCodeProcess(proc.as_raw_handle(), &raw mut status) };
        if res != 0 {
            if status == STILL_ACTIVE_CODE {
                Ok(None)
            } else {
                Ok(Some(ExitStatus::with_exit_code(status)))
            }
        } else {
            Ok(None)
        }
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
        match self.is_complete() {
            Ok(Some(status)) => Poll::Ready(Ok(status)),
            Err(err) => Poll::Ready(Err(err).context("Failed to retrieve process exit status")),
            Ok(None) => {
                // Only spawn a single waiter thread.  Previous code spawned a new
                // OS thread on every `poll`, which is wasteful and could leak
                // threads if the future is polled frequently before completion.
                if self
                    .waiter_spawned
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
                            self.waiter_spawned.store(false, Ordering::SeqCst);
                            return Poll::Ready(Err(e));
                        }
                    };

                    let waker = cx.waker().clone();
                    let waiter_flag = Arc::clone(&self.waiter_spawned);
                    match std::thread::Builder::new()
                        .name("freminal-win-proc-waiter".to_string())
                        .spawn(move || {
                            // SAFETY: `proc` is an open process handle owned by
                            // this closure, so it is valid for the whole call;
                            // `WaitForSingleObject` has no other preconditions.
                            let waited =
                                unsafe { WaitForSingleObject(proc.as_raw_handle(), INFINITE) };
                            if waited != WAIT_OBJECT_0 {
                                log::warn!(
                                    "waiting for a Windows process to exit failed: {}",
                                    IoError::last_os_error()
                                );
                                // The wait did not observe an exit, so allow the
                                // poll this wake triggers to start a new waiter;
                                // otherwise the future could never complete.
                                waiter_flag.store(false, Ordering::SeqCst);
                            }
                            // Waking makes the executor poll again, which
                            // observes the exit code. The handle is closed
                            // after the wake, when `proc` drops.
                            waker.wake();
                        }) {
                        Ok(_) => {}
                        Err(e) => {
                            // Reset the flag so a subsequent poll can retry.
                            // Leaving it `true` would cause the future to hang
                            // forever because no waker would ever fire.
                            self.waiter_spawned.store(false, Ordering::SeqCst);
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
