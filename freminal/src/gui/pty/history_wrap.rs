// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! When the consumer thread wraps the history a column switch left at another
//! width: once for each quiet period of the program's output.
//!
//! Wrapping costs what the history costs, and a program can switch columns as
//! often as it writes, so it waits until no output has been handled for a
//! whole interval. This is a timer of its own: the idle tick's timer also
//! carries deadlines (progress, synchronized update, graphics hold, image
//! request) that fire while output is still arriving, and those must neither
//! cause the wrap nor put it off.

use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, at, never};
use freminal_terminal_emulator::interface::TerminalEmulator;

/// Whether a column switch has left the history to be wrapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HistoryWrapDue {
    Due,
    NotDue,
}

impl HistoryWrapDue {
    pub(super) fn of(emulator: &TerminalEmulator) -> Self {
        if emulator.internal.handler.history_wrap_due() {
            Self::Due
        } else {
            Self::NotDue
        }
    }
}

/// Whether program output is waiting to be handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OutputQueue {
    Waiting,
    Empty,
}

/// What to do when the quiet period has run out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Expiry {
    Wrap,
    /// Output is waiting, so there was no pause, even when this thread was not
    /// run for the whole interval.
    WaitForOutput,
}

impl Expiry {
    pub(super) const fn with(queue: OutputQueue) -> Self {
        match queue {
            OutputQueue::Waiting => Self::WaitForOutput,
            OutputQueue::Empty => Self::Wrap,
        }
    }
}

/// When the quiet period ends, decided from the instants it is given.
#[derive(Debug)]
struct QuietPeriod {
    ends: Option<Instant>,
    quiet: Duration,
}

impl QuietPeriod {
    const fn new(quiet: Duration) -> Self {
        Self { ends: None, quiet }
    }

    /// Output has been handled at `now`: the quiet period starts again.
    fn after_output(&mut self, due: HistoryWrapDue, now: Instant) {
        self.ends = None;
        self.after_other(due, now);
    }

    /// Something that was not output has happened (input, a deadline). Starts
    /// the period if a wrap has become due and leaves a running one alone, and
    /// ends it when no wrap is due.
    fn after_other(&mut self, due: HistoryWrapDue, now: Instant) {
        self.ends = match due {
            HistoryWrapDue::NotDue => None,
            // A period too long to be an instant never ends.
            HistoryWrapDue::Due => self.ends.or_else(|| now.checked_add(self.quiet)),
        };
    }
}

/// The consumer thread's quiet-period timer for the history wrap.
#[derive(Debug)]
pub(super) struct HistoryWrapTimer {
    period: QuietPeriod,
    /// Yields at `period.ends`, and never while there is none.
    deadline: Receiver<Instant>,
}

impl HistoryWrapTimer {
    /// A timer that fires `quiet` after the last output, and is off until a
    /// wrap is due.
    pub(super) const fn new(quiet: Duration) -> Self {
        Self {
            period: QuietPeriod::new(quiet),
            deadline: never(),
        }
    }

    /// The channel to wait on; it never yields while the timer is off.
    pub(super) const fn deadline(&self) -> &Receiver<Instant> {
        &self.deadline
    }

    /// Output has been handled: the quiet period starts again.
    pub(super) fn after_output(&mut self, emulator: &TerminalEmulator) {
        let before = self.period.ends;
        self.period
            .after_output(HistoryWrapDue::of(emulator), Instant::now());
        self.rearm(before);
    }

    /// Something that was not output has happened (input, a deadline).
    pub(super) fn after_other(&mut self, emulator: &TerminalEmulator) {
        let before = self.period.ends;
        self.period
            .after_other(HistoryWrapDue::of(emulator), Instant::now());
        self.rearm(before);
    }

    fn rearm(&mut self, before: Option<Instant>) {
        if self.period.ends != before {
            self.deadline = self.period.ends.map_or_else(never, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUIET: Duration = Duration::from_millis(100);

    fn later(now: Instant, millis: u64) -> Instant {
        now + Duration::from_millis(millis)
    }

    #[test]
    fn output_starts_the_quiet_period_again() {
        let start = Instant::now();
        let mut period = QuietPeriod::new(QUIET);
        period.after_output(HistoryWrapDue::Due, start);
        assert_eq!(period.ends, Some(later(start, 100)));

        period.after_output(HistoryWrapDue::Due, later(start, 60));
        assert_eq!(period.ends, Some(later(start, 160)));
    }

    /// A synchronized update, graphics hold, progress or image request
    /// deadline, and input, neither put the wrap off nor bring it forward.
    #[test]
    fn what_is_not_output_leaves_a_running_period_alone() {
        let start = Instant::now();
        let mut period = QuietPeriod::new(QUIET);
        period.after_output(HistoryWrapDue::Due, start);

        for millis in [1, 60, 99, 500] {
            period.after_other(HistoryWrapDue::Due, later(start, millis));
            assert_eq!(period.ends, Some(later(start, 100)), "{millis}");
        }
    }

    #[test]
    fn a_wrap_that_becomes_due_without_output_starts_the_period() {
        let start = Instant::now();
        let mut period = QuietPeriod::new(QUIET);
        period.after_other(HistoryWrapDue::Due, start);
        assert_eq!(period.ends, Some(later(start, 100)));
    }

    #[test]
    fn nothing_due_stops_the_period() {
        let start = Instant::now();
        let mut period = QuietPeriod::new(QUIET);
        period.after_output(HistoryWrapDue::NotDue, start);
        assert_eq!(period.ends, None);

        period.after_output(HistoryWrapDue::Due, start);
        period.after_other(HistoryWrapDue::NotDue, later(start, 1));
        assert_eq!(period.ends, None);
    }

    #[test]
    fn output_waiting_when_the_period_ends_is_not_a_pause() {
        assert_eq!(Expiry::with(OutputQueue::Waiting), Expiry::WaitForOutput);
        assert_eq!(Expiry::with(OutputQueue::Empty), Expiry::Wrap);
    }
}
