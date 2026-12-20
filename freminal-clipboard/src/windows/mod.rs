//! The Windows clipboard backend.
//!
//! Windows has one clipboard and no PRIMARY selection. Every operation opens
//! the clipboard, works, and closes it on the calling thread, as arboard does
//! on Windows, so a read completes before `request_*` returns: it goes through
//! the same completion queue and waker as every other backend, which keeps
//! callers backend-agnostic. Which Windows format a MIME type maps to is
//! decided in `windows_formats`, which is compiled and tested on every
//! platform; the calls into the operating system are in `ops`.
//!
//! The backend carries any MIME type: a name that is not a standard format is
//! registered with Windows as a format under that name.

mod ops;

#[cfg(test)]
mod live_tests;

use std::sync::Arc;

use crate::completion::CompletionQueue;
use crate::{
    Backend, Clipboard, ClipboardContent, ClipboardError, CompletedRead, MimeSupport, MimeType,
    ReadOutcome, ReadToken, SelectionKind, Waker,
};

/// The Windows clipboard.
pub struct WindowsBackend {
    completed: Arc<CompletionQueue>,
}

impl WindowsBackend {
    /// How much of a selection's content this backend carries: every format.
    pub const MIME_SUPPORT: MimeSupport = MimeSupport::AnyMime;

    /// A backend that calls `waker` after each completed read.
    ///
    /// Starting does not open the clipboard. A probe could not tell a window
    /// station that refuses the process from a clipboard another program holds
    /// at that moment: both fail `OpenClipboard` with `ERROR_ACCESS_DENIED`,
    /// and the error of the last attempt is returned unchanged. A wrong guess
    /// would lose the backend for the whole session, and falling back to
    /// arboard could not help a refused window station anyway, since it calls
    /// the same `OpenClipboard`. Each operation reports its own failure.
    fn start(waker: Waker) -> Self {
        Self {
            completed: Arc::new(CompletionQueue::new(waker)),
        }
    }

    /// Only the ordinary clipboard exists on Windows.
    pub const fn supports(kind: SelectionKind) -> bool {
        matches!(kind, SelectionKind::Clipboard)
    }

    /// Writes `text` as the clipboard's only content.
    pub fn set_text(kind: SelectionKind, text: &str) -> Result<(), ClipboardError> {
        Self::set_content(kind, &ClipboardContent::from_text(text))
    }

    /// Replaces the clipboard's content with `content`.
    pub fn set_content(
        kind: SelectionKind,
        content: &ClipboardContent,
    ) -> Result<(), ClipboardError> {
        if !Self::supports(kind) {
            return Err(ClipboardError::Unsupported);
        }
        ops::write_content(content)
    }

    /// Reads the clipboard's text; the answer is already waiting in the queue.
    pub fn request_text(&self, kind: SelectionKind, token: ReadToken) {
        self.complete(kind, token, ops::read_text);
    }

    /// Reads the formats on the clipboard; the answer is a
    /// [`ReadOutcome::MimeList`].
    pub fn request_mime_list(&self, kind: SelectionKind, token: ReadToken) {
        self.complete(kind, token, ops::list_mimes);
    }

    /// Reads one format of the clipboard; the answer is a
    /// [`ReadOutcome::Bytes`], [`ReadOutcome::Empty`] when the clipboard has
    /// nothing in that format, or a failure. A format over the read limit
    /// fails with [`ClipboardError::TooLarge`].
    pub fn request_mime(&self, kind: SelectionKind, mime: &MimeType, token: ReadToken) {
        self.complete(kind, token, || ops::read_mime(mime));
    }

    /// Drains the finished reads.
    pub fn take_completed(&self) -> Vec<CompletedRead> {
        self.completed.take()
    }

    /// Runs `read` unless `kind` does not exist here, and queues its answer.
    fn complete(&self, kind: SelectionKind, token: ReadToken, read: impl FnOnce() -> ReadOutcome) {
        let outcome = if Self::supports(kind) {
            read()
        } else {
            ReadOutcome::Unsupported
        };
        if let ReadOutcome::Failed(failure) = &outcome {
            tracing::debug!(?kind, %failure, "Windows clipboard read failed");
        }
        self.completed.push(CompletedRead {
            token,
            kind,
            outcome,
        });
    }
}

impl Clipboard {
    /// Builds the Windows clipboard backend.
    ///
    /// Starting opens nothing, so this does not fail today; it returns a
    /// `Result` so a caller keeps its fallback to [`Clipboard::arboard`] for
    /// any failure a later version reports. Whether the clipboard can be
    /// opened is not decided here: each operation reports its own failure
    /// (for example [`BackendFailure::Occupied`]).
    ///
    /// # Errors
    ///
    /// None at present.
    pub fn windows(waker: Waker) -> Result<Self, ClipboardError> {
        let (shared_waker, backend_waker) = crate::share_waker(waker);
        Ok(Self::from_backend(
            Backend::Windows(WindowsBackend::start(backend_waker)),
            shared_waker,
        ))
    }
}
