// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Finishing recordings when the application quits.
//!
//! Two paths reach this: the event loop's exit notification, which is the only one
//! that runs when the platform ends the process itself (macOS Cmd+Q), and the code
//! after `gui::run` returns, which covers every exit that never reaches the
//! notification. Whichever comes first does the work; the other does nothing, so a
//! failure is reported once.

use freminal_terminal_emulator::recording::{FinishOutcome, RecordingSwap, finish_recordings};
use std::sync::Once;

/// Longest wait at exit for recordings to write their index and footer.
///
/// Bounded so a writer that is stuck (a full disk, a slow network mount) cannot
/// keep the application from quitting.
const RECORDING_EXIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Stop recording through `swap` and wait for the files to be finished, at most once
/// per process; later calls do nothing.
///
/// Detached PTY threads keep clones of the swap, so a writer only sees its channel
/// close once the handle is removed from it; this does that and waits for the
/// footers, which the process exit would otherwise cut off. `swap` must be the one
/// the application records through.
pub fn finish_recordings_once(swap: &RecordingSwap) {
    static FINISHED: Once = Once::new();
    finish_once(&FINISHED, || {
        finish_recordings(swap, RECORDING_EXIT_TIMEOUT)
    });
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
}
