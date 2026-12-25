// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Finishing recordings when the application quits.
//!
//! Three paths reach this: the event loop's exit notification, which is the only one
//! that runs when the platform ends the process itself (macOS Cmd+Q), the code
//! after `gui::run` returns, which covers every exit that never reaches the
//! notification, and [`exit_fatally`], which the GUI calls where it must end the
//! process on an unrecoverable error. Whichever comes first does the work; the
//! others do nothing, so a failure is reported once.

use freminal_terminal_emulator::recording::{
    FinishOutcome, RecordingSwap, finish_recordings, flush_active_recordings,
};
use std::sync::{Once, OnceLock};
use std::time::Duration;

/// Longest wait at exit for recordings to write their index and footer.
///
/// Bounded so a writer that is stuck (a full disk, a slow network mount) cannot
/// keep the application from quitting.
const RECORDING_EXIT_TIMEOUT: Duration = Duration::from_secs(2);

/// Makes the finish run at most once per process, whichever exit path gets there first.
static FINISHED: Once = Once::new();

/// The swap the application records through, for exits that have no other way to
/// reach it.
static EXIT_SWAP: OnceLock<RecordingSwap> = OnceLock::new();

/// Remember `swap` so [`exit_fatally`] can finish the recordings made through it.
///
/// `swap` must be the one the application records through. Only the first
/// registration counts; a later one is ignored.
pub fn register_exit_swap(swap: &RecordingSwap) {
    let _ = EXIT_SWAP.set(RecordingSwap::clone(swap));
}

/// Stop recording through `swap` and wait for the files to be finished, at most once
/// per process; later calls do nothing.
///
/// Detached PTY threads keep clones of the swap, so a writer only sees its channel
/// close once the handle is removed from it; this does that and waits for the
/// footers, which the process exit would otherwise cut off. `swap` must be the one
/// the application records through.
pub fn finish_recordings_once(swap: &RecordingSwap) {
    finish_once(&FINISHED, || {
        finish_recordings(swap, RECORDING_EXIT_TIMEOUT)
    });
}

/// Finish the recordings and end the process with `code`.
///
/// For errors the GUI cannot recover from. A bare `process::exit` would cut off the
/// recording writers before they write their index and footer.
pub fn exit_fatally(code: i32) -> ! {
    finish_before_fatal_exit(EXIT_SWAP.get(), &FINISHED, RECORDING_EXIT_TIMEOUT);
    std::process::exit(code)
}

/// The finishing step of [`exit_fatally`].
///
/// With a registered swap this is the normal quit's finish, so the footer is
/// written. Without one the handles cannot be released, so the open block is written
/// out instead and the file stays readable up to it.
fn finish_before_fatal_exit(swap: Option<&RecordingSwap>, once: &Once, timeout: Duration) {
    match swap {
        Some(swap) => finish_once(once, || finish_recordings(swap, timeout)),
        None => flush_active_recordings(timeout),
    }
}

/// Run `finish` the first time `once` is used and log what it reports.
fn finish_once(once: &Once, finish: impl FnOnce() -> FinishOutcome) {
    once.call_once(|| match finish() {
        FinishOutcome::AllFinished => {}
        FinishOutcome::TimedOut => {
            warn!("A recording did not finish before exit; it may lack its index and footer");
        }
        FinishOutcome::WriterFailed => {
            warn!("A recording could not be written completely; the file may be damaged");
        }
    });
}

/// Serialises the tests that start recording writers.
///
/// Writers share one process-wide registry, which `finish_recordings` and
/// `flush_active_recordings` walk, so under plain `cargo test` (threads, not one
/// process per test) such tests must not overlap. Poison-tolerant: one failing test
/// must not fail the others.
#[cfg(test)]
pub(crate) fn recording_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn the_finish_runs_the_first_time_only() {
        let once = Once::new();
        let calls = Cell::new(0);
        let finish = || {
            calls.set(calls.get() + 1);
            FinishOutcome::AllFinished
        };

        finish_once(&once, finish);
        finish_once(&once, finish);
        finish_once(&once, finish);
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn a_failure_is_reported_by_the_first_call_and_the_later_ones_do_nothing() {
        let once = Once::new();
        let calls = Cell::new(0);

        finish_once(&once, || {
            calls.set(calls.get() + 1);
            FinishOutcome::WriterFailed
        });
        finish_once(&once, || {
            calls.set(calls.get() + 1);
            FinishOutcome::TimedOut
        });
        assert_eq!(calls.get(), 1);
    }

    fn metadata() -> freminal_terminal_emulator::recording::RecordingMetadata {
        freminal_terminal_emulator::recording::RecordingMetadata {
            freminal_version: "test".to_string(),
            created_at: 0,
            term: "xterm-256color".to_string(),
            initial_topology: freminal_terminal_emulator::recording::TopologySnapshot {
                windows: vec![],
            },
            scrollback_limit: 100,
        }
    }

    fn event() -> freminal_terminal_emulator::recording::EventPayload {
        freminal_terminal_emulator::recording::EventPayload::WindowClose { window_id: 0 }
    }

    const LIMIT: Duration = Duration::from_secs(10);

    #[test]
    fn a_registered_swap_is_cleared_and_the_recording_gets_its_footer() {
        let _lock = recording_test_lock();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("fatal.frec");
        let (handle, mut join) =
            freminal_terminal_emulator::recording::start_recording(&path, metadata(), 64).unwrap();
        handle.emit(event());
        let swap = freminal_terminal_emulator::recording::empty_recording_swap();
        swap.store(Some(std::sync::Arc::new(handle)));

        finish_before_fatal_exit(Some(&swap), &Once::new(), LIMIT);

        // Checked before the join: the process exits as soon as the helper
        // returns, so the footer must already be there, not merely on its way.
        assert!(swap.load().is_none());
        assert!(freminal_terminal_emulator::recording::parse_recording(&path).is_ok());
        join.join();
    }

    #[test]
    fn a_second_fatal_finish_with_the_same_once_does_nothing() {
        let _lock = recording_test_lock();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let first = dir.path().join("first.frec");
        let second = dir.path().join("second.frec");
        let once = Once::new();

        let (h1, mut j1) =
            freminal_terminal_emulator::recording::start_recording(&first, metadata(), 64).unwrap();
        let swap1 = freminal_terminal_emulator::recording::empty_recording_swap();
        swap1.store(Some(std::sync::Arc::new(h1)));
        finish_before_fatal_exit(Some(&swap1), &once, LIMIT);
        j1.join();

        let (h2, mut j2) =
            freminal_terminal_emulator::recording::start_recording(&second, metadata(), 64)
                .unwrap();
        let swap2 = freminal_terminal_emulator::recording::empty_recording_swap();
        swap2.store(Some(std::sync::Arc::new(h2)));
        finish_before_fatal_exit(Some(&swap2), &once, LIMIT);

        assert!(swap1.load().is_none());
        assert!(
            swap2.load().is_some(),
            "the second call must not clear its swap"
        );

        swap2.store(None);
        j2.join();
    }

    #[test]
    fn without_a_swap_the_open_block_is_written() {
        let _lock = recording_test_lock();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("flush.frec");
        let (handle, mut join) =
            freminal_terminal_emulator::recording::start_recording(&path, metadata(), 64).unwrap();
        // The writer answers a flush only after its header is on disk and while no
        // block is open, so the file then holds exactly the header.
        flush_active_recordings(LIMIT);
        let before = std::fs::metadata(&path).unwrap().len();
        assert!(before > 0, "the header must be on disk");

        handle.emit(event());
        finish_before_fatal_exit(None, &Once::new(), LIMIT);

        let after = std::fs::metadata(&path).unwrap().len();
        assert!(
            after > before,
            "the open block must be written: {before} -> {after}"
        );
        drop(handle);
        join.join();
    }
}
