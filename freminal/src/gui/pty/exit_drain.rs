// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! How much more of a pane's output the PTY consumer thread takes once the
//! pane's program has ended.
//!
//! The thread applies that output in its ordinary loop, in batches, so the
//! pane keeps publishing and taking input. [`ExitDrain`] only says when there
//! is no more to wait for.

use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use freminal_terminal_emulator::io::ChildExitStatus;

/// How long the drain waits for more output, once the two rounds of reads that
/// have no limit are applied (see [`ExitDrain`]), before it decides the output
/// has ended.
const EXIT_DRAIN_IDLE: Duration = Duration::from_millis(200);

/// The longest the drain keeps taking output after those two rounds. A
/// background job that keeps the terminal open and writes more often than
/// [`EXIT_DRAIN_IDLE`] would otherwise keep the drain going forever, and the
/// pane would neither close nor hold. It does not limit the two rounds: they
/// hold the ended program's last output, which must be applied in full, or the
/// last lines of a held pane would go missing.
const EXIT_DRAIN_TOTAL: Duration = Duration::from_secs(1);

/// How far the drain has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrainProgress {
    /// This many of the reads queued at the exit are still to be applied. No
    /// time limit runs.
    Queued(usize),
    /// The reads queued at the exit are applied, and this many of those that
    /// were waiting by then are still to be. No time limit runs.
    ArrivedMeanwhile(usize),
    /// Both rounds are applied. Only output that arrives later is left, and it
    /// is waited for until either of these.
    Later {
        /// [`EXIT_DRAIN_TOTAL`] after the second round was done.
        total_deadline: Instant,
        /// [`EXIT_DRAIN_IDLE`] after the last batch of reads.
        idle_deadline: Instant,
    },
}

impl DrainProgress {
    /// The limits as they start, `now` being when the last round was done.
    fn later(now: Instant) -> Self {
        Self::Later {
            total_deadline: now + EXIT_DRAIN_TOTAL,
            idle_deadline: now + EXIT_DRAIN_IDLE,
        }
    }
}

/// The drain of a pane's output after its program ended. Two rounds of reads
/// are applied however long they take:
///
/// 1. the reads queued at the exit;
/// 2. the reads waiting when those are done. The reader may have been blocked
///    on a full channel at the exit, with the program's last output still in
///    its hand or in the kernel. It can go on reading while the first round is
///    applied, so that output is normally on the channel by then. If the reader
///    has not run meanwhile, the output falls under the limits below.
///
/// There is no third round, so a background job that writes for ever cannot
/// keep the drain going; the channel's capacity bounds each round. Reads that
/// arrive later are applied until none arrives for [`EXIT_DRAIN_IDLE`] or
/// [`EXIT_DRAIN_TOTAL`] has passed. The read channel closing also ends the
/// drain, which the caller sees for itself.
///
/// The time is passed in, so no method reads a clock.
#[derive(Debug, Clone, Copy)]
pub(super) struct ExitDrain {
    status: ChildExitStatus,
    progress: DrainProgress,
}

impl ExitDrain {
    /// The drain of a program that ended with `status`, with `queued` reads
    /// waiting to be applied.
    pub(super) fn start(status: ChildExitStatus, queued: usize, now: Instant) -> Self {
        let progress = if queued == 0 {
            DrainProgress::later(now)
        } else {
            DrainProgress::Queued(queued)
        };
        Self { status, progress }
    }

    /// How the program ended.
    pub(super) const fn status(&self) -> ChildExitStatus {
        self.status
    }

    /// A batch of `reads` reads has been taken off `queue`. `let_go` applies
    /// whatever output of them is still held.
    ///
    /// The queue and the clock are looked at only after that. Letting go can
    /// take as long as a slow read does, and the reader goes on meanwhile: a
    /// read that arrives then still belongs to the second round, and the limits
    /// must not run while held output is being applied.
    pub(super) fn finish_batch<T>(
        &mut self,
        reads: usize,
        queue: &Receiver<T>,
        let_go: impl FnOnce(),
        clock: impl FnOnce() -> Instant,
    ) {
        let_go();
        self.note_batch(reads, queue.len(), clock());
    }

    /// A batch of `reads` reads has been applied, and `waiting` reads are on
    /// the channel now. Reads come off the channel in order, so a round is done
    /// before anything behind it; a batch may also hold reads past the round.
    fn note_batch(&mut self, reads: usize, waiting: usize, now: Instant) {
        self.progress = match self.progress {
            DrainProgress::Queued(left) if left > reads => DrainProgress::Queued(left - reads),
            DrainProgress::Queued(_) if waiting > 0 => DrainProgress::ArrivedMeanwhile(waiting),
            DrainProgress::ArrivedMeanwhile(left) if left > reads => {
                DrainProgress::ArrivedMeanwhile(left - reads)
            }
            DrainProgress::Queued(_) | DrainProgress::ArrivedMeanwhile(_) => {
                DrainProgress::later(now)
            }
            DrainProgress::Later { total_deadline, .. } => DrainProgress::Later {
                total_deadline,
                idle_deadline: now + EXIT_DRAIN_IDLE,
            },
        };
    }

    /// How the program ended, if the drain is over at `now` with `waiting`
    /// reads on the channel. A read that is waiting has arrived in time, so the
    /// idle limit ends the drain only when there is none.
    pub(super) fn status_if_over(&self, now: Instant, waiting: usize) -> Option<ChildExitStatus> {
        match self.progress {
            DrainProgress::Queued(_) | DrainProgress::ArrivedMeanwhile(_) => None,
            DrainProgress::Later {
                total_deadline,
                idle_deadline,
            } => (now >= total_deadline || (waiting == 0 && now >= idle_deadline))
                .then_some(self.status),
        }
    }

    /// How long from `now`, with `waiting` reads on the channel, until time
    /// alone could end the drain. `None` while a round's reads remain.
    fn time_to_limit(&self, now: Instant, waiting: usize) -> Option<Duration> {
        match self.progress {
            DrainProgress::Queued(_) | DrainProgress::ArrivedMeanwhile(_) => None,
            DrainProgress::Later {
                total_deadline,
                idle_deadline,
            } => {
                // An idle limit that has passed with a read waiting can end
                // nothing until that read is taken, which restarts it. A timer
                // for it would fire at once, over and over.
                let deadline = if waiting > 0 && now >= idle_deadline {
                    total_deadline
                } else {
                    total_deadline.min(idle_deadline)
                };
                Some(deadline.saturating_duration_since(now))
            }
        }
    }
}

/// The timer the consumer loop waits on for `drain`'s limits: `never()` with no
/// drain, or while a round's reads remain.
pub(super) fn exit_drain_timer(
    drain: Option<&ExitDrain>,
    now: Instant,
    waiting: usize,
) -> Receiver<Instant> {
    drain
        .and_then(|drain| drain.time_to_limit(now, waiting))
        .map_or_else(crossbeam_channel::never, crossbeam_channel::after)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: ChildExitStatus = ChildExitStatus::Exited(3);
    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_drain_is_never_over_while_reads_queued_at_the_exit_remain() {
        let start = Instant::now();
        let mut drain = ExitDrain::start(STATUS, 3, start);
        let late = start + Duration::from_secs(3600);

        for waiting in [0, 3] {
            assert_eq!(drain.status_if_over(late, waiting), None);
            assert_eq!(drain.time_to_limit(late, waiting), None);
        }
        drain.note_batch(2, 1, late);
        assert_eq!(drain.status_if_over(late + EXIT_DRAIN_TOTAL, 0), None);
    }

    #[test]
    fn the_limits_start_once_the_last_queued_read_is_applied() {
        let start = Instant::now();
        let mut drain = ExitDrain::start(STATUS, 3, start);
        let done = start + Duration::from_secs(10);
        // The batch that finishes the queued reads also holds later ones.
        drain.note_batch(2, 1, start);
        drain.note_batch(5, 0, done);

        assert_eq!(
            drain.status_if_over(done + EXIT_DRAIN_IDLE.saturating_sub(MS), 0),
            None
        );
        assert_eq!(
            drain.status_if_over(done + EXIT_DRAIN_IDLE, 0),
            Some(STATUS)
        );
        assert_eq!(
            drain.status_if_over(done + EXIT_DRAIN_TOTAL.saturating_sub(MS), 1),
            None
        );
        assert_eq!(
            drain.status_if_over(done + EXIT_DRAIN_TOTAL, 1),
            Some(STATUS)
        );
    }

    #[test]
    fn the_reads_waiting_once_the_queued_ones_are_done_have_no_limit_either() {
        let start = Instant::now();
        let mut drain = ExitDrain::start(STATUS, 2, start);
        let late = start + Duration::from_secs(3600);
        drain.note_batch(2, 5, late);

        for waiting in [0, 5] {
            assert_eq!(drain.status_if_over(late, waiting), None);
            assert_eq!(drain.time_to_limit(late, waiting), None);
        }
        drain.note_batch(4, 1, late + EXIT_DRAIN_TOTAL);
        assert_eq!(drain.status_if_over(late + EXIT_DRAIN_TOTAL * 2, 0), None);
    }

    #[test]
    fn reads_that_arrive_while_held_output_is_let_go_have_no_limit() {
        let start = Instant::now();
        let mut drain = ExitDrain::start(STATUS, 1, start);
        let (tx, rx) = crossbeam_channel::unbounded();
        // Nothing waits when the last queued read has been taken. Two more
        // arrive while the output it held is let go.
        drain.finish_batch(
            1,
            &rx,
            || {
                for read in 0..2 {
                    tx.send(read).unwrap();
                }
            },
            || start,
        );

        let late = start + EXIT_DRAIN_TOTAL * 2;
        assert_eq!(drain.status_if_over(late, rx.len()), None);
        rx.recv().unwrap();
        drain.finish_batch(1, &rx, || {}, || late);
        assert_eq!(drain.status_if_over(late, rx.len()), None);
        rx.recv().unwrap();
        drain.finish_batch(1, &rx, || {}, || late);
        // Both are applied, so the limits run from here.
        assert_eq!(
            drain.status_if_over(late + EXIT_DRAIN_IDLE, rx.len()),
            Some(STATUS)
        );
    }

    #[test]
    fn the_limits_start_after_held_output_is_let_go() {
        let start = Instant::now();
        let now = std::cell::Cell::new(start);
        let mut drain = ExitDrain::start(STATUS, 1, start);
        let (_tx, rx) = crossbeam_channel::unbounded::<()>();
        // Letting go takes longer than both limits.
        let done = start + EXIT_DRAIN_TOTAL * 2;
        drain.finish_batch(1, &rx, || now.set(done), || now.get());

        assert_eq!(drain.status_if_over(done, 0), None);
        assert_eq!(
            drain.status_if_over(done + EXIT_DRAIN_IDLE, 0),
            Some(STATUS)
        );
    }

    #[test]
    fn there_is_no_third_round_without_a_limit() {
        let start = Instant::now();
        let mut drain = ExitDrain::start(STATUS, 2, start);
        drain.note_batch(2, 5, start);
        // More is waiting when the second round is done.
        drain.note_batch(5, 7, start);

        assert_eq!(
            drain.status_if_over(start + EXIT_DRAIN_TOTAL, 7),
            Some(STATUS)
        );
    }

    #[test]
    fn with_nothing_waiting_after_the_queued_reads_the_limits_start_at_once() {
        let start = Instant::now();
        let mut drain = ExitDrain::start(STATUS, 2, start);
        drain.note_batch(2, 0, start);

        assert_eq!(
            drain.status_if_over(start + EXIT_DRAIN_IDLE, 0),
            Some(STATUS)
        );
    }

    #[test]
    fn with_nothing_queued_at_the_exit_the_limits_start_at_once() {
        let start = Instant::now();
        let drain = ExitDrain::start(STATUS, 0, start);

        assert_eq!(drain.status_if_over(start, 0), None);
        assert_eq!(
            drain.status_if_over(start + EXIT_DRAIN_IDLE, 0),
            Some(STATUS)
        );
        assert_eq!(drain.time_to_limit(start, 0), Some(EXIT_DRAIN_IDLE));
    }

    #[test]
    fn each_batch_of_reads_restarts_the_idle_limit_but_not_the_total() {
        let start = Instant::now();
        let mut drain = ExitDrain::start(STATUS, 0, start);
        let mut now = start;
        while now + 150 * MS < start + EXIT_DRAIN_TOTAL {
            now += 150 * MS;
            assert_eq!(drain.status_if_over(now, 0), None);
            drain.note_batch(1, 0, now);
        }

        assert_eq!(
            drain.status_if_over(start + EXIT_DRAIN_TOTAL, 0),
            Some(STATUS)
        );
    }

    #[test]
    fn the_idle_limit_does_not_end_a_drain_with_a_read_waiting() {
        let start = Instant::now();
        let drain = ExitDrain::start(STATUS, 0, start);
        let idle = start + EXIT_DRAIN_IDLE + MS;

        assert_eq!(drain.status_if_over(idle, 1), None);
        // The passed idle limit must not arm a timer that fires at once.
        assert_eq!(
            drain.time_to_limit(idle, 1),
            Some(EXIT_DRAIN_TOTAL.saturating_sub(EXIT_DRAIN_IDLE + MS))
        );
        // With the channel empty it is due.
        assert_eq!(drain.time_to_limit(idle, 0), Some(Duration::ZERO));
    }

    #[test]
    fn the_timer_is_armed_only_while_a_limit_runs() {
        let start = Instant::now();
        let queued = ExitDrain::start(STATUS, 1, start);
        let later = ExitDrain::start(STATUS, 0, start);

        assert_eq!(exit_drain_timer(None, start, 0).capacity(), Some(0));
        assert_eq!(
            exit_drain_timer(Some(&queued), start, 1).capacity(),
            Some(0)
        );
        assert_eq!(exit_drain_timer(Some(&later), start, 0).capacity(), Some(1));
    }
}
