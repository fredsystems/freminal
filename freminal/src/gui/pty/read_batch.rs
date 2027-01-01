// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! How much of a pane's queued output the PTY consumer thread applies before it
//! publishes a snapshot, and what gets a turn after it has.

use std::time::Duration;

use crossbeam_channel::{Receiver, RecvError};
use freminal_terminal_emulator::io::{InputEvent, PtyRead};
use freminal_terminal_emulator::terminal_handler::InputHold;

use super::PublishCause;

/// Upper bound on how many *additional* queued `PtyRead` messages a single
/// [`drain_pty_reads`] call folds into one batch.
///
/// The blocking-recv'd message is always processed; this caps only the
/// non-blocking `try_recv` drain that follows. At the reader thread's 4096-byte
/// read buffer, 64 chunks is ~256 KiB of output per batch, comfortably more
/// than any single interactive redraw.
///
/// The channel the batch is drained from holds `PTY_READ_QUEUE_CAPACITY` (256)
/// reads, just under four batches of 65 (the read waited for plus these 64),
/// so a full batch can be drained without waiting for the reader.
const MAX_PTY_READ_BATCH: usize = 64;

/// How long one batch of reads may run before no further read is added to it,
/// so that what has been applied is published and waiting input gets a turn.
///
/// An ordinary full batch (plain lines, coloured log lines, full-screen
/// truecolour redraws) takes 5 to 7 ms on a fast desktop, so the limit does not
/// cut ordinary output there, and cuts it into a few parts on a machine several
/// times slower. A tighter limit publishes more often there; a looser one lets
/// slow output hold a key for longer. A read that costs more than the limit is
/// a batch of its own: one read is the least a batch can be, so a batch can
/// overrun the limit by one read.
///
/// The limit is a time and not a count of bytes because equal byte counts
/// differ in cost by more than a thousand times. A byte count small enough for
/// the worst case would publish after every read of ordinary output.
pub(super) const READ_BATCH_TIME_LIMIT: Duration = Duration::from_millis(16);

/// Feed a just-received `PtyRead`, and the `PtyRead`s already queued behind it,
/// into `sink`, in arrival order, in a single batch.
///
/// The consumer thread publishes (`build_snapshot`, `arc_swap.store`, repaint
/// request) once per batch. A single redraw from a full-screen TUI (btop, htop,
/// vim, less) exceeds the reader thread's 4096-byte buffer and so arrives as
/// several `PtyRead` messages; publishing each would rebuild the vertices and
/// repaint many times for one visible change.
///
/// `first` (the message the blocking `recv` already took) is always applied.
/// `sink` says after each read whether output is now held. Further queued
/// messages are taken with `try_recv` until output is held, the queue is empty,
/// [`MAX_PTY_READ_BATCH`] of them have been taken, or `elapsed` (the time since
/// the batch started) has reached `limit`. A producer that outpaces parsing
/// therefore cannot keep the consumer in here, away from input and the child's
/// exit. These checks come before a read is taken off the channel, so what is
/// left over stays queued, in order, for a later batch.
///
/// A held read is only stored, which costs almost nothing, so the time limit
/// would not end the batch. Everything stored is applied in one go when the
/// hold ends, with no publish and no input in between.
///
/// Ordering is preserved (crossbeam channels are FIFO), which both correct
/// escape-sequence parsing and byte-accurate recording require.
pub(super) fn drain_pty_reads<F>(
    first: PtyRead,
    rx: &Receiver<PtyRead>,
    limit: Duration,
    elapsed: impl Fn() -> Duration,
    mut sink: F,
) where
    F: FnMut(PtyRead) -> InputHold,
{
    let mut hold = sink(first);
    for _ in 0..MAX_PTY_READ_BATCH {
        if matches!(hold, InputHold::Held) || elapsed() >= limit {
            break;
        }
        match rx.try_recv() {
            Ok(read) => hold = sink(read),
            Err(_) => break,
        }
    }
}

/// The input event to serve before the consumer thread next waits on all of its
/// channels, if any.
///
/// `select!` picks at random among the channels that are ready, so while output
/// is always waiting a key could lose several times in a row. After a batch of
/// reads, one waiting input event is therefore taken directly. Only one (or, if
/// it is a resize, the run of resizes it starts and the event that ends the
/// run): the publish that follows is not a batch of reads, so a stream of input
/// cannot starve output or the child's exit either.
///
/// An empty and a closed channel both give `None`; the wait that follows is
/// what reports the close.
pub(super) fn input_waiting_after_batch(
    last_publish: PublishCause,
    input_rx: &Receiver<InputEvent>,
) -> Option<Result<InputEvent, RecvError>> {
    match last_publish {
        PublishCause::PtyRead => input_rx.try_recv().ok().map(Ok),
        PublishCause::Input => None,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use crossbeam_channel::unbounded;
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_terminal_emulator::interface::TerminalEmulator;
    use freminal_terminal_emulator::io::SelectionShape;

    use super::*;

    /// A clock that never advances, so a busy machine cannot cut a batch whose
    /// test is about something else.
    const fn stopped_clock() -> Duration {
        Duration::ZERO
    }

    /// A read identified by its `read_amount`.
    fn numbered_read(number: usize) -> PtyRead {
        PtyRead {
            buf: Vec::new(),
            read_amount: number,
        }
    }

    /// The numbers of the reads still queued, taking them all.
    fn queued_numbers(rx: &Receiver<PtyRead>) -> Vec<usize> {
        rx.try_iter().map(|read| read.read_amount).collect()
    }

    /// Run one batch over `rx` on a fake clock that each applied read advances
    /// by `cost`, and return the numbers of the reads applied.
    fn batch_of(rx: &Receiver<PtyRead>, cost: Duration, limit: Duration) -> Vec<usize> {
        let clock = Cell::new(Duration::ZERO);
        let mut applied = Vec::new();
        drain_pty_reads(
            rx.try_recv().unwrap(),
            rx,
            limit,
            || clock.get(),
            |read| {
                applied.push(read.read_amount);
                clock.set(clock.get() + cost);
                InputHold::Flowing
            },
        );
        applied
    }

    #[test]
    fn drain_pty_reads_processes_first_then_queue_in_order_exactly_once() {
        // The consumer must fold the blocking-recv'd chunk plus
        // every already-queued chunk into ONE batch, in FIFO order, each
        // exactly once, before the single trailing `post_event`. Collect the
        // read_amounts to prove order + exactly-once without touching a parser.
        let (tx, rx) = crossbeam_channel::unbounded::<PtyRead>();
        tx.send(PtyRead {
            buf: b"CD".to_vec(),
            read_amount: 2,
        })
        .unwrap();
        tx.send(PtyRead {
            buf: b"EF".to_vec(),
            read_amount: 3,
        })
        .unwrap();

        let first = PtyRead {
            buf: b"AB".to_vec(),
            read_amount: 1,
        };
        let mut seen: Vec<usize> = Vec::new();
        drain_pty_reads(first, &rx, READ_BATCH_TIME_LIMIT, stopped_clock, |read| {
            seen.push(read.read_amount);
            InputHold::Flowing
        });

        assert_eq!(
            seen,
            vec![1, 2, 3],
            "first message must be processed first, then the queue in FIFO order, each once"
        );
        assert!(rx.try_recv().is_err(), "the queue must be fully drained");
    }

    #[test]
    fn drain_pty_reads_single_message_processes_only_that_one() {
        // The common steady-state case: nothing queued behind the recv'd
        // message. Exactly one sink call, queue left empty.
        let (_tx, rx) = crossbeam_channel::unbounded::<PtyRead>();
        let first = PtyRead {
            buf: b"x".to_vec(),
            read_amount: 1,
        };
        let mut count = 0u32;
        drain_pty_reads(first, &rx, READ_BATCH_TIME_LIMIT, stopped_clock, |_read| {
            count += 1;
            InputHold::Flowing
        });
        assert_eq!(count, 1, "a lone message must be processed exactly once");
    }

    #[test]
    fn drain_pty_reads_caps_batch_and_leaves_remainder_queued() {
        // Responsiveness guard: a sustained producer must not keep the consumer
        // inside the drain forever. `drain_pty_reads` processes `first` plus at
        // most MAX_PTY_READ_BATCH queued messages, then returns so the caller's
        // `select!` loop can re-service input_rx / child_exit. Anything beyond
        // the cap stays queued for the next iteration.
        let (tx, rx) = crossbeam_channel::unbounded::<PtyRead>();
        // Queue far more than the cap behind the first message.
        let queued = MAX_PTY_READ_BATCH * 3;
        for _ in 0..queued {
            tx.send(PtyRead {
                buf: b"y".to_vec(),
                read_amount: 1,
            })
            .unwrap();
        }
        let first = PtyRead {
            buf: b"y".to_vec(),
            read_amount: 1,
        };
        let mut count = 0usize;
        drain_pty_reads(first, &rx, READ_BATCH_TIME_LIMIT, stopped_clock, |_read| {
            count += 1;
            InputHold::Flowing
        });

        // Exactly first (1) + MAX_PTY_READ_BATCH processed this call.
        assert_eq!(
            count,
            1 + MAX_PTY_READ_BATCH,
            "must process the first message plus at most MAX_PTY_READ_BATCH queued"
        );
        // The rest remain queued for the next select! iteration.
        assert_eq!(
            rx.len(),
            queued - MAX_PTY_READ_BATCH,
            "over-cap messages must stay queued, not be dropped"
        );
    }

    #[test]
    fn drain_pty_reads_feeds_emulator_bytes_in_order() {
        // End-to-end against a real headless emulator: three chunks whose
        // concatenation spells "ABCDEF" must be parsed as "ABCDEF" — an
        // out-of-order or duplicated feed would produce a different string.
        let (mut emu, _write_rx) = TerminalEmulator::new_headless(None);
        let (tx, rx) = crossbeam_channel::unbounded::<PtyRead>();
        tx.send(PtyRead {
            buf: b"CD".to_vec(),
            read_amount: 2,
        })
        .unwrap();
        tx.send(PtyRead {
            buf: b"EF".to_vec(),
            read_amount: 2,
        })
        .unwrap();

        let first = PtyRead {
            buf: b"AB".to_vec(),
            read_amount: 2,
        };
        drain_pty_reads(first, &rx, READ_BATCH_TIME_LIMIT, stopped_clock, |read| {
            emu.handle_incoming_data(&read.buf[0..read.read_amount]);
            emu.internal.handler.input_hold()
        });

        let text = emu.extract_selection_text(
            RowNumber::ZERO,
            0,
            RowNumber::ZERO,
            5,
            SelectionShape::Linear,
        );
        assert!(
            text.contains("ABCDEF"),
            "batched chunks must be parsed in arrival order; got: {text:?}"
        );
        assert!(rx.try_recv().is_err(), "the queue must be fully drained");
    }

    #[test]
    fn a_batch_stops_at_the_time_limit_and_leaves_the_rest_queued() {
        let (tx, rx) = unbounded::<PtyRead>();
        for number in 0..10 {
            tx.send(numbered_read(number)).unwrap();
        }

        let applied = batch_of(&rx, Duration::from_millis(5), Duration::from_millis(16));

        // 0, 5, 10 and 15 ms are under the limit; 20 ms is not.
        assert_eq!(applied, vec![0, 1, 2, 3]);
        assert_eq!(queued_numbers(&rx), vec![4, 5, 6, 7, 8, 9]);
    }

    #[test]
    fn a_batch_that_reaches_the_limit_exactly_stops() {
        let (tx, rx) = unbounded::<PtyRead>();
        for number in 0..5 {
            tx.send(numbered_read(number)).unwrap();
        }

        let applied = batch_of(&rx, Duration::from_millis(8), Duration::from_millis(16));

        assert_eq!(applied, vec![0, 1]);
        assert_eq!(queued_numbers(&rx), vec![2, 3, 4]);
    }

    #[test]
    fn a_first_read_over_the_limit_is_applied_alone() {
        let (tx, rx) = unbounded::<PtyRead>();
        for number in 0..3 {
            tx.send(numbered_read(number)).unwrap();
        }

        let applied = batch_of(&rx, Duration::from_millis(100), Duration::from_millis(16));

        assert_eq!(applied, vec![0]);
        assert_eq!(queued_numbers(&rx), vec![1, 2]);
    }

    #[test]
    fn cheap_reads_reach_the_read_cap_within_the_time_limit() {
        let (tx, rx) = unbounded::<PtyRead>();
        for number in 0..MAX_PTY_READ_BATCH * 2 {
            tx.send(numbered_read(number)).unwrap();
        }

        let applied = batch_of(&rx, Duration::from_micros(10), Duration::from_millis(16));

        assert_eq!(applied.len(), 1 + MAX_PTY_READ_BATCH);
        assert_eq!(rx.len(), MAX_PTY_READ_BATCH - 1);
    }

    /// Run one batch over `rx` with no time passing, in which output is held
    /// from the read numbered `held_at` on, and return the numbers applied.
    fn batch_held_at(rx: &Receiver<PtyRead>, held_at: usize) -> Vec<usize> {
        let mut applied = Vec::new();
        drain_pty_reads(
            rx.try_recv().unwrap(),
            rx,
            READ_BATCH_TIME_LIMIT,
            stopped_clock,
            |read| {
                applied.push(read.read_amount);
                if read.read_amount < held_at {
                    InputHold::Flowing
                } else {
                    InputHold::Held
                }
            },
        );
        applied
    }

    #[test]
    fn a_batch_stops_once_output_is_held_and_leaves_the_rest_queued() {
        let (tx, rx) = unbounded::<PtyRead>();
        for number in 0..6 {
            tx.send(numbered_read(number)).unwrap();
        }

        let applied = batch_held_at(&rx, 2);

        assert_eq!(applied, vec![0, 1, 2]);
        assert_eq!(queued_numbers(&rx), vec![3, 4, 5]);
    }

    #[test]
    fn a_first_read_that_holds_output_is_applied_alone() {
        let (tx, rx) = unbounded::<PtyRead>();
        for number in 0..3 {
            tx.send(numbered_read(number)).unwrap();
        }

        let applied = batch_held_at(&rx, 0);

        assert_eq!(applied, vec![0]);
        assert_eq!(queued_numbers(&rx), vec![1, 2]);
    }

    #[test]
    fn successive_batches_apply_every_read_once_in_order() {
        let (tx, rx) = unbounded::<PtyRead>();
        for number in 0..50 {
            tx.send(numbered_read(number)).unwrap();
        }

        let mut applied = Vec::new();
        let mut batches = 0;
        while !rx.is_empty() {
            applied.extend(batch_of(
                &rx,
                Duration::from_millis(5),
                Duration::from_millis(16),
            ));
            batches += 1;
        }

        assert_eq!(applied, (0..50).collect::<Vec<_>>());
        assert_eq!(batches, 13, "twelve batches of four reads and one of two");
    }

    #[test]
    fn one_waiting_input_event_is_taken_after_a_batch_of_reads() {
        let (tx, rx) = unbounded::<InputEvent>();
        tx.send(InputEvent::FocusChange(true)).unwrap();
        tx.send(InputEvent::FocusChange(false)).unwrap();

        let taken = input_waiting_after_batch(PublishCause::PtyRead, &rx);

        assert!(matches!(taken, Some(Ok(InputEvent::FocusChange(true)))));
        assert_eq!(rx.len(), 1);
    }

    #[test]
    fn no_input_event_is_taken_after_an_input_publish() {
        let (tx, rx) = unbounded::<InputEvent>();
        tx.send(InputEvent::FocusChange(true)).unwrap();

        assert!(input_waiting_after_batch(PublishCause::Input, &rx).is_none());
        assert_eq!(rx.len(), 1);
    }

    #[test]
    fn an_empty_or_closed_input_channel_has_nothing_waiting() {
        let (tx, rx) = unbounded::<InputEvent>();
        assert!(input_waiting_after_batch(PublishCause::PtyRead, &rx).is_none());

        drop(tx);
        assert!(input_waiting_after_batch(PublishCause::PtyRead, &rx).is_none());
    }
}
