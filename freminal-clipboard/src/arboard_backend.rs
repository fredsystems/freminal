//! The arboard-backed clipboard.
//!
//! Reads complete synchronously: the result is pushed to the completed queue
//! and the waker is called before `request_text` returns. All operating-system
//! access goes through the [`SystemClipboard`] seam, so the backend's logic
//! (capability table, error mapping, queueing, waking) is tested against a
//! fake and no test touches a real clipboard.

use crate::{
    BackendFailure, ClipboardError, CompletedRead, ReadOutcome, ReadToken, SelectionKind, Waker,
};

/// The platform family, as far as clipboard capabilities go. A value rather
/// than a `cfg` so the capability table can be tested on every platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// X11 or Wayland on a Unix other than macOS: has a PRIMARY selection.
    Linux,
    /// macOS, Windows and anything else: the ordinary clipboard only.
    Other,
}

impl Platform {
    /// The platform this binary was compiled for.
    pub const fn current() -> Self {
        if cfg!(all(unix, not(target_os = "macos"))) {
            Self::Linux
        } else {
            Self::Other
        }
    }

    /// Whether `kind` exists on this platform.
    pub const fn supports(self, kind: SelectionKind) -> bool {
        match kind {
            SelectionKind::Clipboard => true,
            SelectionKind::Primary => matches!(self, Self::Linux),
        }
    }
}

/// The operating-system clipboard, as the backend needs it. The real
/// implementation wraps `arboard::Clipboard`; tests supply a fake.
pub trait SystemClipboard {
    /// Reads the text held by `kind`.
    fn get_text(&mut self, kind: SelectionKind) -> Result<String, arboard::Error>;
    /// Replaces the text held by `kind`.
    fn set_text(&mut self, kind: SelectionKind, text: String) -> Result<(), arboard::Error>;
}

/// `arboard::Clipboard` behind the [`SystemClipboard`] seam.
struct ArboardSystem(arboard::Clipboard);

impl SystemClipboard for ArboardSystem {
    fn get_text(&mut self, kind: SelectionKind) -> Result<String, arboard::Error> {
        match kind {
            SelectionKind::Clipboard => self.0.get_text(),
            SelectionKind::Primary => get_primary(&mut self.0),
        }
    }

    fn set_text(&mut self, kind: SelectionKind, text: String) -> Result<(), arboard::Error> {
        match kind {
            SelectionKind::Clipboard => self.0.set_text(text),
            SelectionKind::Primary => set_primary(&mut self.0, text),
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn get_primary(clipboard: &mut arboard::Clipboard) -> Result<String, arboard::Error> {
    use arboard::{GetExtLinux, LinuxClipboardKind};
    clipboard
        .get()
        .clipboard(LinuxClipboardKind::Primary)
        .text()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn set_primary(clipboard: &mut arboard::Clipboard, text: String) -> Result<(), arboard::Error> {
    use arboard::{LinuxClipboardKind, SetExtLinux};
    clipboard
        .set()
        .clipboard(LinuxClipboardKind::Primary)
        .text(text)
}

// Without a PRIMARY selection these are unreachable through `ArboardBackend`
// (it checks `Platform::supports` first); they report the same thing arboard
// would.
#[cfg(not(all(unix, not(target_os = "macos"))))]
const fn get_primary(_clipboard: &mut arboard::Clipboard) -> Result<String, arboard::Error> {
    Err(arboard::Error::ClipboardNotSupported)
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn set_primary(_clipboard: &mut arboard::Clipboard, _text: String) -> Result<(), arboard::Error> {
    Err(arboard::Error::ClipboardNotSupported)
}

/// Maps an arboard failure to a [`ClipboardError`], dropping any free text the
/// backend attached.
const fn map_error(error: &arboard::Error) -> ClipboardError {
    match error {
        arboard::Error::ClipboardNotSupported => ClipboardError::Unsupported,
        arboard::Error::ClipboardOccupied => ClipboardError::Backend(BackendFailure::Occupied),
        arboard::Error::ConversionFailure => {
            ClipboardError::Backend(BackendFailure::ConversionFailure)
        }
        arboard::Error::ContentNotAvailable => {
            ClipboardError::Backend(BackendFailure::ContentNotAvailable)
        }
        _ => ClipboardError::Backend(BackendFailure::Other),
    }
}

/// Maps the result of a read to the outcome handed to the caller.
fn map_read(result: Result<String, arboard::Error>) -> ReadOutcome {
    match result {
        Ok(text) => ReadOutcome::Text(text),
        Err(arboard::Error::ContentNotAvailable) => ReadOutcome::Empty,
        Err(arboard::Error::ClipboardNotSupported) => ReadOutcome::Unsupported,
        Err(error) => ReadOutcome::Failed(map_error(&error)),
    }
}

/// The arboard backend: a capability table, an optional system clipboard, and
/// the queue of finished reads.
pub struct ArboardBackend {
    platform: Platform,
    /// `None` when arboard could not initialise; every operation then reports
    /// [`ClipboardError::Unavailable`].
    system: Option<Box<dyn SystemClipboard>>,
    waker: Waker,
    completed: Vec<CompletedRead>,
}

impl ArboardBackend {
    /// Opens the real operating-system clipboard. Never fails: an
    /// initialisation failure leaves the backend unavailable.
    pub fn new(waker: Waker) -> Self {
        let system = match arboard::Clipboard::new() {
            Ok(clipboard) => Some(Box::new(ArboardSystem(clipboard)) as Box<dyn SystemClipboard>),
            Err(error) => {
                tracing::warn!(
                    failure = %map_error(&error),
                    "clipboard backend failed to initialise; clipboard operations are unavailable"
                );
                None
            }
        };
        Self::with_system(Platform::current(), system, waker)
    }

    /// Builds a backend over an explicit platform and system clipboard.
    pub fn with_system(
        platform: Platform,
        system: Option<Box<dyn SystemClipboard>>,
        waker: Waker,
    ) -> Self {
        Self {
            platform,
            system,
            waker,
            completed: Vec::new(),
        }
    }

    pub const fn supports(&self, kind: SelectionKind) -> bool {
        self.platform.supports(kind)
    }

    pub fn set_text(&mut self, kind: SelectionKind, text: String) -> Result<(), ClipboardError> {
        if !self.platform.supports(kind) {
            return Err(ClipboardError::Unsupported);
        }
        let system = self.system.as_mut().ok_or(ClipboardError::Unavailable)?;
        system.set_text(kind, text).map_err(|error| {
            let mapped = map_error(&error);
            tracing::debug!(?kind, failure = %mapped, "clipboard write failed");
            mapped
        })
    }

    pub fn request_text(&mut self, kind: SelectionKind, token: ReadToken) {
        let outcome = if !self.platform.supports(kind) {
            ReadOutcome::Unsupported
        } else if let Some(system) = self.system.as_mut() {
            let outcome = map_read(system.get_text(kind));
            if let ReadOutcome::Failed(failure) = &outcome {
                tracing::debug!(?kind, %failure, "clipboard read failed");
            }
            outcome
        } else {
            ReadOutcome::Failed(ClipboardError::Unavailable)
        };
        self.completed.push(CompletedRead {
            token,
            kind,
            outcome,
        });
        (self.waker)();
    }

    pub fn take_completed(&mut self) -> Vec<CompletedRead> {
        std::mem::take(&mut self.completed)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// One call the fake system clipboard saw.
    #[derive(Debug, PartialEq, Eq)]
    enum Call {
        Get(SelectionKind),
        Set(SelectionKind, String),
    }

    /// Scripted system clipboard: replies are popped in order, calls recorded.
    struct Fake {
        gets: Vec<Result<String, arboard::Error>>,
        sets: Vec<Result<(), arboard::Error>>,
        calls: Rc<RefCell<Vec<Call>>>,
    }

    impl SystemClipboard for Fake {
        fn get_text(&mut self, kind: SelectionKind) -> Result<String, arboard::Error> {
            self.calls.borrow_mut().push(Call::Get(kind));
            self.gets.remove(0)
        }

        fn set_text(&mut self, kind: SelectionKind, text: String) -> Result<(), arboard::Error> {
            self.calls.borrow_mut().push(Call::Set(kind, text));
            self.sets.remove(0)
        }
    }

    struct Harness {
        backend: ArboardBackend,
        wakes: Arc<AtomicUsize>,
        calls: Rc<RefCell<Vec<Call>>>,
    }

    fn harness(
        platform: Platform,
        gets: Vec<Result<String, arboard::Error>>,
        sets: Vec<Result<(), arboard::Error>>,
    ) -> Harness {
        let wakes = Arc::new(AtomicUsize::new(0));
        let calls = Rc::new(RefCell::new(Vec::new()));
        let fake = Fake {
            gets,
            sets,
            calls: Rc::clone(&calls),
        };
        let counter = Arc::clone(&wakes);
        let wake_fn: Waker = Box::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        Harness {
            backend: ArboardBackend::with_system(platform, Some(Box::new(fake)), wake_fn),
            wakes,
            calls,
        }
    }

    fn unavailable_backend(platform: Platform) -> ArboardBackend {
        ArboardBackend::with_system(platform, None, Box::new(|| {}))
    }

    #[test]
    fn capability_table_by_platform() {
        assert!(Platform::Linux.supports(SelectionKind::Clipboard));
        assert!(Platform::Linux.supports(SelectionKind::Primary));
        assert!(Platform::Other.supports(SelectionKind::Clipboard));
        assert!(!Platform::Other.supports(SelectionKind::Primary));
    }

    #[test]
    fn supports_follows_platform() {
        let linux = harness(Platform::Linux, vec![], vec![]).backend;
        let other = harness(Platform::Other, vec![], vec![]).backend;
        assert!(linux.supports(SelectionKind::Primary));
        assert!(!other.supports(SelectionKind::Primary));
        assert!(other.supports(SelectionKind::Clipboard));
    }

    #[test]
    fn read_round_trips_token_kind_and_text() {
        let mut h = harness(Platform::Linux, vec![Ok("hello".to_owned())], vec![]);
        h.backend
            .request_text(SelectionKind::Clipboard, ReadToken(7));
        let done = h.backend.take_completed();
        assert_eq!(
            done,
            vec![CompletedRead {
                token: ReadToken(7),
                kind: SelectionKind::Clipboard,
                outcome: ReadOutcome::Text("hello".to_owned()),
            }]
        );
        assert!(h.backend.take_completed().is_empty(), "queue is drained");
    }

    #[test]
    fn completions_keep_request_order_and_tokens() {
        let mut h = harness(
            Platform::Linux,
            vec![Ok("a".to_owned()), Ok("b".to_owned())],
            vec![],
        );
        h.backend
            .request_text(SelectionKind::Clipboard, ReadToken(1));
        h.backend.request_text(SelectionKind::Primary, ReadToken(2));
        let done = h.backend.take_completed();
        assert_eq!(done.len(), 2);
        assert_eq!(done[0].token, ReadToken(1));
        assert_eq!(done[1].token, ReadToken(2));
        assert_eq!(done[1].kind, SelectionKind::Primary);
        assert_eq!(
            *h.calls.borrow(),
            vec![
                Call::Get(SelectionKind::Clipboard),
                Call::Get(SelectionKind::Primary)
            ]
        );
    }

    #[test]
    fn waker_is_called_once_per_completed_read() {
        let mut h = harness(
            Platform::Linux,
            vec![Ok("a".to_owned()), Err(arboard::Error::ContentNotAvailable)],
            vec![],
        );
        assert_eq!(h.wakes.load(Ordering::SeqCst), 0);
        h.backend
            .request_text(SelectionKind::Clipboard, ReadToken(1));
        assert_eq!(h.wakes.load(Ordering::SeqCst), 1);
        h.backend
            .request_text(SelectionKind::Clipboard, ReadToken(2));
        assert_eq!(h.wakes.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn content_not_available_completes_empty() {
        let mut h = harness(
            Platform::Linux,
            vec![Err(arboard::Error::ContentNotAvailable)],
            vec![],
        );
        h.backend
            .request_text(SelectionKind::Clipboard, ReadToken(3));
        assert_eq!(h.backend.take_completed()[0].outcome, ReadOutcome::Empty);
    }

    #[test]
    fn read_error_mapping() {
        let cases = [
            (
                arboard::Error::ClipboardNotSupported,
                ReadOutcome::Unsupported,
            ),
            (
                arboard::Error::ClipboardOccupied,
                ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Occupied)),
            ),
            (
                arboard::Error::ConversionFailure,
                ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::ConversionFailure)),
            ),
            (
                arboard::Error::Unknown {
                    description: "secret text".to_owned(),
                },
                ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Other)),
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(map_read(Err(error)), expected);
        }
    }

    #[test]
    fn write_error_mapping_drops_backend_description() {
        let error = map_error(&arboard::Error::Unknown {
            description: "secret text".to_owned(),
        });
        assert_eq!(error, ClipboardError::Backend(BackendFailure::Other));
        assert!(!format!("{error} {error:?}").contains("secret"));
        assert_eq!(
            map_error(&arboard::Error::ClipboardNotSupported),
            ClipboardError::Unsupported
        );
        assert_eq!(
            map_error(&arboard::Error::ContentNotAvailable),
            ClipboardError::Backend(BackendFailure::ContentNotAvailable)
        );
    }

    #[test]
    fn set_text_reaches_the_system_clipboard() {
        let mut h = harness(Platform::Linux, vec![], vec![Ok(()), Ok(())]);
        assert_eq!(
            h.backend.set_text(SelectionKind::Clipboard, "c".to_owned()),
            Ok(())
        );
        assert_eq!(
            h.backend.set_text(SelectionKind::Primary, "p".to_owned()),
            Ok(())
        );
        assert_eq!(
            *h.calls.borrow(),
            vec![
                Call::Set(SelectionKind::Clipboard, "c".to_owned()),
                Call::Set(SelectionKind::Primary, "p".to_owned()),
            ]
        );
    }

    #[test]
    fn set_text_maps_system_errors() {
        let mut h = harness(
            Platform::Linux,
            vec![],
            vec![Err(arboard::Error::ClipboardOccupied)],
        );
        assert_eq!(
            h.backend.set_text(SelectionKind::Clipboard, "x".to_owned()),
            Err(ClipboardError::Backend(BackendFailure::Occupied))
        );
    }

    #[test]
    fn primary_is_unsupported_without_touching_the_system() {
        let mut h = harness(Platform::Other, vec![], vec![]);
        assert_eq!(
            h.backend.set_text(SelectionKind::Primary, "x".to_owned()),
            Err(ClipboardError::Unsupported)
        );
        h.backend.request_text(SelectionKind::Primary, ReadToken(9));
        let done = h.backend.take_completed();
        assert_eq!(done[0].token, ReadToken(9));
        assert_eq!(done[0].kind, SelectionKind::Primary);
        assert_eq!(done[0].outcome, ReadOutcome::Unsupported);
        assert_eq!(h.wakes.load(Ordering::SeqCst), 1);
        assert!(h.calls.borrow().is_empty());
    }

    #[test]
    fn uninitialised_system_reports_unavailable() {
        let mut backend = unavailable_backend(Platform::Linux);
        assert_eq!(
            backend.set_text(SelectionKind::Clipboard, "x".to_owned()),
            Err(ClipboardError::Unavailable)
        );
        backend.request_text(SelectionKind::Clipboard, ReadToken(1));
        assert_eq!(
            backend.take_completed()[0].outcome,
            ReadOutcome::Failed(ClipboardError::Unavailable)
        );
    }

    #[test]
    fn outcome_debug_does_not_print_text() {
        let shown = format!("{:?}", ReadOutcome::Text("hunter2".to_owned()));
        assert!(!shown.contains("hunter2"));
        assert!(shown.contains('7'), "reports the byte length: {shown}");
    }

    #[test]
    fn current_platform_matches_cfg() {
        let expected = if cfg!(all(unix, not(target_os = "macos"))) {
            Platform::Linux
        } else {
            Platform::Other
        };
        assert_eq!(Platform::current(), expected);
    }
}
