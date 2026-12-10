//! Pasting: choosing what to read, reading it without blocking the main
//! thread, and the queue that hands finished reads back.
//!
//! A paste is either served from the local copy (when this process owns the
//! selection) or read from the compositor's current offer. The offer's data
//! arrives through a pipe whose write end the compositor passes to the
//! selection's owner, so the owner may be slow, or may never write at all.
//! The read therefore happens on a short-lived thread with a size cap and a
//! no-progress timeout, and its result goes into a [`CompletionQueue`] that
//! the main thread drains.

use std::io::{self, PipeReader, Read};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use smithay_client_toolkit::data_device_manager::data_offer::{self, SelectionOffer};
use smithay_client_toolkit::primary_selection::offer::PrimarySelectionOffer;

use crate::{
    BackendFailure, ClipboardError, CompletedRead, ReadOutcome, ReadToken, SelectionKind, Waker,
};

/// The MIME types a paste accepts, most preferred first. The first one the
/// offer carries is read; an offer with none of them is treated as empty,
/// because there is no text in it that can be decoded.
///
/// The X11 atoms `TEXT` and `STRING` are accepted last: bridges to X11
/// clients still offer only those, and their data is decoded as UTF-8 like
/// every other type.
pub const PREFERRED_MIME_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "TEXT",
    "STRING",
];

/// The most bytes a paste reads. Anything past this is dropped and the prefix
/// is delivered, so a selection owner cannot make the application allocate
/// without bound.
pub const READ_CAP: usize = 64 * 1024 * 1024;

/// How long a read may go without receiving a byte before it is abandoned.
/// The clock restarts after every chunk that arrives, so a slow but live
/// owner is never cut off.
pub const READ_STALL_TIMEOUT: Duration = Duration::from_secs(2);

/// How much of the pipe one `read` call takes.
const READ_CHUNK: usize = 64 * 1024;

/// The first of [`PREFERRED_MIME_TYPES`] that `offered` carries, as the offer
/// spells it, or `None` when it carries none of them.
///
/// Matching is exact, the same as the compositor's own matching of the type
/// sent in `receive`.
pub fn choose_mime(offered: &[String]) -> Option<&str> {
    PREFERRED_MIME_TYPES.iter().find_map(|wanted| {
        offered
            .iter()
            .map(String::as_str)
            .find(|candidate| candidate == wanted)
    })
}

/// What a paste request resolves to, before anything is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PastePlan {
    /// This process owns the selection: its local copy is the answer, with no
    /// round trip to the compositor.
    Local(Arc<str>),
    /// There is no offer, or it carries no text type: nothing to paste.
    Nothing,
    /// Read the offer in this MIME type.
    Receive(String),
}

/// Decides how to answer a paste.
///
/// `own` is the local copy held for the selection, `offered` the MIME types
/// of its current offer (`None` when there is no offer). The local copy wins
/// whenever one is held, even though the offer would also name this process:
/// a copy made a moment ago may not have come back as an offer yet.
///
/// The one residual race is a `cancelled` event that is already on the
/// socket, so the copy is still held here although another client has taken
/// the selection. The windowing layer dispatches the guest's queue before
/// every clipboard operation, which keeps the window to events still in
/// flight; it is not closed further.
pub fn plan_paste(own: Option<Arc<str>>, offered: Option<&[String]>) -> PastePlan {
    if let Some(text) = own {
        return PastePlan::Local(text);
    }
    offered
        .and_then(choose_mime)
        .map_or(PastePlan::Nothing, |mime| {
            PastePlan::Receive(mime.to_owned())
        })
}

/// The compositor's current offer for one selection, whichever protocol it
/// came from.
pub enum CurrentOffer {
    /// The offer behind the clipboard, a `wl_data_offer`.
    Clipboard(SelectionOffer),
    /// The offer behind PRIMARY, a `zwp_primary_selection_offer_v1`.
    Primary(PrimarySelectionOffer),
}

impl CurrentOffer {
    /// The MIME types the offer carries.
    pub fn mime_types(&self) -> Vec<String> {
        match self {
            Self::Clipboard(offer) => offer.with_mime_types(<[String]>::to_vec),
            Self::Primary(offer) => offer.with_mime_types(<[String]>::to_vec),
        }
    }

    /// Asks the selection's owner to write the data in `mime` to `writer`.
    /// The request is only queued; the caller flushes the connection.
    fn receive_to_fd(&self, mime: String, writer: OwnedFd) {
        match self {
            Self::Clipboard(offer) => data_offer::receive_to_fd(offer.inner(), mime, writer),
            Self::Primary(offer) => offer.receive_to_fd(mime, writer),
        }
    }
}

/// Opens a pipe and asks the owner of `offer` to write `mime` into it,
/// returning the read end.
///
/// # Errors
///
/// [`BackendFailure::Other`] (as [`ClipboardError::Backend`]) when the pipe
/// cannot be created, for example because the process is out of descriptors.
pub fn begin_receive(offer: &CurrentOffer, mime: &str) -> Result<PipeReader, ClipboardError> {
    let (reader, writer) = io::pipe().map_err(|error| {
        tracing::warn!(%error, "guest clipboard could not create a read pipe");
        ClipboardError::Backend(BackendFailure::Other)
    })?;
    // The write end is handed to the compositor request and closed on this
    // side as soon as it is sent, so the reader sees end of file when the
    // owner closes its copy.
    offer.receive_to_fd(mime.to_owned(), writer.into());
    Ok(reader)
}

/// Why [`read_limited`] stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadEnd {
    /// The writer closed its end: everything it sent was read.
    Complete,
    /// The cap was reached with more still to come. The prefix was kept.
    Capped,
    /// No byte arrived for the whole stall timeout.
    TimedOut,
    /// The pipe could not be waited on or read.
    Failed(io::ErrorKind),
}

/// What [`read_limited`] read and why it stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadResult {
    /// The bytes received before the read stopped.
    pub bytes: Vec<u8>,
    /// Why it stopped.
    pub end: ReadEnd,
}

impl ReadResult {
    /// The outcome to report for this read.
    ///
    /// Text is decoded as UTF-8, replacing invalid sequences, which matches
    /// what other Wayland clipboard libraries do. A capped read delivers its
    /// prefix (the cut may fall inside a character, which then decodes to a
    /// replacement character). A read that ends with no bytes is
    /// [`ReadOutcome::Empty`]. A timed-out or failed read discards what it
    /// had: a paste of half a selection is worse than none.
    pub fn into_outcome(self) -> ReadOutcome {
        match self.end {
            ReadEnd::Complete | ReadEnd::Capped if self.bytes.is_empty() => ReadOutcome::Empty,
            ReadEnd::Complete | ReadEnd::Capped => {
                ReadOutcome::Text(String::from_utf8_lossy(&self.bytes).into_owned())
            }
            ReadEnd::TimedOut => ReadOutcome::Failed(ClipboardError::TimedOut),
            ReadEnd::Failed(_) => {
                ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Other))
            }
        }
    }
}

/// Reads `reader` to end of file, keeping at most `cap` bytes and giving up
/// when no byte arrives for `stall`.
///
/// The wait is a `poll` on the descriptor, so the thread never sits in a read
/// that nothing will satisfy, and the clock restarts after every chunk. When
/// the cap is hit the excess is dropped and the read stops, which closes the
/// caller's end and lets the writer see a broken pipe.
pub fn read_limited<R: Read + AsFd>(reader: &mut R, cap: usize, stall: Duration) -> ReadResult {
    let mut bytes = Vec::new();
    let mut chunk = vec![0_u8; READ_CHUNK];
    let mut last_progress = Instant::now();
    loop {
        let Some(wait) = stall
            .checked_sub(last_progress.elapsed())
            .filter(|wait| !wait.is_zero())
        else {
            return ReadResult {
                bytes,
                end: ReadEnd::TimedOut,
            };
        };
        match wait_readable(reader.as_fd(), wait) {
            Ok(true) => {}
            // Timed out or interrupted: the deadline above decides.
            Ok(false) => continue,
            Err(errno) => {
                return ReadResult {
                    bytes,
                    end: ReadEnd::Failed(io::Error::from(errno).kind()),
                };
            }
        }
        match reader.read(&mut chunk) {
            Ok(0) => {
                return ReadResult {
                    bytes,
                    end: ReadEnd::Complete,
                };
            }
            Ok(received) => {
                last_progress = Instant::now();
                let received = chunk.get(..received).unwrap_or_default();
                let room = cap.saturating_sub(bytes.len());
                if received.len() > room {
                    bytes.extend_from_slice(received.get(..room).unwrap_or_default());
                    return ReadResult {
                        bytes,
                        end: ReadEnd::Capped,
                    };
                }
                bytes.extend_from_slice(received);
            }
            // Not readable after all, or interrupted: wait again. The
            // deadline above still applies, so this cannot spin forever.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => {
                return ReadResult {
                    bytes,
                    end: ReadEnd::Failed(error.kind()),
                };
            }
        }
    }
}

/// Waits up to `wait` for `fd` to have data to read, or to be closed by the
/// writer. Returns whether it is ready; an interrupted wait is not an error.
fn wait_readable(fd: BorrowedFd<'_>, wait: Duration) -> Result<bool, Errno> {
    let timeout = PollTimeout::try_from(wait).unwrap_or(PollTimeout::MAX);
    let mut fds = [PollFd::new(fd, PollFlags::POLLIN)];
    match poll(&mut fds, timeout) {
        Ok(ready) => Ok(ready > 0),
        Err(Errno::EINTR) => Ok(false),
        Err(errno) => Err(errno),
    }
}

/// Reads `reader` on a short-lived thread named `freminal-clip-read` and
/// pushes the result into `queue`, which also calls the waker.
///
/// # Errors
///
/// [`BackendFailure::Other`] (as [`ClipboardError::Backend`]) when the thread
/// cannot be started. The pipe is closed in that case, and the caller still
/// owes the request a completion.
pub fn spawn_read(
    reader: PipeReader,
    kind: SelectionKind,
    token: ReadToken,
    queue: Arc<CompletionQueue>,
) -> Result<(), ClipboardError> {
    std::thread::Builder::new()
        .name("freminal-clip-read".to_owned())
        .spawn(move || {
            let mut reader = reader;
            let result = read_limited(&mut reader, READ_CAP, READ_STALL_TIMEOUT);
            // Dropped before the completion is pushed: a capped read must
            // release the pipe as soon as it stops reading.
            drop(reader);
            log_read(kind, &result);
            queue.push(CompletedRead {
                token,
                kind,
                outcome: result.into_outcome(),
            });
        })
        .map(drop)
        .map_err(|error| {
            tracing::warn!(%error, ?kind, "guest clipboard could not start a read thread");
            ClipboardError::Backend(BackendFailure::Other)
        })
}

/// Logs how a read ended: sizes and the outcome kind only, never the text.
fn log_read(kind: SelectionKind, result: &ReadResult) {
    let bytes = result.bytes.len();
    match result.end {
        ReadEnd::Complete => tracing::debug!(?kind, bytes, "guest clipboard read finished"),
        ReadEnd::Capped => tracing::warn!(
            ?kind,
            cap = READ_CAP,
            "guest clipboard read hit the size cap; the excess was dropped"
        ),
        ReadEnd::TimedOut => tracing::warn!(
            ?kind,
            bytes,
            "guest clipboard read stalled and was abandoned"
        ),
        ReadEnd::Failed(error) => {
            tracing::warn!(?kind, bytes, ?error, "guest clipboard read failed");
        }
    }
}

/// Finished reads waiting to be taken, shared with the read threads.
///
/// The queue owns the waker, because completions are pushed from whichever
/// thread finished the read.
pub struct CompletionQueue {
    completed: Mutex<Vec<CompletedRead>>,
    waker: Waker,
}

impl CompletionQueue {
    /// An empty queue that calls `waker` after every push.
    pub fn new(waker: Waker) -> Self {
        Self {
            completed: Mutex::new(Vec::new()),
            waker,
        }
    }

    /// Adds a finished read and calls the waker. The waker runs with the
    /// queue unlocked, so it may take the queue itself.
    pub fn push(&self, read: CompletedRead) {
        self.lock().push(read);
        (self.waker)();
    }

    /// Takes everything pushed so far, oldest first.
    pub fn take(&self) -> Vec<CompletedRead> {
        std::mem::take(&mut *self.lock())
    }

    /// A panic on another thread while it held the lock leaves the queue
    /// itself intact (a push is one `Vec::push`), so a poisoned lock is
    /// recovered rather than propagated.
    fn lock(&self) -> MutexGuard<'_, Vec<CompletedRead>> {
        self.completed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{PipeWriter, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    use super::*;

    fn mimes(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn text(value: &str) -> Arc<str> {
        Arc::from(value)
    }

    // -- mime choice -------------------------------------------------------

    #[test]
    fn mime_preference_order_is_the_documented_one() {
        assert_eq!(
            PREFERRED_MIME_TYPES,
            [
                "text/plain;charset=utf-8",
                "UTF8_STRING",
                "text/plain",
                "TEXT",
                "STRING"
            ]
        );
    }

    #[test]
    fn the_most_preferred_offered_type_wins_whatever_the_offer_order() {
        let offered = mimes(&[
            "STRING",
            "text/plain",
            "UTF8_STRING",
            "text/plain;charset=utf-8",
        ]);
        assert_eq!(choose_mime(&offered), Some("text/plain;charset=utf-8"));
        let offered = mimes(&["STRING", "TEXT", "text/plain", "UTF8_STRING"]);
        assert_eq!(choose_mime(&offered), Some("UTF8_STRING"));
        let offered = mimes(&["STRING", "TEXT", "text/plain"]);
        assert_eq!(choose_mime(&offered), Some("text/plain"));
    }

    #[test]
    fn the_x11_atoms_are_the_last_resort() {
        assert_eq!(choose_mime(&mimes(&["STRING", "TEXT"])), Some("TEXT"));
        assert_eq!(
            choose_mime(&mimes(&["image/png", "STRING"])),
            Some("STRING")
        );
    }

    #[test]
    fn an_offer_with_no_text_type_has_no_choice() {
        assert_eq!(choose_mime(&mimes(&["image/png", "text/html"])), None);
        assert_eq!(choose_mime(&[]), None);
        // Matching is exact, as the compositor's is.
        assert_eq!(choose_mime(&mimes(&["utf8_string", "TEXT/PLAIN"])), None);
    }

    // -- paste planning ----------------------------------------------------

    #[test]
    fn an_owned_selection_is_answered_from_the_local_copy() {
        let offered = mimes(&["text/plain;charset=utf-8"]);
        assert_eq!(
            plan_paste(Some(text("mine")), Some(&offered)),
            PastePlan::Local(text("mine"))
        );
        // Also before the compositor has echoed our own offer back.
        assert_eq!(
            plan_paste(Some(text("mine")), None),
            PastePlan::Local(text("mine"))
        );
    }

    #[test]
    fn no_offer_and_no_local_copy_is_nothing_to_paste() {
        assert_eq!(plan_paste(None, None), PastePlan::Nothing);
    }

    #[test]
    fn an_offer_with_no_acceptable_type_is_nothing_to_paste() {
        let offered = mimes(&["image/png"]);
        assert_eq!(plan_paste(None, Some(&offered)), PastePlan::Nothing);
    }

    #[test]
    fn a_foreign_offer_is_read_in_the_chosen_type() {
        let offered = mimes(&["TEXT", "UTF8_STRING"]);
        assert_eq!(
            plan_paste(None, Some(&offered)),
            PastePlan::Receive("UTF8_STRING".to_owned())
        );
    }

    // -- the bounded reader ------------------------------------------------

    const LONG: Duration = Duration::from_secs(30);

    fn pipe() -> (PipeReader, PipeWriter) {
        io::pipe().expect("pipe")
    }

    /// Writes `data` in one go on another thread, then closes the pipe.
    fn write_then_close(mut writer: PipeWriter, data: Vec<u8>) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            // The reader may stop early (a capped read), which is a broken
            // pipe here and not an error.
            let _ = writer.write_all(&data);
        })
    }

    #[test]
    fn a_read_runs_to_end_of_file() {
        let (mut reader, writer) = pipe();
        let handle = write_then_close(writer, b"hello world".to_vec());
        let result = read_limited(&mut reader, 1024, LONG);
        handle.join().expect("writer");
        assert_eq!(result.end, ReadEnd::Complete);
        assert_eq!(result.bytes, b"hello world");
    }

    #[test]
    fn a_read_larger_than_one_chunk_arrives_whole() {
        let data: Vec<u8> = (0..(READ_CHUNK * 4 + 123))
            .map(|index| u8::try_from(index % 251).expect("fits"))
            .collect();
        let (mut reader, writer) = pipe();
        let handle = write_then_close(writer, data.clone());
        let result = read_limited(&mut reader, usize::MAX, LONG);
        handle.join().expect("writer");
        assert_eq!(result.end, ReadEnd::Complete);
        assert_eq!(result.bytes, data);
    }

    #[test]
    fn an_empty_pipe_closed_at_once_is_complete_with_no_bytes() {
        let (mut reader, writer) = pipe();
        drop(writer);
        let result = read_limited(&mut reader, 1024, LONG);
        assert_eq!(result.end, ReadEnd::Complete);
        assert_eq!(result.bytes, Vec::<u8>::new());
        assert_eq!(result.into_outcome(), ReadOutcome::Empty);
    }

    #[test]
    fn the_cap_keeps_the_prefix_and_drops_the_excess() {
        let (mut reader, writer) = pipe();
        let handle = write_then_close(writer, b"0123456789abcdefghij".to_vec());
        let result = read_limited(&mut reader, 10, LONG);
        drop(reader);
        handle.join().expect("writer");
        assert_eq!(result.end, ReadEnd::Capped);
        assert_eq!(result.bytes, b"0123456789");
        assert_eq!(
            result.into_outcome(),
            ReadOutcome::Text("0123456789".to_owned())
        );
    }

    #[test]
    fn data_exactly_the_size_of_the_cap_is_not_capped() {
        let (mut reader, writer) = pipe();
        let handle = write_then_close(writer, b"0123456789".to_vec());
        let result = read_limited(&mut reader, 10, LONG);
        handle.join().expect("writer");
        assert_eq!(result.end, ReadEnd::Complete);
        assert_eq!(result.bytes, b"0123456789");
    }

    #[test]
    fn a_cap_spanning_several_chunks_still_stops_exactly() {
        let cap = READ_CHUNK * 2 + 5;
        let (mut reader, writer) = pipe();
        let handle = write_then_close(writer, vec![b'x'; cap + READ_CHUNK]);
        let result = read_limited(&mut reader, cap, LONG);
        drop(reader);
        handle.join().expect("writer");
        assert_eq!(result.end, ReadEnd::Capped);
        assert_eq!(result.bytes.len(), cap);
    }

    #[test]
    fn a_writer_that_never_writes_times_out() {
        let (mut reader, writer) = pipe();
        let started = Instant::now();
        let result = read_limited(&mut reader, 1024, Duration::from_millis(100));
        // The writer is held open for the whole read.
        drop(writer);
        assert_eq!(result.end, ReadEnd::TimedOut);
        assert_eq!(result.bytes, Vec::<u8>::new());
        assert!(started.elapsed() >= Duration::from_millis(100));
        assert_eq!(
            result.into_outcome(),
            ReadOutcome::Failed(ClipboardError::TimedOut)
        );
    }

    #[test]
    fn a_stall_after_some_data_times_out_and_discards_it() {
        let (mut reader, mut writer) = pipe();
        writer.write_all(b"abc").expect("write");
        let result = read_limited(&mut reader, 1024, Duration::from_millis(100));
        drop(writer);
        assert_eq!(result.end, ReadEnd::TimedOut);
        assert_eq!(result.bytes, b"abc");
        assert_eq!(
            result.into_outcome(),
            ReadOutcome::Failed(ClipboardError::TimedOut)
        );
    }

    #[test]
    fn a_slow_but_steady_writer_is_not_cut_off() {
        // Each pause is well inside the stall timeout, but the whole transfer
        // is longer than it: only a clock that restarts on progress succeeds.
        let stall = Duration::from_millis(600);
        let pause = Duration::from_millis(200);
        let (mut reader, mut writer) = pipe();
        let handle = thread::spawn(move || {
            for part in [b"one ", b"two ", b"tri ", b"for."] {
                thread::sleep(pause);
                writer.write_all(part).expect("write");
            }
        });
        let started = Instant::now();
        let result = read_limited(&mut reader, 1024, stall);
        handle.join().expect("writer");
        assert!(started.elapsed() > stall, "the test must outlast one stall");
        assert_eq!(result.end, ReadEnd::Complete);
        assert_eq!(result.bytes, b"one two tri for.");
    }

    // -- decoding ----------------------------------------------------------

    #[test]
    fn invalid_utf8_is_decoded_lossily() {
        let result = ReadResult {
            bytes: vec![b'a', 0xFF, b'b', 0xC3],
            end: ReadEnd::Complete,
        };
        assert_eq!(
            result.into_outcome(),
            ReadOutcome::Text("a\u{FFFD}b\u{FFFD}".to_owned())
        );
    }

    #[test]
    fn line_endings_are_left_for_the_windowing_layer() {
        let result = ReadResult {
            bytes: b"a\r\nb\rc".to_vec(),
            end: ReadEnd::Complete,
        };
        assert_eq!(
            result.into_outcome(),
            ReadOutcome::Text("a\r\nb\rc".to_owned())
        );
    }

    #[test]
    fn a_failed_read_reports_a_typed_failure() {
        let result = ReadResult {
            bytes: b"partial".to_vec(),
            end: ReadEnd::Failed(io::ErrorKind::BrokenPipe),
        };
        assert_eq!(
            result.into_outcome(),
            ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Other))
        );
    }

    // -- the completion queue ----------------------------------------------

    fn counting_queue() -> (Arc<CompletionQueue>, Arc<AtomicUsize>) {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        let queue = Arc::new(CompletionQueue::new(Box::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        })));
        (queue, wakes)
    }

    fn finished(token: u64, outcome: ReadOutcome) -> CompletedRead {
        CompletedRead {
            token: ReadToken(token),
            kind: SelectionKind::Clipboard,
            outcome,
        }
    }

    #[test]
    fn a_completion_from_another_thread_is_taken_and_wakes_once() {
        let (queue, wakes) = counting_queue();
        let pusher = Arc::clone(&queue);
        thread::spawn(move || pusher.push(finished(3, ReadOutcome::Text("hi".to_owned()))))
            .join()
            .expect("pusher");
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert_eq!(
            queue.take(),
            vec![finished(3, ReadOutcome::Text("hi".to_owned()))]
        );
        assert!(queue.take().is_empty(), "the queue is drained");
    }

    #[test]
    fn completions_are_taken_in_the_order_they_were_pushed() {
        let (queue, wakes) = counting_queue();
        queue.push(finished(1, ReadOutcome::Empty));
        queue.push(finished(2, ReadOutcome::Unsupported));
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
        let tokens: Vec<_> = queue.take().iter().map(|read| read.token).collect();
        assert_eq!(tokens, [ReadToken(1), ReadToken(2)]);
    }

    #[test]
    fn the_waker_runs_with_the_queue_unlocked() {
        // A waker that drains the queue, as an event loop's wake handler may.
        let slot: Arc<Mutex<Option<Arc<CompletionQueue>>>> = Arc::new(Mutex::new(None));
        let seen = Arc::new(AtomicUsize::new(0));
        let (waker_slot, waker_seen) = (Arc::clone(&slot), Arc::clone(&seen));
        let queue = Arc::new(CompletionQueue::new(Box::new(move || {
            let held = waker_slot.lock().expect("slot").clone();
            if let Some(queue) = held {
                waker_seen.fetch_add(queue.take().len(), Ordering::SeqCst);
            }
        })));
        *slot.lock().expect("slot") = Some(Arc::clone(&queue));
        queue.push(finished(1, ReadOutcome::Empty));
        assert_eq!(seen.load(Ordering::SeqCst), 1);
        // The slot holds the queue, which holds the waker, which holds the
        // slot: break the cycle.
        *slot.lock().expect("slot") = None;
    }

    #[test]
    fn a_poisoned_queue_is_still_usable() {
        let (queue, _) = counting_queue();
        let poisoner = Arc::clone(&queue);
        let _ = thread::spawn(move || {
            let _guard = poisoner.completed.lock().expect("lock");
            panic!("poison the queue");
        })
        .join();
        queue.push(finished(9, ReadOutcome::Empty));
        assert_eq!(queue.take().len(), 1);
    }

    #[test]
    fn a_read_thread_delivers_through_the_queue() {
        let (queue, wakes) = counting_queue();
        let (reader, mut writer) = pipe();
        writer.write_all(b"pasted").expect("write");
        drop(writer);
        spawn_read(
            reader,
            SelectionKind::Primary,
            ReadToken(11),
            Arc::clone(&queue),
        )
        .expect("spawn");
        // The thread is detached: wait for its completion.
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut done = Vec::new();
        while done.is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
            done = queue.take();
        }
        assert_eq!(
            done,
            vec![CompletedRead {
                token: ReadToken(11),
                kind: SelectionKind::Primary,
                outcome: ReadOutcome::Text("pasted".to_owned()),
            }]
        );
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
    }
}
