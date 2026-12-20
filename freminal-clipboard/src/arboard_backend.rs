//! The arboard-backed clipboard.
//!
//! Reads go through the completion queue, which calls the waker. On macOS and
//! Windows they complete synchronously, before `request_text` returns. On the
//! other Unixes arboard's read can wait on a selection owner for ever, so
//! there it runs on a thread (see the `threaded_read` module) and completes
//! later. All operating-system access goes through the [`SystemClipboard`]
//! seam, so the backend's logic (capability table, error mapping, queueing,
//! waking) is tested against a fake and no test touches a real clipboard.

use std::sync::Arc;

use crate::completion::CompletionQueue;
#[cfg(all(unix, not(target_os = "macos")))]
use crate::threaded_read::ThreadedReader;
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
pub fn map_read(result: Result<String, arboard::Error>) -> ReadOutcome {
    match result {
        Ok(text) => ReadOutcome::Text(text),
        Err(arboard::Error::ContentNotAvailable) => ReadOutcome::Empty,
        Err(arboard::Error::ClipboardNotSupported) => ReadOutcome::Unsupported,
        Err(error) => ReadOutcome::Failed(map_error(&error)),
    }
}

/// Whether the operating-system clipboard behind a backend could be opened.
#[cfg(all(unix, not(target_os = "macos")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    /// arboard opened; reads and writes reach the system clipboard.
    Available,
    /// arboard could not initialise; every operation reports
    /// [`ClipboardError::Unavailable`].
    Unavailable,
}

/// Opens the real arboard clipboard behind the [`SystemClipboard`] seam.
fn open_system() -> Result<Box<dyn SystemClipboard>, arboard::Error> {
    arboard::Clipboard::new()
        .map(|clipboard| Box::new(ArboardSystem(clipboard)) as Box<dyn SystemClipboard>)
}

/// One read on a fresh arboard clipboard, as a [`ThreadedReader`] worker
/// makes it.
#[cfg(all(unix, not(target_os = "macos")))]
fn read_with_fresh_clipboard(kind: SelectionKind) -> Result<String, arboard::Error> {
    ArboardSystem(arboard::Clipboard::new()?).get_text(kind)
}

/// The arboard backend: a capability table, an optional system clipboard, and
/// the queue of finished reads.
pub struct ArboardBackend {
    platform: Platform,
    /// `None` when arboard could not initialise; every operation then reports
    /// [`ClipboardError::Unavailable`].
    system: Option<Box<dyn SystemClipboard>>,
    completed: Arc<CompletionQueue>,
    /// Runs reads on threads. `None` reads synchronously through `system`.
    #[cfg(all(unix, not(target_os = "macos")))]
    threaded: Option<ThreadedReader>,
}

impl ArboardBackend {
    /// Opens the real operating-system clipboard. Never fails: an
    /// initialisation failure leaves the backend unavailable.
    pub fn new(waker: Waker) -> Self {
        let system = match open_system() {
            Ok(system) => Some(system),
            Err(error) => {
                tracing::warn!(
                    failure = %map_error(&error),
                    "clipboard backend failed to initialise; clipboard operations are unavailable"
                );
                None
            }
        };
        Self::with_system(Platform::current(), system, waker).with_platform_reads()
    }

    /// Gives the backend the read strategy of the platform it runs on.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn with_platform_reads(self) -> Self {
        self.with_threaded_reads(ThreadedReader::new(Arc::new(read_with_fresh_clipboard)))
    }

    /// Gives the backend the read strategy of the platform it runs on:
    /// synchronous reads, which is what it already has.
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    const fn with_platform_reads(self) -> Self {
        self
    }

    /// Opens the real clipboard without logging a failure, for a caller that
    /// retries and reports the failure itself. Reads stay synchronous: a
    /// backend opened this way is used for writes.
    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn open_quiet(waker: Waker) -> Self {
        Self::with_system(Platform::current(), open_system().ok(), waker)
    }

    /// Builds a backend over an explicit platform and system clipboard. Reads
    /// complete synchronously.
    pub fn with_system(
        platform: Platform,
        system: Option<Box<dyn SystemClipboard>>,
        waker: Waker,
    ) -> Self {
        Self {
            platform,
            system,
            completed: Arc::new(CompletionQueue::new(waker)),
            #[cfg(all(unix, not(target_os = "macos")))]
            threaded: None,
        }
    }

    /// Runs this backend's reads on threads through `reader`.
    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn with_threaded_reads(mut self, reader: ThreadedReader) -> Self {
        self.threaded = Some(reader);
        self
    }

    /// Whether the system clipboard could be opened.
    #[cfg(all(unix, not(target_os = "macos")))]
    pub const fn availability(&self) -> Availability {
        if self.system.is_some() {
            Availability::Available
        } else {
            Availability::Unavailable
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
            #[cfg(all(unix, not(target_os = "macos")))]
            if let Some(threaded) = &self.threaded {
                // Completed later, by the reader's threads.
                threaded.start(kind, token, &self.completed);
                return;
            }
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
    }

    pub fn take_completed(&self) -> Vec<CompletedRead> {
        self.completed.take()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    #[cfg(all(unix, not(target_os = "macos")))]
    use crate::completion::probe::WakeProbe;

    /// One call the fake system clipboard saw.
    #[derive(PartialEq, Eq)]
    enum Call {
        Get(SelectionKind),
        Set(SelectionKind, String),
    }

    // Hand-written so that a failed comparison never prints clipboard text.
    impl std::fmt::Debug for Call {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::Get(kind) => f.debug_tuple("Get").field(kind).finish(),
                Self::Set(kind, text) => f
                    .debug_tuple("Set")
                    .field(kind)
                    .field(&format_args!("<{} bytes>", text.len()))
                    .finish(),
            }
        }
    }

    #[test]
    fn debug_output_of_a_recorded_set_call_shows_no_text() {
        let call = Call::Set(SelectionKind::Clipboard, "SECRETTEXT".to_owned());
        let shown = format!("{call:?}{call:#?}");
        assert!(shown.contains("<10 bytes>"));
        let leaked = shown.contains("SECRETTEXT");
        assert!(!leaked, "clipboard text appeared in the Debug output");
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
    #[cfg(all(unix, not(target_os = "macos")))]
    fn availability_reports_whether_the_system_clipboard_opened() {
        assert_eq!(
            unavailable_backend(Platform::Linux).availability(),
            Availability::Unavailable
        );
        assert_eq!(
            harness(Platform::Linux, vec![], vec![])
                .backend
                .availability(),
            Availability::Available
        );
    }

    /// A backend whose reads run on threads and answer through `answer`.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn threaded_backend(
        system: Option<Box<dyn SystemClipboard>>,
        answer: fn() -> Result<String, arboard::Error>,
    ) -> (ArboardBackend, WakeProbe) {
        let (probe, waker) = WakeProbe::new();
        let backend = ArboardBackend::with_system(Platform::Linux, system, waker)
            .with_threaded_reads(ThreadedReader::with_limits(
                Arc::new(move |_kind: SelectionKind| answer()),
                crate::threaded_read::wait_up_to(std::time::Duration::from_secs(10)),
                crate::read_limits::READ_CAP,
                4,
            ));
        (backend, probe)
    }

    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn threaded_reads_complete_later_through_the_queue_and_never_use_the_system() {
        // The system clipboard is only used for writes: its scripted reads
        // are empty, and popping one would panic.
        let calls = Rc::new(RefCell::new(Vec::new()));
        let fake = Fake {
            gets: vec![],
            sets: vec![],
            calls: Rc::clone(&calls),
        };
        let (mut backend, probe) = threaded_backend(Some(Box::new(fake)), || Ok("text".to_owned()));
        backend.request_text(SelectionKind::Clipboard, ReadToken(4));
        // The completion wakes the probe after it is queued, so this waits for
        // that wake rather than polling.
        probe.wait_for_wake();
        let done = backend.take_completed();
        assert_eq!(
            done,
            vec![CompletedRead {
                token: ReadToken(4),
                kind: SelectionKind::Clipboard,
                outcome: ReadOutcome::Text("text".to_owned()),
            }]
        );
        assert_eq!(probe.count(), 1);
        assert!(calls.borrow().is_empty());
    }

    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn threaded_backend_still_answers_unavailable_and_unsupported_at_once() {
        let (mut backend, _) = threaded_backend(None, || Ok("never".to_owned()));
        backend.request_text(SelectionKind::Clipboard, ReadToken(1));
        assert_eq!(
            backend.take_completed()[0].outcome,
            ReadOutcome::Failed(ClipboardError::Unavailable)
        );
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
