//! Platform clipboard and PRIMARY-selection backends for Freminal.
//!
//! This crate owns every call that reads or writes the operating-system
//! clipboard, behind one [`Clipboard`] type. It depends only on external
//! crates (and, if ever needed, `freminal-common`); it knows nothing of egui
//! or winit, so the GUI layer hands it plain values and a [`Waker`].
//!
//! Reads are asynchronous in shape: [`Clipboard::request_text`] takes a
//! caller-chosen [`ReadToken`], and the answer comes back later through
//! [`Clipboard::take_completed`]. The [`Waker`] is called whenever a completed
//! read is waiting, from whatever thread completed it, so the caller can wake
//! its event loop. A backend that can answer immediately (arboard on macOS and
//! Windows) still goes through the same queue, which keeps callers
//! backend-agnostic.

mod arboard_backend;
mod completion;
mod error;
#[cfg(all(unix, not(target_os = "macos")))]
mod read_limits;
#[cfg(all(unix, not(target_os = "macos")))]
mod thread_slots;
#[cfg(all(unix, not(target_os = "macos")))]
mod threaded_read;
#[cfg(all(unix, not(target_os = "macos")))]
mod wayland;

use std::fmt;

use arboard_backend::ArboardBackend;
pub use error::{BackendFailure, ClipboardError};
#[cfg(all(unix, not(target_os = "macos")))]
use wayland::WaylandBackend;

/// Which system selection an operation addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelectionKind {
    /// The ordinary copy/paste clipboard.
    Clipboard,
    /// The X11/Wayland PRIMARY selection (select to copy, middle-click to
    /// paste). Not available on macOS or Windows.
    Primary,
}

/// Caller-chosen identifier that pairs a read request with its completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ReadToken(pub u64);

/// The result of a read.
#[derive(Clone, PartialEq, Eq)]
pub enum ReadOutcome {
    /// The selection's text.
    Text(String),
    /// The selection is empty, or holds no text.
    Empty,
    /// This selection kind cannot be read on this platform.
    Unsupported,
    /// The read failed.
    Failed(ClipboardError),
}

// Hand-written so that logging an outcome never prints clipboard content.
impl fmt::Debug for ReadOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(text) => write!(f, "Text(<{} bytes>)", text.len()),
            Self::Empty => f.write_str("Empty"),
            Self::Unsupported => f.write_str("Unsupported"),
            Self::Failed(error) => f.debug_tuple("Failed").field(error).finish(),
        }
    }
}

/// A finished read, paired with the request that asked for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedRead {
    /// The token given to [`Clipboard::request_text`].
    pub token: ReadToken,
    /// The selection that was read.
    pub kind: SelectionKind,
    /// What the read produced.
    pub outcome: ReadOutcome,
}

/// Which implementation backs a [`Clipboard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackendKind {
    /// A guest connection to the application's own Wayland display.
    WaylandGuest,
    /// The arboard crate: X11, Windows, macOS, and the Wayland fallback.
    Arboard,
}

/// Called whenever a completed read is waiting in the queue, from whichever
/// thread completed it.
pub type Waker = Box<dyn Fn() + Send + Sync>;

enum Backend {
    Arboard(ArboardBackend),
    #[cfg(all(unix, not(target_os = "macos")))]
    // Boxed: the guest holds a connection, a queue and protocol state, far
    // larger than the arboard backend.
    Wayland(Box<WaylandBackend>),
}

/// The platform clipboard.
pub struct Clipboard {
    backend: Backend,
}

impl fmt::Debug for Clipboard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Clipboard")
            .field("backend", &self.backend())
            .finish_non_exhaustive()
    }
}

impl Clipboard {
    /// Builds the arboard-backed clipboard: the backend on every platform,
    /// and on Wayland only the fallback.
    ///
    /// This never fails. If arboard cannot initialise, the returned clipboard
    /// answers every operation with [`ClipboardError::Unavailable`].
    #[must_use]
    pub fn arboard(waker: Waker) -> Self {
        Self {
            backend: Backend::Arboard(ArboardBackend::new(waker)),
        }
    }

    /// Which backend this clipboard uses.
    #[must_use]
    pub const fn backend(&self) -> BackendKind {
        match self.backend {
            Backend::Arboard(_) => BackendKind::Arboard,
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::Wayland(_) => BackendKind::WaylandGuest,
        }
    }

    /// Whether `kind` can be used with this clipboard on this platform.
    #[must_use]
    pub const fn supports(&self, kind: SelectionKind) -> bool {
        match &self.backend {
            Backend::Arboard(backend) => backend.supports(kind),
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::Wayland(backend) => backend.supports(kind),
        }
    }

    /// Writes `text` to the selection `kind`.
    ///
    /// # Errors
    ///
    /// [`ClipboardError::Unsupported`] if `kind` is not available here,
    /// [`ClipboardError::Unavailable`] if the backend could not start, or
    /// [`ClipboardError::Backend`] if the operating system reported a failure.
    pub fn set_text(&mut self, kind: SelectionKind, text: String) -> Result<(), ClipboardError> {
        match &mut self.backend {
            Backend::Arboard(backend) => backend.set_text(kind, text),
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::Wayland(backend) => backend.set_text(kind, text),
        }
    }

    /// Starts a read of the selection `kind`. The answer is delivered through
    /// [`Clipboard::take_completed`], tagged with `token`.
    pub fn request_text(&mut self, kind: SelectionKind, token: ReadToken) {
        match &mut self.backend {
            Backend::Arboard(backend) => backend.request_text(kind, token),
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::Wayland(backend) => backend.request_text(kind, token),
        }
    }

    /// Drains the reads that have completed since the last call.
    pub fn take_completed(&mut self) -> Vec<CompletedRead> {
        match &mut self.backend {
            Backend::Arboard(backend) => backend.take_completed(),
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::Wayland(backend) => backend.take_completed(),
        }
    }

    /// Main-thread pump for backends that need one: it dispatches the
    /// Wayland guest's queued events and never blocks. A no-op for arboard.
    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn dispatch(&mut self) {
        match &mut self.backend {
            Backend::Arboard(_) => {}
            Backend::Wayland(backend) => backend.dispatch(),
        }
    }

    /// Main-thread pump for backends that need one. A no-op for arboard.
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    pub const fn dispatch(&mut self) {
        match &mut self.backend {
            Backend::Arboard(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// `Clipboard` over an explicitly unavailable system clipboard, so the
    /// test never reaches a real one.
    fn unavailable_clipboard(waker: Waker) -> Clipboard {
        Clipboard {
            backend: Backend::Arboard(ArboardBackend::with_system(
                arboard_backend::Platform::Linux,
                None,
                waker,
            )),
        }
    }

    #[test]
    fn facade_reports_backend_and_routes_reads() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        let mut clipboard = unavailable_clipboard(Box::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        assert_eq!(clipboard.backend(), BackendKind::Arboard);
        assert!(clipboard.supports(SelectionKind::Primary));
        clipboard.dispatch();
        clipboard.request_text(SelectionKind::Clipboard, ReadToken(5));
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        let done = clipboard.take_completed();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].token, ReadToken(5));
        assert_eq!(
            clipboard.set_text(SelectionKind::Clipboard, "x".to_owned()),
            Err(ClipboardError::Unavailable)
        );
    }
}
