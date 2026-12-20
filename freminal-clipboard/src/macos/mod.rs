//! The macOS clipboard backend.
//!
//! macOS has one general pasteboard and no PRIMARY selection. A dedicated
//! thread (see [`worker`]) fetches the pasteboard once and holds it for the
//! backend's lifetime; every operation is a request sent to it. A read is
//! answered through the same completion queue and waker as every other
//! backend, so the main thread never waits on the pasteboard; a write waits,
//! bounded, for the thread's answer. Which pasteboard type a MIME type maps
//! to is decided in `macos_formats`, which is compiled and tested on every
//! platform; the calls into the operating system are in `ops`.
//!
//! The backend carries any MIME type: a name with no standard pasteboard type
//! is written under a private type that encodes the name.

mod ops;
mod worker;

#[cfg(test)]
mod live_tests;

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::completion::CompletionQueue;
use crate::write_gate::WriteGate;
use crate::{
    Backend, BackendFailure, Clipboard, ClipboardContent, ClipboardError, CompletedRead,
    MimeSupport, MimeType, ReadOutcome, ReadToken, SelectionKind, Waker,
};
use worker::{DoneSignal, ReadWhat, Request};

/// How long starting the backend waits for the pasteboard thread to hold the
/// pasteboard.
const READY_TIMEOUT: Duration = Duration::from_secs(3);

/// How long a write waits for the pasteboard thread's answer, so a stuck
/// pasteboard can never hang the caller.
const WRITE_REPLY_TIMEOUT: Duration = Duration::from_secs(3);

/// How long dropping the backend waits for the pasteboard thread to end. A
/// thread that does not end in time is left to finish on its own, because it
/// holds nothing the caller needs.
const JOIN_TIMEOUT: Duration = Duration::from_secs(1);

/// The requests that may wait for the pasteboard thread at once.
const REQUEST_QUEUE: usize = 16;

/// The macOS clipboard.
///
/// It holds no pasteboard object: that stays on the pasteboard thread, which
/// is why the backend can be moved between threads freely.
pub struct MacosBackend {
    requests: SyncSender<Request>,
    completed: Arc<CompletionQueue>,
    thread: Option<JoinHandle<()>>,
    done: Receiver<()>,
}

impl MacosBackend {
    /// How much of a selection's content this backend carries: every type.
    pub const MIME_SUPPORT: MimeSupport = MimeSupport::AnyMime;

    /// A backend that calls `waker` after each completed read.
    ///
    /// arboard is asked for a clipboard first: on macOS it checks for a
    /// missing pasteboard itself, so a process without one is turned away
    /// here, before the pasteboard thread asks for it.
    ///
    /// # Errors
    ///
    /// [`ClipboardError::Unavailable`] when the process has no general
    /// pasteboard (which can happen to a daemon started outside a login
    /// session) or the pasteboard thread cannot start or does not report in
    /// time.
    fn start(waker: Waker) -> Result<Self, ClipboardError> {
        match arboard::Clipboard::new() {
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(%error, "the macOS pasteboard cannot be reached from this process");
                return Err(ClipboardError::Unavailable);
            }
        }
        let completed = Arc::new(CompletionQueue::new(waker));
        let (requests, request_rx) = mpsc::sync_channel(REQUEST_QUEUE);
        let (ready_tx, ready) = mpsc::sync_channel(1);
        let (done_tx, done) = mpsc::sync_channel(1);
        let queue = Arc::clone(&completed);
        let thread = std::thread::Builder::new()
            .name("freminal-pasteboard".to_owned())
            .spawn(move || {
                let _done = DoneSignal(done_tx);
                worker::run(&request_rx, &ready_tx, &queue);
            })
            .map_err(|error| {
                tracing::warn!(%error, "macOS clipboard could not start its pasteboard thread");
                ClipboardError::Unavailable
            })?;
        if ready.recv_timeout(READY_TIMEOUT).is_err() {
            tracing::warn!("the macOS pasteboard thread did not report in time");
            if requests.try_send(Request::Shutdown).is_err() {
                tracing::debug!("macOS clipboard pasteboard thread was already gone");
            }
            return Err(ClipboardError::Unavailable);
        }
        Ok(Self {
            requests,
            completed,
            thread: Some(thread),
            done,
        })
    }

    /// Only the ordinary clipboard exists on macOS.
    pub const fn supports(kind: SelectionKind) -> bool {
        matches!(kind, SelectionKind::Clipboard)
    }

    /// Writes `text` as the pasteboard's only content.
    ///
    /// # Errors
    ///
    /// As [`MacosBackend::set_content`].
    pub fn set_text(&self, kind: SelectionKind, text: &str) -> Result<(), ClipboardError> {
        self.set_content(kind, &ClipboardContent::from_text(text))
    }

    /// Replaces the pasteboard's content with `content`, waiting at most
    /// [`WRITE_REPLY_TIMEOUT`] for the pasteboard thread's answer.
    ///
    /// # Errors
    ///
    /// [`ClipboardError::Unsupported`] for a selection that does not exist
    /// here, [`ClipboardError::Unavailable`] when the pasteboard thread has
    /// ended, [`ClipboardError::NotRepresentable`] when nothing in `content`
    /// can be placed, and [`ClipboardError::Backend`] when the pasteboard
    /// rejects the write, the queue is full or the thread does not answer in
    /// time. A write that timed out before the thread started it never runs.
    pub fn set_content(
        &self,
        kind: SelectionKind,
        content: &ClipboardContent,
    ) -> Result<(), ClipboardError> {
        if !Self::supports(kind) {
            return Err(ClipboardError::Unsupported);
        }
        let (reply, answer) = mpsc::sync_channel(1);
        let gate = Arc::new(WriteGate::new());
        self.requests
            .try_send(Request::Write {
                content: content.clone(),
                gate: Arc::clone(&gate),
                reply,
            })
            .map_err(|error| match error {
                TrySendError::Full(_) => ClipboardError::Backend(BackendFailure::Other),
                TrySendError::Disconnected(_) => ClipboardError::Unavailable,
            })?;
        match answer.recv_timeout(WRITE_REPLY_TIMEOUT) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => {
                // A write still queued is cancelled and never runs; one the
                // thread has already started cannot be taken back.
                let cancel = gate.cancel();
                tracing::warn!(
                    ?cancel,
                    "macOS clipboard write got no answer from the pasteboard thread"
                );
                Err(ClipboardError::Backend(BackendFailure::Other))
            }
            Err(RecvTimeoutError::Disconnected) => Err(ClipboardError::Unavailable),
        }
    }

    /// Starts a read of the pasteboard's text.
    pub fn request_text(&self, kind: SelectionKind, token: ReadToken) {
        self.start_read(kind, token, ReadWhat::Text);
    }

    /// Starts a read of the types on the pasteboard; the answer is a
    /// [`ReadOutcome::MimeList`].
    pub fn request_mime_list(&self, kind: SelectionKind, token: ReadToken) {
        self.start_read(kind, token, ReadWhat::List);
    }

    /// Starts a read of one type of the pasteboard; the answer is a
    /// [`ReadOutcome::Bytes`], [`ReadOutcome::Empty`] when the pasteboard has
    /// nothing of that type, or a failure. A type over the read limit fails
    /// with [`ClipboardError::TooLarge`].
    pub fn request_mime(&self, kind: SelectionKind, mime: &MimeType, token: ReadToken) {
        self.start_read(kind, token, ReadWhat::Mime(mime.clone()));
    }

    /// Drains the finished reads.
    pub fn take_completed(&self) -> Vec<CompletedRead> {
        self.completed.take()
    }

    /// Sends a read to the pasteboard thread, or completes it at once when
    /// `kind` does not exist here or the thread cannot take it.
    fn start_read(&self, kind: SelectionKind, token: ReadToken, what: ReadWhat) {
        if !Self::supports(kind) {
            self.complete(kind, token, ReadOutcome::Unsupported);
            return;
        }
        let sent = self.requests.try_send(Request::Read { kind, token, what });
        if let Err(error) = sent {
            let failure = match error {
                TrySendError::Full(_) => ClipboardError::TimedOut,
                TrySendError::Disconnected(_) => ClipboardError::Unavailable,
            };
            tracing::debug!(?kind, %failure, "macOS clipboard read was not accepted");
            self.complete(kind, token, ReadOutcome::Failed(failure));
        }
    }

    /// Completes a request at once, from the calling thread.
    fn complete(&self, kind: SelectionKind, token: ReadToken, outcome: ReadOutcome) {
        self.completed.push(CompletedRead {
            token,
            kind,
            outcome,
        });
    }
}

impl Drop for MacosBackend {
    /// Tells the pasteboard thread to stop and waits [`JOIN_TIMEOUT`] for it.
    /// If the stop request cannot be queued, the thread still ends once this
    /// backend's sender is dropped, just after this returns.
    fn drop(&mut self) {
        if self.requests.try_send(Request::Shutdown).is_err() {
            tracing::debug!("macOS clipboard pasteboard thread was already gone when stopped");
        }
        if let Some(thread) = self.thread.take() {
            if self.done.recv_timeout(JOIN_TIMEOUT).is_ok() {
                drop(thread.join());
            } else {
                tracing::warn!(
                    "macOS clipboard pasteboard thread did not stop in time; leaving it"
                );
            }
        }
    }
}

impl Clipboard {
    /// Builds the macOS clipboard backend.
    ///
    /// # Errors
    ///
    /// [`ClipboardError::Unavailable`] when the process cannot reach the
    /// general pasteboard. Callers are expected to fall back to
    /// [`Clipboard::arboard`].
    pub fn macos(waker: Waker) -> Result<Self, ClipboardError> {
        let (shared_waker, backend_waker) = crate::share_waker(waker);
        Ok(Self::from_backend(
            Backend::Macos(MacosBackend::start(backend_waker)?),
            shared_waker,
        ))
    }
}
