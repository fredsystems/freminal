//! The hand-off that lets a write's caller stop waiting without the write
//! running later. Used by the backends with a thread of their own (macOS and
//! X11).
//!
//! A write on a backend with its own thread is queued to that thread, and the
//! caller waits for the answer for a bounded time. When the wait ends, the
//! write may still be queued behind other work. If it then ran, the clipboard
//! would change long after the caller reported a failure. Caller and thread
//! therefore share a [`WriteGate`]: the thread starts the write only by moving
//! the gate from pending to running, and the caller on timeout moves it from
//! pending to cancelled. Exactly one of the two moves succeeds.

use std::sync::atomic::{AtomicU8, Ordering};

const PENDING: u8 = 0;
const RUNNING: u8 = 1;
const CANCELLED: u8 = 2;

/// What the worker does with a queued write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartWrite {
    /// The caller is still waiting: run the write.
    Run,
    /// The caller gave up: do not touch the clipboard.
    Skip,
}

/// What a caller that stopped waiting finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelWrite {
    /// The write has not started and now never will.
    Cancelled,
    /// The worker had already started it.
    AlreadyRunning,
}

/// The shared state of one queued write.
#[derive(Debug)]
pub struct WriteGate(AtomicU8);

impl WriteGate {
    /// A gate for a write that is queued and not started.
    #[must_use]
    pub const fn new() -> Self {
        Self(AtomicU8::new(PENDING))
    }

    /// The worker's side: claim the write. The check and the start are one
    /// step, so a cancellation cannot fall between them.
    pub fn start(&self) -> StartWrite {
        match self
            .0
            .compare_exchange(PENDING, RUNNING, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => StartWrite::Run,
            Err(_) => StartWrite::Skip,
        }
    }

    /// The caller's side: stop the write if it has not started.
    pub fn cancel(&self) -> CancelWrite {
        match self
            .0
            .compare_exchange(PENDING, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => CancelWrite::Cancelled,
            Err(_) => CancelWrite::AlreadyRunning,
        }
    }
}

impl Default for WriteGate {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_write_runs_once() {
        let gate = WriteGate::new();
        assert_eq!(gate.start(), StartWrite::Run);
        assert_eq!(gate.start(), StartWrite::Skip, "never twice");
    }

    #[test]
    fn a_write_cancelled_before_it_starts_never_runs() {
        let gate = WriteGate::new();
        assert_eq!(gate.cancel(), CancelWrite::Cancelled);
        assert_eq!(gate.start(), StartWrite::Skip);
        assert_eq!(
            gate.cancel(),
            CancelWrite::AlreadyRunning,
            "not cancelled twice"
        );
    }

    #[test]
    fn a_write_that_has_started_cannot_be_cancelled() {
        let gate = WriteGate::new();
        assert_eq!(gate.start(), StartWrite::Run);
        assert_eq!(gate.cancel(), CancelWrite::AlreadyRunning);
    }

    #[test]
    fn exactly_one_of_a_racing_start_and_cancel_wins() {
        for _ in 0..200 {
            let gate = std::sync::Arc::new(WriteGate::new());
            let worker = {
                let gate = std::sync::Arc::clone(&gate);
                std::thread::spawn(move || gate.start())
            };
            let cancel = gate.cancel();
            let start = worker.join().unwrap_or(StartWrite::Skip);
            let ran = start == StartWrite::Run;
            let cancelled = cancel == CancelWrite::Cancelled;
            assert_ne!(ran, cancelled, "exactly one wins: {start:?} {cancel:?}");
        }
    }
}
