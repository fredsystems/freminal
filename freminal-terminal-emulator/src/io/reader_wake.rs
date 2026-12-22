// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Waking a pane's PTY reader thread so the pane's terminal can hang up.
//!
//! The reader thread holds its own descriptor for the master side of the
//! pseudo-terminal and would otherwise stay blocked in `read()` until the child
//! writes or every slave descriptor closes. POSIX says the last close of a
//! pseudo-terminal master hangs the line up: afterwards reads from the terminal
//! return end of file and writes fail with `EIO`. With the reader parked in
//! `read()` the master is never closed for the last time, so a process that
//! still holds the terminal (a job that ignores `SIGHUP`) would keep a working
//! terminal after its pane closed, and the reader thread would never end.
//!
//! The reader therefore waits for either of two things before each read: output
//! on its master descriptor, or a wake from the writer thread. The wake is the
//! closing of a pipe's write end ([`ReaderStop::stop`]); no byte is written, so
//! a writer thread that unwinds wakes the reader as well. On a wake the reader
//! lets go of its master descriptor, and the writer thread's drop of the master
//! is then the last close.
//!
//! The wait uses `filedescriptor::poll`, which has no timeout here: an idle
//! pane blocks in the kernel and uses no CPU. It is `poll(2)` on Linux and the
//! BSDs and `select(2)` on macOS, where `poll(2)` does not support devices. A
//! descriptor at or above `FD_SETSIZE` makes `select(2)` fail; the reader then
//! reports it ([`ReaderWake::report_unwakeable`]) and goes back to blocking
//! reads, and [`ReaderStop::stop`] does not wait for it.

use std::os::fd::{AsRawFd, BorrowedFd};

use crossbeam_channel::{Receiver, Sender};
use filedescriptor::{FileDescriptor, POLLIN, Pipe, pollfd};

use super::pty::PtyInitError;

/// What the reader thread found when it waited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    /// The master descriptor has output (or end of file) to read.
    Output,
    /// The pane closed: the reader must let go of its master descriptor.
    Woken,
    /// The wait itself failed; the reader must fall back to blocking reads.
    Unwakeable,
}

/// What one pass of the readiness check decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PollOutcome {
    /// The wait has an answer.
    Ready(Readiness),
    /// The wait was interrupted or returned nothing; wait again.
    Retry,
}

/// Sent by the reader when it can no longer wait for the wake, so
/// [`ReaderStop::stop`] does not wait for a reader that is blocked in `read()`.
#[derive(Debug, Clone, Copy)]
pub struct ReaderUnwakeable;

/// The reader thread's half: it waits on this, and holding it is what keeps
/// [`ReaderStop::stop`] waiting.
#[derive(Debug)]
pub struct ReaderWake {
    wake: FileDescriptor,
    released: Sender<ReaderUnwakeable>,
}

/// The writer thread's half: ends the reader's wait.
#[derive(Debug)]
pub struct ReaderStop {
    wake: FileDescriptor,
    released: Receiver<ReaderUnwakeable>,
}

/// Make the two halves of a reader wake.
///
/// # Errors
/// Returns [`PtyInitError::Spawn`] if the pipe cannot be created.
pub fn reader_wake() -> Result<(ReaderWake, ReaderStop), PtyInitError> {
    let pipe = Pipe::new()
        .map_err(|e| PtyInitError::Spawn(format!("create the PTY reader's wake pipe: {e}")))?;
    let (released_tx, released_rx) = crossbeam_channel::bounded::<ReaderUnwakeable>(1);
    Ok((
        ReaderWake {
            wake: pipe.read,
            released: released_tx,
        },
        ReaderStop {
            wake: pipe.write,
            released: released_rx,
        },
    ))
}

/// Decide what a readiness check meant. `wake_revents` and `output_revents` are
/// the events reported for the wake pipe and the master descriptor.
///
/// A wake wins over output: the pane is closed and its output is discarded.
fn classify_poll(
    result: &filedescriptor::Result<usize>,
    wake_revents: i16,
    output_revents: i16,
) -> PollOutcome {
    match result {
        Err(filedescriptor::Error::Poll(e)) if e.kind() == std::io::ErrorKind::Interrupted => {
            PollOutcome::Retry
        }
        Err(_) => PollOutcome::Ready(Readiness::Unwakeable),
        Ok(_) if wake_revents != 0 => PollOutcome::Ready(Readiness::Woken),
        Ok(_) if output_revents != 0 => PollOutcome::Ready(Readiness::Output),
        Ok(_) => PollOutcome::Retry,
    }
}

impl ReaderWake {
    /// Block until `output` is readable, the writer thread wakes this reader,
    /// or the wait fails. No timeout: an idle pane uses no CPU.
    pub fn wait(&self, output: BorrowedFd<'_>) -> Readiness {
        loop {
            let mut fds = [
                pollfd {
                    fd: self.wake.as_raw_fd(),
                    events: POLLIN,
                    revents: 0,
                },
                pollfd {
                    fd: output.as_raw_fd(),
                    events: POLLIN,
                    revents: 0,
                },
            ];
            let result = filedescriptor::poll(&mut fds, None);
            if let PollOutcome::Ready(readiness) =
                classify_poll(&result, fds[0].revents, fds[1].revents)
            {
                return readiness;
            }
        }
    }

    /// Tell [`ReaderStop::stop`] not to wait: this reader is now in a blocking
    /// read and cannot be woken.
    pub fn report_unwakeable(&self) {
        // Full or disconnected: the stop side already has its answer.
        let _ = self.released.try_send(ReaderUnwakeable);
    }
}

impl ReaderStop {
    /// Wake the reader, then wait until it has let go of its master descriptor
    /// (it dropped its [`ReaderWake`]) or has reported that it cannot be woken.
    ///
    /// Dropping the write end is the wake: the reader's wait sees the pipe
    /// hang up. This is what makes the writer thread's later drop of the
    /// master the last close of the master, so the kernel hangs the line up.
    pub fn stop(self) {
        let Self { wake, released } = self;
        drop(wake);
        // `Err` is the reader thread's drop of its `ReaderWake`; `Ok` is its
        // report that it fell back to blocking reads. Either way, return.
        let _ = released.recv();
    }
}

#[cfg(test)]
mod tests {
    use super::{PollOutcome, ReaderStop, ReaderWake, Readiness, classify_poll, reader_wake};
    use filedescriptor::{Error, POLLHUP, POLLIN, Pipe};
    use std::io::Write;
    use std::os::fd::AsFd;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    /// Upper bound on every wait in these tests; never a pause.
    const DEADLINE: Duration = Duration::from_secs(10);

    fn pipe() -> Pipe {
        Pipe::new().expect("pipe")
    }

    fn wake_pair() -> (ReaderWake, ReaderStop) {
        let Ok(pair) = reader_wake() else {
            panic!("reader_wake failed");
        };
        pair
    }

    #[test]
    fn output_ready_is_reported_as_output() {
        let (wake, _stop) = wake_pair();
        let mut output = pipe();
        output.write.write_all(b"x").expect("write");

        assert_eq!(wake.wait(output.read.as_fd()), Readiness::Output);
    }

    #[test]
    fn a_dropped_write_end_is_reported_as_woken() {
        let (wake, stop) = wake_pair();
        let output = pipe();
        // `stop` would wait for the reader half, so only the write end goes.
        let ReaderStop { wake: write, .. } = stop;
        drop(write);

        assert_eq!(wake.wait(output.read.as_fd()), Readiness::Woken);
    }

    #[test]
    fn a_wake_wins_over_output() {
        let (wake, stop) = wake_pair();
        let mut output = pipe();
        output.write.write_all(b"x").expect("write");
        let ReaderStop { wake: write, .. } = stop;
        drop(write);

        assert_eq!(wake.wait(output.read.as_fd()), Readiness::Woken);
    }

    #[test]
    fn a_reader_blocked_in_wait_is_woken_by_stop() {
        let (wake, stop) = wake_pair();
        let output = pipe();
        let (done_tx, done_rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let readiness = wake.wait(output.read.as_fd());
            let _ = done_tx.send(readiness);
            // `wake` drops here, which is what lets `stop` return.
        });

        stop.stop();

        assert_eq!(done_rx.recv_timeout(DEADLINE), Ok(Readiness::Woken));
        reader.join().expect("reader thread");
    }

    #[test]
    fn stop_returns_only_after_the_reader_half_is_dropped() {
        let (wake, stop) = wake_pair();
        let released = Arc::new(AtomicBool::new(false));
        let released_by_stopper = Arc::clone(&released);
        let (done_tx, done_rx) = mpsc::channel();
        let stopper = std::thread::spawn(move || {
            stop.stop();
            let _ = done_tx.send(released_by_stopper.load(Ordering::SeqCst));
        });

        released.store(true, Ordering::SeqCst);
        drop(wake);

        assert_eq!(
            done_rx.recv_timeout(DEADLINE),
            Ok(true),
            "stop returned before the reader half was dropped"
        );
        stopper.join().expect("stopper thread");
    }

    #[test]
    fn stop_returns_on_an_unwakeable_report_while_the_reader_half_lives() {
        let (wake, stop) = wake_pair();
        let (done_tx, done_rx) = mpsc::channel();
        let stopper = std::thread::spawn(move || {
            stop.stop();
            let _ = done_tx.send(());
        });

        wake.report_unwakeable();

        assert!(done_rx.recv_timeout(DEADLINE).is_ok());
        stopper.join().expect("stopper thread");
        drop(wake);
    }

    fn poll_error(kind: std::io::ErrorKind) -> filedescriptor::Result<usize> {
        Err(Error::Poll(std::io::Error::from(kind)))
    }

    #[test]
    fn an_interrupted_poll_is_retried() {
        assert_eq!(
            classify_poll(&poll_error(std::io::ErrorKind::Interrupted), 0, 0),
            PollOutcome::Retry
        );
    }

    #[test]
    fn any_other_poll_error_is_unwakeable() {
        assert_eq!(
            classify_poll(&poll_error(std::io::ErrorKind::InvalidInput), 0, 0),
            PollOutcome::Ready(Readiness::Unwakeable)
        );
    }

    #[test]
    fn a_poll_with_no_events_is_retried() {
        assert_eq!(classify_poll(&Ok(0), 0, 0), PollOutcome::Retry);
    }

    #[test]
    fn output_events_are_output_and_wake_events_win() {
        assert_eq!(
            classify_poll(&Ok(1), 0, POLLIN),
            PollOutcome::Ready(Readiness::Output)
        );
        assert_eq!(
            classify_poll(&Ok(1), POLLHUP, 0),
            PollOutcome::Ready(Readiness::Woken)
        );
        assert_eq!(
            classify_poll(&Ok(2), POLLHUP, POLLIN),
            PollOutcome::Ready(Readiness::Woken)
        );
    }
}
