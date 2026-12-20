//! Reading through arboard without blocking the main thread.
//!
//! arboard's read is a blocking call. On the Wayland data-control path and
//! on X11 it waits for the selection's owner to write, with no timeout, so an
//! owner that never answers would freeze the GUI if the read ran on the main
//! thread.
//!
//! Each read therefore runs on a worker thread, with a supervisor thread
//! beside it that waits for the answer for a limited time. The supervisor is
//! the only thread that completes the request: it pushes the answer, or
//! [`ClipboardError::TimedOut`] when none came, and then drops the channel the
//! worker answers on. A worker that answers late finds the channel closed and
//! its answer is discarded, so a late answer can never complete a request that
//! was already settled, whatever its token has become since.
//!
//! A worker that never gets an answer cannot be interrupted; it stays blocked
//! until the owner writes or goes away. Such workers are counted, and a read
//! over the cap is refused at once, so an owner that never writes strands a
//! bounded number of threads rather than one per paste.
//!
//! Each worker opens its own `arboard::Clipboard`: the value is cheap to make
//! and has no state a read needs from an earlier one, and the clipboard the
//! backend keeps for writing stays untouched by a read that may never return.
//! arboard does not bound how much it reads; the text is cut to the read cap
//! only after it has arrived.

use std::io;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

use crate::arboard_backend::map_read;
use crate::completion::CompletionQueue;
use crate::read_limits::{READ_CAP, READ_STALL_TIMEOUT};
use crate::thread_slots::ThreadSlots;
use crate::{BackendFailure, ClipboardError, CompletedRead, ReadOutcome, ReadToken, SelectionKind};

/// The most arboard read workers alive at once. A selection owner that never
/// writes leaves the worker that asked it blocked, and the supervisor gives up
/// on that worker after the answer deadline but cannot stop it, so without a
/// cap every paste against such an owner would strand one more thread. Four is
/// more than the reads that can legitimately overlap (a paste and the odd
/// application read); a read over it fails at once with
/// [`ClipboardError::TimedOut`], the same answer the stranded reads got.
pub const MAX_ARBOARD_READ_WORKERS: usize = 4;

/// What one blocking arboard read produced.
pub type Answer = Result<String, arboard::Error>;

/// One blocking read of a selection, run on a worker thread.
pub type ReadFn = Arc<dyn Fn(SelectionKind) -> Answer + Send + Sync>;

/// How the supervisor waits for a worker's answer: it returns the answer, or
/// says it did not come in time (or that the worker is gone). A seam, so a
/// test decides when the deadline fires instead of racing a clock.
pub type AnswerWait =
    Arc<dyn Fn(&Receiver<Answer>) -> Result<Answer, RecvTimeoutError> + Send + Sync>;

/// A wait that gives the answer `limit` to arrive.
pub fn wait_up_to(limit: Duration) -> AnswerWait {
    Arc::new(move |answers| answers.recv_timeout(limit))
}

/// Starts arboard reads on threads and completes them through a queue.
pub struct ThreadedReader {
    read: ReadFn,
    /// The live workers, stranded ones included.
    workers: ThreadSlots,
    /// How the supervisor waits, and so when a read is abandoned.
    wait: AnswerWait,
    /// The most text a completed read delivers, in bytes.
    cap: usize,
}

impl ThreadedReader {
    /// A reader that runs `read` under the standard limits.
    pub fn new(read: ReadFn) -> Self {
        Self::with_limits(
            read,
            wait_up_to(READ_STALL_TIMEOUT),
            READ_CAP,
            MAX_ARBOARD_READ_WORKERS,
        )
    }

    /// A reader with explicit limits, so tests need not wait for the real ones.
    pub fn with_limits(read: ReadFn, wait: AnswerWait, cap: usize, max_workers: usize) -> Self {
        Self {
            read,
            workers: ThreadSlots::new(max_workers),
            wait,
            cap,
        }
    }

    /// Starts a read of `kind`. Its completion, tagged `token`, is pushed to
    /// `queue` by another thread, or by this one when the read cannot be
    /// started.
    pub fn start(&self, kind: SelectionKind, token: ReadToken, queue: &Arc<CompletionQueue>) {
        let complete = |outcome: ReadOutcome| {
            queue.push(CompletedRead {
                token,
                kind,
                outcome,
            });
        };
        let Some(slot) = self.workers.acquire() else {
            tracing::debug!(
                ?kind,
                workers = self.workers.active(),
                "too many clipboard reads are waiting on a selection owner; refusing a new one"
            );
            complete(ReadOutcome::Failed(ClipboardError::TimedOut));
            return;
        };
        let (answer_tx, answer_rx) = mpsc::channel();
        let read = Arc::clone(&self.read);
        let worker = spawn_named("freminal-clip-arboard", move || {
            // Held until the thread really ends, however it ends.
            let _slot = slot;
            // The supervisor may have given up and closed the channel, which
            // is the late answer being discarded.
            drop(answer_tx.send(read(kind)));
        });
        if let Err(error) = worker {
            tracing::warn!(%error, ?kind, "clipboard could not start a read thread");
            complete(ReadOutcome::Failed(ClipboardError::Backend(
                BackendFailure::Other,
            )));
            return;
        }
        let wait = Arc::clone(&self.wait);
        let cap = self.cap;
        let supervisor_queue = Arc::clone(queue);
        let supervisor = spawn_named("freminal-clip-read", move || {
            let outcome = match wait(&answer_rx) {
                Ok(answer) => outcome_of(answer, cap, kind),
                Err(RecvTimeoutError::Timeout) => {
                    tracing::warn!(?kind, "clipboard read got no answer and was abandoned");
                    ReadOutcome::Failed(ClipboardError::TimedOut)
                }
                // The worker ended without answering: it panicked.
                Err(RecvTimeoutError::Disconnected) => {
                    tracing::warn!(?kind, "clipboard read thread ended without an answer");
                    ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Other))
                }
            };
            supervisor_queue.push(CompletedRead {
                token,
                kind,
                outcome,
            });
        });
        // The closure, with the receiver, was dropped on failure: the worker's
        // answer will be discarded, and the request is completed here.
        if let Err(error) = supervisor {
            tracing::warn!(%error, ?kind, "clipboard could not start a read supervisor");
            complete(ReadOutcome::Failed(ClipboardError::Backend(
                BackendFailure::Other,
            )));
        }
    }
}

/// Starts a thread called `name`.
fn spawn_named(name: &str, body: impl FnOnce() + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(body)
        .map(drop)
}

/// The outcome of a finished read: the usual mapping, with the text cut to
/// `cap`.
fn outcome_of(
    answer: Result<String, arboard::Error>,
    cap: usize,
    kind: SelectionKind,
) -> ReadOutcome {
    match map_read(answer) {
        ReadOutcome::Text(text) => ReadOutcome::Text(cap_text(text, cap, kind)),
        other => other,
    }
}

/// Cuts `text` to at most `cap` bytes, at a character boundary. Logs the cap
/// and the kind when it cuts, never the text.
fn cap_text(mut text: String, cap: usize, kind: SelectionKind) -> String {
    if text.len() > cap {
        tracing::warn!(
            ?kind,
            cap,
            "clipboard read hit the size cap; the excess was dropped"
        );
        let end = text.floor_char_boundary(cap);
        text.truncate(end);
    }
    text
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Sender;
    use std::sync::{Condvar, Mutex};

    use super::*;
    use crate::completion::probe::WakeProbe;

    /// Reads that block until the test lets them go, then answer `"ok"`.
    struct Gate {
        permits: Mutex<usize>,
        changed: Condvar,
    }

    impl Gate {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                permits: Mutex::new(0),
                changed: Condvar::new(),
            })
        }

        /// Blocks until a permit is available, and takes it.
        fn wait(&self) {
            let mut permits = self.permits.lock().expect("permits");
            while *permits == 0 {
                permits = self.changed.wait(permits).expect("permits");
            }
            *permits -= 1;
        }

        /// Lets `count` blocked reads go.
        fn release(&self, count: usize) {
            *self.permits.lock().expect("permits") += count;
            self.changed.notify_all();
        }

        /// A read that waits at the gate and then answers `"ok"`.
        fn read_fn(self: &Arc<Self>) -> ReadFn {
            let gate = Arc::clone(self);
            Arc::new(move |_kind: SelectionKind| {
                gate.wait();
                Ok("ok".to_owned())
            })
        }
    }

    fn counting_queue() -> (Arc<CompletionQueue>, WakeProbe) {
        let (probe, waker) = WakeProbe::new();
        (Arc::new(CompletionQueue::new(waker)), probe)
    }

    /// Waits for the reader's workers to drop to `expected`, woken by each
    /// worker's exit.
    fn wait_for_workers(reader: &ThreadedReader, expected: usize, what: &str) {
        assert_eq!(
            reader
                .workers
                .wait_for_active(expected, Duration::from_secs(10)),
            expected,
            "timed out waiting for {what}"
        );
    }

    /// Waits until `count` completions have arrived and returns them.
    fn take_completions(
        queue: &CompletionQueue,
        probe: &WakeProbe,
        count: usize,
    ) -> Vec<CompletedRead> {
        let mut got = Vec::new();
        loop {
            got.extend(queue.take());
            if got.len() >= count {
                return got;
            }
            // Each completion wakes the probe after it is queued, so a wake
            // that arrives before this wait is kept rather than lost.
            probe.wait_for_wake();
        }
    }

    /// A reader whose reads answer at once with `answer`.
    fn instant_reader(
        answer: fn() -> Result<String, arboard::Error>,
        cap: usize,
    ) -> ThreadedReader {
        ThreadedReader::with_limits(
            Arc::new(move |_kind: SelectionKind| answer()),
            wait_up_to(Duration::from_secs(10)),
            cap,
            MAX_ARBOARD_READ_WORKERS,
        )
    }

    // -- answers -----------------------------------------------------------

    #[test]
    fn an_answer_completes_with_its_token_and_kind_and_wakes_once() {
        let (queue, probe) = counting_queue();
        let reader = instant_reader(|| Ok("hello".to_owned()), READ_CAP);
        reader.start(SelectionKind::Primary, ReadToken(7), &queue);
        // The wake follows the completion being queued, so after it the
        // completion is there to take.
        probe.wait_for_wake();
        assert_eq!(
            queue.take(),
            vec![CompletedRead {
                token: ReadToken(7),
                kind: SelectionKind::Primary,
                outcome: ReadOutcome::Text("hello".to_owned()),
            }]
        );
        assert_eq!(probe.count(), 1);
    }

    #[test]
    fn errors_map_as_they_do_on_the_synchronous_path() {
        let (queue, probe) = counting_queue();
        let empty = instant_reader(|| Err(arboard::Error::ContentNotAvailable), READ_CAP);
        empty.start(SelectionKind::Clipboard, ReadToken(1), &queue);
        let failed = instant_reader(|| Err(arboard::Error::ClipboardOccupied), READ_CAP);
        failed.start(SelectionKind::Clipboard, ReadToken(2), &queue);
        let mut done = take_completions(&queue, &probe, 2);
        done.sort_by_key(|read| read.token.0);
        assert_eq!(done[0].outcome, ReadOutcome::Empty);
        assert_eq!(
            done[1].outcome,
            ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Occupied))
        );
    }

    #[test]
    fn a_panicking_read_completes_as_a_failure_and_returns_its_slot() {
        let (queue, probe) = counting_queue();
        let reader = ThreadedReader::with_limits(
            Arc::new(|_kind: SelectionKind| -> Result<String, arboard::Error> {
                panic!("the read fails")
            }),
            wait_up_to(Duration::from_secs(10)),
            READ_CAP,
            1,
        );
        reader.start(SelectionKind::Clipboard, ReadToken(1), &queue);
        assert_eq!(
            take_completions(&queue, &probe, 1)[0].outcome,
            ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Other))
        );
        wait_for_workers(&reader, 0, "the slot");
    }

    // -- the size cap ------------------------------------------------------

    #[test]
    fn text_over_the_cap_is_cut_at_a_character_boundary() {
        // 'é' is two bytes: a cap of 2 falls inside it, so the cut backs up.
        assert_eq!(
            cap_text("héllo".to_owned(), 2, SelectionKind::Clipboard),
            "h"
        );
        assert_eq!(
            cap_text("héllo".to_owned(), 3, SelectionKind::Clipboard),
            "hé"
        );
        assert_eq!(cap_text("abc".to_owned(), 0, SelectionKind::Clipboard), "");
    }

    #[test]
    fn text_within_the_cap_is_left_alone() {
        assert_eq!(
            cap_text("héllo".to_owned(), 6, SelectionKind::Clipboard),
            "héllo"
        );
        assert_eq!(
            cap_text("héllo".to_owned(), 100, SelectionKind::Clipboard),
            "héllo"
        );
    }

    #[test]
    fn a_completed_read_is_capped() {
        let (queue, probe) = counting_queue();
        let reader = instant_reader(|| Ok("héllo wörld".to_owned()), 2);
        reader.start(SelectionKind::Clipboard, ReadToken(1), &queue);
        assert_eq!(
            take_completions(&queue, &probe, 1)[0].outcome,
            ReadOutcome::Text("h".to_owned())
        );
    }

    // -- the answer deadline -----------------------------------------------

    /// A deadline the test fires by hand: each `()` sent makes exactly one
    /// waiting supervisor give up. The 2 ms is how often a supervisor looks
    /// for the signal, not a deadline: no outcome depends on elapsed time.
    fn manual_deadline() -> (Sender<()>, AnswerWait) {
        let (fire, fired) = mpsc::channel::<()>();
        let fired = Mutex::new(fired);
        let wait: AnswerWait = Arc::new(move |answers| {
            loop {
                match answers.recv_timeout(Duration::from_millis(2)) {
                    Ok(answer) => return Ok(answer),
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(RecvTimeoutError::Disconnected);
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if fired.lock().expect("fired").try_recv().is_ok() {
                            return Err(RecvTimeoutError::Timeout);
                        }
                    }
                }
            }
        });
        (fire, wait)
    }

    #[test]
    fn the_real_wait_returns_an_answer_and_reports_silence() {
        let wait = wait_up_to(Duration::from_millis(20));
        let (tx, rx) = mpsc::channel::<Answer>();
        // Silence: the sender is alive and says nothing. This cannot pass
        // early, and returns once the limit has passed, however slow the host.
        assert_eq!(wait(&rx).err(), Some(RecvTimeoutError::Timeout));
        tx.send(Ok("here".to_owned())).expect("send");
        assert_eq!(wait(&rx).expect("an answer").ok(), Some("here".to_owned()));
        drop(tx);
        assert_eq!(wait(&rx).err(), Some(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn a_read_nobody_answers_times_out_and_its_late_answer_is_dropped() {
        let (queue, probe) = counting_queue();
        let gate = Gate::new();
        let (fire, wait) = manual_deadline();
        let reader =
            ThreadedReader::with_limits(gate.read_fn(), wait, READ_CAP, MAX_ARBOARD_READ_WORKERS);
        reader.start(SelectionKind::Clipboard, ReadToken(1), &queue);
        // Nothing has completed it: the worker is held at the gate and the
        // deadline has not fired.
        assert_eq!(queue.take(), Vec::<CompletedRead>::new());
        fire.send(()).expect("fire");
        let done = take_completions(&queue, &probe, 1);
        assert_eq!(
            done[0].outcome,
            ReadOutcome::Failed(ClipboardError::TimedOut)
        );
        // The worker is still blocked and still counted.
        assert_eq!(reader.workers.active(), 1);

        // The answer arrives after the request was settled. The worker holds
        // its slot until it has sent that answer, so once the slot is back it
        // has provably finished.
        gate.release(1);
        wait_for_workers(&reader, 0, "the late worker to exit");
        assert!(queue.take().is_empty(), "the late answer was delivered");

        // The next read, with another token, gets only its own answer, and
        // each request is completed exactly once.
        reader.start(SelectionKind::Clipboard, ReadToken(2), &queue);
        gate.release(1);
        let after = take_completions(&queue, &probe, 1);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].token, ReadToken(2));
        assert_eq!(after[0].outcome, ReadOutcome::Text("ok".to_owned()));
        wait_for_workers(&reader, 0, "the second worker to exit");
        assert_eq!(queue.take(), Vec::<CompletedRead>::new());
    }

    // -- the worker cap ----------------------------------------------------

    #[test]
    fn reads_over_the_worker_cap_complete_at_once_without_a_thread() {
        let (queue, probe) = counting_queue();
        let gate = Gate::new();
        let (fire, wait) = manual_deadline();
        let reader = ThreadedReader::with_limits(gate.read_fn(), wait, READ_CAP, 2);
        reader.start(SelectionKind::Clipboard, ReadToken(1), &queue);
        reader.start(SelectionKind::Clipboard, ReadToken(2), &queue);
        // Both are abandoned; their workers stay blocked and keep their slots.
        fire.send(()).expect("fire");
        fire.send(()).expect("fire");
        let first = take_completions(&queue, &probe, 2);
        assert!(
            first
                .iter()
                .all(|read| read.outcome == ReadOutcome::Failed(ClipboardError::TimedOut))
        );
        assert_eq!(reader.workers.active(), 2);

        // At the cap: completed before `start` returns, and no worker added.
        reader.start(SelectionKind::Primary, ReadToken(3), &queue);
        assert_eq!(
            queue.take(),
            vec![CompletedRead {
                token: ReadToken(3),
                kind: SelectionKind::Primary,
                outcome: ReadOutcome::Failed(ClipboardError::TimedOut),
            }]
        );
        assert_eq!(reader.workers.active(), 2);

        // Once the stranded workers exit, reads are accepted again.
        gate.release(2);
        wait_for_workers(&reader, 0, "the stranded workers to exit");
        reader.start(SelectionKind::Clipboard, ReadToken(4), &queue);
        gate.release(1);
        let again = take_completions(&queue, &probe, 1);
        assert_eq!(again[0].token, ReadToken(4));
        assert_eq!(again[0].outcome, ReadOutcome::Text("ok".to_owned()));
    }

    #[test]
    fn one_exited_worker_frees_exactly_one_place() {
        let (queue, probe) = counting_queue();
        let gate = Gate::new();
        let (fire, wait) = manual_deadline();
        let reader = ThreadedReader::with_limits(gate.read_fn(), wait, READ_CAP, 2);
        reader.start(SelectionKind::Clipboard, ReadToken(1), &queue);
        reader.start(SelectionKind::Clipboard, ReadToken(2), &queue);
        fire.send(()).expect("fire");
        fire.send(()).expect("fire");
        let _ = take_completions(&queue, &probe, 2);
        gate.release(1);
        wait_for_workers(&reader, 1, "one worker to exit");
        // One place is free: this read gets a worker, and waits for an answer
        // nobody has given and a deadline nobody has fired. The next is
        // refused.
        reader.start(SelectionKind::Clipboard, ReadToken(3), &queue);
        assert_eq!(reader.workers.active(), 2);
        reader.start(SelectionKind::Clipboard, ReadToken(4), &queue);
        assert_eq!(
            queue.take(),
            vec![CompletedRead {
                token: ReadToken(4),
                kind: SelectionKind::Clipboard,
                outcome: ReadOutcome::Failed(ClipboardError::TimedOut),
            }]
        );
        assert_eq!(reader.workers.active(), 2);
        // Let everything finish so no thread outlives the test blocked.
        gate.release(2);
        let third = take_completions(&queue, &probe, 1);
        assert_eq!(third[0].token, ReadToken(3));
        wait_for_workers(&reader, 0, "all workers to exit");
    }
}
