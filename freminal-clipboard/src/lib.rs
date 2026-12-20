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
mod fd_wait;
#[cfg(any(unix, windows))]
mod formats;
#[cfg(all(test, unix, not(target_os = "macos")))]
mod log_capture;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "macos", test))]
mod macos_formats;
mod mime;
#[cfg(all(unix, not(target_os = "macos")))]
mod read_limits;
#[cfg(all(unix, not(target_os = "macos")))]
mod thread_slots;
#[cfg(all(unix, not(target_os = "macos")))]
mod threaded_read;
#[cfg(all(unix, not(target_os = "macos")))]
mod wayland;
#[cfg(windows)]
mod windows;
#[cfg(any(windows, test))]
mod windows_formats;
#[cfg(any(unix, test))]
mod write_gate;
#[cfg(all(unix, not(target_os = "macos")))]
mod x11;

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use arboard_backend::ArboardBackend;
pub use error::{BackendFailure, ClipboardError};
#[cfg(target_os = "macos")]
use macos::MacosBackend;
pub use mime::{
    ClipboardContent, InvalidMimeType, MAX_MIME_TYPE_BYTES, MimeSupport, MimeType,
    TEXT_PLAIN_READ_ORDER,
};
#[cfg(all(unix, not(target_os = "macos")))]
use wayland::WaylandBackend;
#[cfg(windows)]
use windows::WindowsBackend;
#[cfg(all(unix, not(target_os = "macos")))]
use x11::X11Backend;

/// The most types one write places on macOS and Windows, the two backends that
/// bound a write.
///
/// It equals the most entries one kitty clipboard write may carry, so a write
/// the terminal accepts and answers `DONE` is placed whole; the GUI has a test
/// that the two agree.
pub const MAX_WRITE_TYPES: usize = 64;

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
    /// The formats the selection is offered in.
    MimeList(Vec<MimeType>),
    /// The bytes of one format of the selection.
    Bytes(Arc<[u8]>),
    /// The selection is empty, or holds nothing of the requested kind.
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
            Self::MimeList(types) => write!(f, "MimeList(<{} types>)", types.len()),
            Self::Bytes(bytes) => write!(f, "Bytes(<{} bytes>)", bytes.len()),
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
    /// The X11 backend: its own selection owner on its own connection.
    X11,
    /// The Windows backend: the clipboard's own formats, one per MIME type.
    /// It is built on Windows only, but the kind exists everywhere so callers
    /// can match on it.
    Windows,
    /// The macOS backend: the general pasteboard's own types, one per MIME
    /// type. It is built on macOS only, but the kind exists everywhere so
    /// callers can match on it.
    Macos,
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
    #[cfg(all(unix, not(target_os = "macos")))]
    // Boxed: it holds channels, a connection and a thread handle.
    X11(Box<X11Backend>),
    #[cfg(windows)]
    Windows(WindowsBackend),
    #[cfg(target_os = "macos")]
    Macos(MacosBackend),
}

/// A waker the facade and its backend both hold.
type SharedWaker = Arc<dyn Fn() + Send + Sync>;

/// Splits `waker` into a shared handle for the facade and a waker for the
/// backend that calls through the same handle.
fn share_waker(waker: Waker) -> (SharedWaker, Waker) {
    let shared: SharedWaker = Arc::from(waker);
    let for_backend = Arc::clone(&shared);
    (shared, Box::new(move || for_backend()))
}

/// What a pending read was asked for, when that is not plain text. The
/// backends only read text, so the facade converts their answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadShape {
    /// The list of formats on offer.
    MimeList,
    /// The bytes of one text format.
    Mime,
}

impl ReadShape {
    /// Turns the backend's text answer into the answer this shape asked for.
    /// Errors and unsupported selections pass through unchanged.
    fn convert(self, outcome: ReadOutcome) -> ReadOutcome {
        match (self, outcome) {
            (Self::MimeList, ReadOutcome::Text(text)) if !text.is_empty() => {
                ReadOutcome::MimeList(vec![MimeType::text_plain()])
            }
            (Self::MimeList, ReadOutcome::Text(_) | ReadOutcome::Empty) => {
                ReadOutcome::MimeList(Vec::new())
            }
            (Self::Mime, ReadOutcome::Text(text)) if !text.is_empty() => {
                ReadOutcome::Bytes(Arc::from(text.into_bytes()))
            }
            (Self::Mime, ReadOutcome::Text(_)) => ReadOutcome::Empty,
            (_, other) => other,
        }
    }
}

/// The platform clipboard.
pub struct Clipboard {
    backend: Backend,
    /// Called for reads the facade completes itself.
    waker: SharedWaker,
    /// Reads in flight that were asked for as something other than text.
    shapes: HashMap<ReadToken, ReadShape>,
    /// Reads the facade completed itself, waiting to be taken.
    immediate: Vec<CompletedRead>,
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
        let (shared, backend_waker) = share_waker(waker);
        Self::from_backend(Backend::Arboard(ArboardBackend::new(backend_waker)), shared)
    }

    /// Wraps `backend`, whose waker must call `waker`.
    fn from_backend(backend: Backend, waker: SharedWaker) -> Self {
        Self {
            backend,
            waker,
            shapes: HashMap::new(),
            immediate: Vec::new(),
        }
    }

    /// Which backend this clipboard uses.
    #[must_use]
    pub const fn backend(&self) -> BackendKind {
        match self.backend {
            Backend::Arboard(_) => BackendKind::Arboard,
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::Wayland(_) => BackendKind::WaylandGuest,
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::X11(_) => BackendKind::X11,
            #[cfg(windows)]
            Backend::Windows(_) => BackendKind::Windows,
            #[cfg(target_os = "macos")]
            Backend::Macos(_) => BackendKind::Macos,
        }
    }

    /// Whether `kind` can be used with this clipboard on this platform.
    #[must_use]
    pub const fn supports(&self, kind: SelectionKind) -> bool {
        match &self.backend {
            Backend::Arboard(backend) => backend.supports(kind),
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::Wayland(backend) => backend.supports(kind),
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::X11(_) => X11Backend::supports(kind),
            #[cfg(windows)]
            Backend::Windows(_) => WindowsBackend::supports(kind),
            #[cfg(target_os = "macos")]
            Backend::Macos(_) => MacosBackend::supports(kind),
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
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::X11(backend) => backend.set_text(kind, &text),
            #[cfg(windows)]
            Backend::Windows(_) => WindowsBackend::set_text(kind, &text),
            #[cfg(target_os = "macos")]
            Backend::Macos(backend) => backend.set_text(kind, &text),
        }
    }

    /// Starts a read of the selection `kind`. The answer is delivered through
    /// [`Clipboard::take_completed`], tagged with `token`.
    ///
    /// Tokens must be unique among the reads that are still outstanding.
    pub fn request_text(&mut self, kind: SelectionKind, token: ReadToken) {
        self.shapes.remove(&token);
        self.start_text_read(kind, token);
    }

    fn start_text_read(&mut self, kind: SelectionKind, token: ReadToken) {
        match &mut self.backend {
            Backend::Arboard(backend) => backend.request_text(kind, token),
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::Wayland(backend) => backend.request_text(kind, token),
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::X11(backend) => backend.request_text(kind, token),
            #[cfg(windows)]
            Backend::Windows(backend) => backend.request_text(kind, token),
            #[cfg(target_os = "macos")]
            Backend::Macos(backend) => backend.request_text(kind, token),
        }
    }

    /// Writes `content` to the selection `kind`.
    ///
    /// A backend that only carries text writes the content's plain-text form
    /// (see [`ClipboardContent::text_plain`]) and drops every other format.
    ///
    /// # Errors
    ///
    /// [`ClipboardError::NotRepresentable`] when the content has no plain-text
    /// form or that text is not valid UTF-8; otherwise as
    /// [`Clipboard::set_text`].
    pub fn set_content(
        &mut self,
        kind: SelectionKind,
        content: &ClipboardContent,
    ) -> Result<(), ClipboardError> {
        #[cfg(all(unix, not(target_os = "macos")))]
        match &mut self.backend {
            Backend::Wayland(backend) => return backend.set_content(kind, content),
            Backend::X11(backend) => return backend.set_content(kind, content),
            Backend::Arboard(_) => {}
        }
        #[cfg(windows)]
        if matches!(self.backend, Backend::Windows(_)) {
            return WindowsBackend::set_content(kind, content);
        }
        #[cfg(target_os = "macos")]
        if let Backend::Macos(backend) = &self.backend {
            return backend.set_content(kind, content);
        }
        let bytes = content
            .text_plain()
            .ok_or(ClipboardError::NotRepresentable)?;
        let text = std::str::from_utf8(bytes).map_err(|_| ClipboardError::NotRepresentable)?;
        self.set_text(kind, text.to_owned())
    }

    /// Starts a read of the formats the selection `kind` is offered in. The
    /// answer is a [`ReadOutcome::MimeList`] delivered through
    /// [`Clipboard::take_completed`], tagged with `token`.
    ///
    /// Tokens must be unique among the reads that are still outstanding.
    pub fn request_mime_list(&mut self, kind: SelectionKind, token: ReadToken) {
        #[cfg(all(unix, not(target_os = "macos")))]
        match &self.backend {
            Backend::Wayland(backend) => {
                self.shapes.remove(&token);
                backend.request_mime_list(kind, token);
                return;
            }
            Backend::X11(backend) => {
                self.shapes.remove(&token);
                backend.request_mime_list(kind, token);
                return;
            }
            Backend::Arboard(_) => {}
        }
        #[cfg(windows)]
        if let Backend::Windows(backend) = &self.backend {
            self.shapes.remove(&token);
            backend.request_mime_list(kind, token);
            return;
        }
        #[cfg(target_os = "macos")]
        if let Backend::Macos(backend) = &self.backend {
            self.shapes.remove(&token);
            backend.request_mime_list(kind, token);
            return;
        }
        self.shapes.insert(token, ReadShape::MimeList);
        self.start_text_read(kind, token);
    }

    /// Starts a read of one format of the selection `kind`. The answer is a
    /// [`ReadOutcome::Bytes`], or [`ReadOutcome::Empty`] when the selection
    /// holds nothing in that format, delivered through
    /// [`Clipboard::take_completed`], tagged with `token`.
    ///
    /// Tokens must be unique among the reads that are still outstanding.
    pub fn request_mime(&mut self, kind: SelectionKind, mime: &MimeType, token: ReadToken) {
        #[cfg(all(unix, not(target_os = "macos")))]
        match &self.backend {
            Backend::Wayland(backend) => {
                self.shapes.remove(&token);
                backend.request_mime(kind, mime, token);
                return;
            }
            Backend::X11(backend) => {
                self.shapes.remove(&token);
                backend.request_mime(kind, mime, token);
                return;
            }
            Backend::Arboard(_) => {}
        }
        #[cfg(windows)]
        if let Backend::Windows(backend) = &self.backend {
            self.shapes.remove(&token);
            backend.request_mime(kind, mime, token);
            return;
        }
        #[cfg(target_os = "macos")]
        if let Backend::Macos(backend) = &self.backend {
            self.shapes.remove(&token);
            backend.request_mime(kind, mime, token);
            return;
        }
        if mime.is_text_plain_spelling() {
            self.shapes.insert(token, ReadShape::Mime);
            self.start_text_read(kind, token);
            return;
        }
        self.shapes.remove(&token);
        let outcome = if self.supports(kind) {
            ReadOutcome::Empty
        } else {
            ReadOutcome::Unsupported
        };
        self.immediate.push(CompletedRead {
            token,
            kind,
            outcome,
        });
        (self.waker)();
    }

    /// How much of a selection's content this clipboard can carry: any format
    /// on the Wayland guest, the X11 backend, the Windows backend and the
    /// macOS backend, plain text only on arboard.
    #[must_use]
    pub const fn mime_support(&self, _kind: SelectionKind) -> MimeSupport {
        match &self.backend {
            Backend::Arboard(_) => MimeSupport::TextOnly,
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::Wayland(_) => WaylandBackend::MIME_SUPPORT,
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::X11(_) => X11Backend::MIME_SUPPORT,
            #[cfg(windows)]
            Backend::Windows(_) => WindowsBackend::MIME_SUPPORT,
            #[cfg(target_os = "macos")]
            Backend::Macos(_) => MacosBackend::MIME_SUPPORT,
        }
    }

    /// Drains the reads that have completed since the last call.
    pub fn take_completed(&mut self) -> Vec<CompletedRead> {
        let mut done = match &mut self.backend {
            Backend::Arboard(backend) => backend.take_completed(),
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::Wayland(backend) => backend.take_completed(),
            #[cfg(all(unix, not(target_os = "macos")))]
            Backend::X11(backend) => backend.take_completed(),
            #[cfg(windows)]
            Backend::Windows(backend) => backend.take_completed(),
            #[cfg(target_os = "macos")]
            Backend::Macos(backend) => backend.take_completed(),
        };
        done.append(&mut self.immediate);
        for read in &mut done {
            if let Some(shape) = self.shapes.remove(&read.token) {
                let outcome = std::mem::replace(&mut read.outcome, ReadOutcome::Empty);
                read.outcome = shape.convert(outcome);
            }
        }
        done
    }

    /// Main-thread pump for backends that need one: it dispatches the
    /// Wayland guest's queued events and never blocks. A no-op for arboard
    /// and X11.
    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn dispatch(&mut self) {
        match &mut self.backend {
            Backend::Arboard(_) | Backend::X11(_) => {}
            Backend::Wayland(backend) => backend.dispatch(),
        }
    }

    /// Main-thread pump for backends that need one. A no-op for arboard,
    /// Windows and macOS.
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    pub const fn dispatch(&mut self) {
        match &mut self.backend {
            Backend::Arboard(_) => {}
            #[cfg(windows)]
            Backend::Windows(_) => {}
            #[cfg(target_os = "macos")]
            Backend::Macos(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn debug_output_of_a_read_outcome_and_a_completed_read_shows_no_payload() {
        let text = ReadOutcome::Text("SECRETTEXT".to_owned());
        let bytes = ReadOutcome::Bytes(Arc::from(&b"SECRETTEXT"[..]));
        let completed = CompletedRead {
            token: ReadToken(1),
            kind: SelectionKind::Clipboard,
            outcome: text.clone(),
        };
        for shown in [
            format!("{text:?}{text:#?}"),
            format!("{bytes:?}{bytes:#?}"),
            format!("{completed:?}{completed:#?}"),
        ] {
            assert!(shown.contains("<10 bytes>"), "the length is shown");
            let leaked = ["SECRETTEXT", "83, 69, 67"]
                .iter()
                .any(|marker| shown.contains(marker));
            assert!(!leaked, "clipboard content appeared in the Debug output");
        }
    }

    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::arboard_backend::SystemClipboard;

    /// `Clipboard` over an explicitly unavailable system clipboard, so the
    /// test never reaches a real one.
    fn unavailable_clipboard(waker: Waker) -> Clipboard {
        clipboard_over(None, waker)
    }

    /// `Clipboard` over `system`, a Linux-shaped platform (PRIMARY exists).
    fn clipboard_over(system: Option<Box<dyn SystemClipboard>>, waker: Waker) -> Clipboard {
        let (shared, backend_waker) = share_waker(waker);
        Clipboard::from_backend(
            Backend::Arboard(ArboardBackend::with_system(
                arboard_backend::Platform::Linux,
                system,
                backend_waker,
            )),
            shared,
        )
    }

    /// A system clipboard holding one piece of text, recording writes.
    struct Held {
        text: Option<String>,
        written: Arc<Mutex<Vec<(SelectionKind, String)>>>,
    }

    impl SystemClipboard for Held {
        fn get_text(&mut self, _kind: SelectionKind) -> Result<String, arboard::Error> {
            self.text.clone().ok_or(arboard::Error::ContentNotAvailable)
        }

        fn set_text(&mut self, kind: SelectionKind, text: String) -> Result<(), arboard::Error> {
            self.written.lock().expect("written").push((kind, text));
            Ok(())
        }
    }

    type Written = Arc<Mutex<Vec<(SelectionKind, String)>>>;

    fn holding(text: Option<&str>) -> (Clipboard, Written, Arc<AtomicUsize>) {
        let written: Written = Arc::new(Mutex::new(Vec::new()));
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        let clipboard = clipboard_over(
            Some(Box::new(Held {
                text: text.map(str::to_owned),
                written: Arc::clone(&written),
            })),
            Box::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }),
        );
        (clipboard, written, wakes)
    }

    fn mime(name: &str) -> MimeType {
        MimeType::new(name).expect("valid mime type")
    }

    fn content(entries: &[(&str, &[u8])]) -> ClipboardContent {
        ClipboardContent {
            entries: entries
                .iter()
                .map(|(name, data)| (mime(name), Arc::from(*data)))
                .collect(),
            aliases: Vec::new(),
        }
    }

    fn only_outcome(clipboard: &mut Clipboard) -> ReadOutcome {
        let mut done = clipboard.take_completed();
        assert_eq!(done.len(), 1);
        done.remove(0).outcome
    }

    #[test]
    fn set_content_writes_the_plain_text_form() {
        let (mut clipboard, written, _) = holding(None);
        let both = content(&[("image/png", b"png"), ("UTF8_STRING", b"hello")]);
        assert_eq!(
            clipboard.set_content(SelectionKind::Clipboard, &both),
            Ok(())
        );
        assert_eq!(
            *written.lock().expect("written"),
            [(SelectionKind::Clipboard, "hello".to_owned())]
        );
    }

    #[test]
    fn set_content_without_text_is_not_representable() {
        let (mut clipboard, written, _) = holding(None);
        let image = content(&[("image/png", b"png")]);
        assert_eq!(
            clipboard.set_content(SelectionKind::Clipboard, &image),
            Err(ClipboardError::NotRepresentable)
        );
        assert!(written.lock().expect("written").is_empty());
    }

    #[test]
    fn set_content_with_non_utf8_text_is_not_representable() {
        let (mut clipboard, written, _) = holding(None);
        let bad = content(&[("text/plain", &[0xff, 0xfe])]);
        assert_eq!(
            clipboard.set_content(SelectionKind::Clipboard, &bad),
            Err(ClipboardError::NotRepresentable)
        );
        assert!(written.lock().expect("written").is_empty());
    }

    #[test]
    fn request_mime_list_of_text_lists_text_plain() {
        let (mut clipboard, _, wakes) = holding(Some("hi"));
        clipboard.request_mime_list(SelectionKind::Clipboard, ReadToken(1));
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert_eq!(
            only_outcome(&mut clipboard),
            ReadOutcome::MimeList(vec![MimeType::text_plain()])
        );
    }

    #[test]
    fn request_mime_list_of_nothing_is_an_empty_list() {
        let (mut clipboard, _, _) = holding(None);
        clipboard.request_mime_list(SelectionKind::Clipboard, ReadToken(1));
        assert_eq!(
            only_outcome(&mut clipboard),
            ReadOutcome::MimeList(Vec::new())
        );
        let (mut clipboard, _, _) = holding(Some(""));
        clipboard.request_mime_list(SelectionKind::Clipboard, ReadToken(2));
        assert_eq!(
            only_outcome(&mut clipboard),
            ReadOutcome::MimeList(Vec::new())
        );
    }

    #[test]
    fn request_mime_list_passes_errors_through() {
        let mut clipboard = unavailable_clipboard(Box::new(|| {}));
        clipboard.request_mime_list(SelectionKind::Clipboard, ReadToken(1));
        assert_eq!(
            only_outcome(&mut clipboard),
            ReadOutcome::Failed(ClipboardError::Unavailable)
        );
    }

    #[test]
    fn request_mime_of_a_text_spelling_yields_bytes() {
        let (mut clipboard, _, _) = holding(Some("hello"));
        clipboard.request_mime(SelectionKind::Clipboard, &mime("UTF8_STRING"), ReadToken(1));
        assert_eq!(
            only_outcome(&mut clipboard),
            ReadOutcome::Bytes(Arc::from(&b"hello"[..]))
        );
    }

    #[test]
    fn request_mime_of_text_with_no_text_is_empty() {
        let (mut clipboard, _, _) = holding(None);
        clipboard.request_mime(SelectionKind::Clipboard, &mime("text/plain"), ReadToken(1));
        assert_eq!(only_outcome(&mut clipboard), ReadOutcome::Empty);
    }

    #[test]
    fn request_mime_of_another_format_is_empty_and_wakes() {
        let (mut clipboard, _, wakes) = holding(Some("hello"));
        clipboard.request_mime(SelectionKind::Primary, &mime("image/png"), ReadToken(1));
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert_eq!(only_outcome(&mut clipboard), ReadOutcome::Empty);
    }

    #[test]
    fn a_plain_text_read_is_not_converted() {
        let (mut clipboard, _, _) = holding(Some("hi"));
        clipboard.request_mime_list(SelectionKind::Clipboard, ReadToken(1));
        clipboard.request_text(SelectionKind::Clipboard, ReadToken(2));
        let done = clipboard.take_completed();
        assert_eq!(done.len(), 2);
        assert!(matches!(done[0].outcome, ReadOutcome::MimeList(_)));
        assert_eq!(done[1].outcome, ReadOutcome::Text("hi".to_owned()));
    }

    #[test]
    fn mime_support_is_text_only() {
        let (clipboard, _, _) = holding(None);
        assert_eq!(
            clipboard.mime_support(SelectionKind::Clipboard),
            MimeSupport::TextOnly
        );
        assert_eq!(
            clipboard.mime_support(SelectionKind::Primary),
            MimeSupport::TextOnly
        );
    }

    #[test]
    fn debug_of_new_outcomes_never_shows_bytes() {
        let bytes = ReadOutcome::Bytes(Arc::from(&b"hunter2"[..]));
        assert_eq!(format!("{bytes:?}"), "Bytes(<7 bytes>)");
        let list = ReadOutcome::MimeList(vec![mime("text/plain"), mime("image/png")]);
        assert_eq!(format!("{list:?}"), "MimeList(<2 types>)");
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
