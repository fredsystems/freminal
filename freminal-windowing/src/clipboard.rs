// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The clipboard's place in the event loop: which backend is built, who owns
//! it, how it is woken and dispatched, and how it shapes the idle control flow.
//!
//! egui-winit's own clipboard is switched off, so freminal owns copy, paste and
//! PRIMARY through [`freminal_clipboard::Clipboard`]. On Wayland that is a guest
//! on winit's own connection, which only works while it is created before the
//! first window is mapped and dropped before the display goes away. The event
//! loop's `Handler` holds a [`ClipboardHost`] to guarantee
//! both.
//!
//! The pieces that decide something are pure functions with tests
//! ([`choose_backend`], [`idle_control_flow`], [`waker_from_sender`]); the host
//! wires them to the live event loop, which no test can start.

use std::fmt::Display;
use std::mem::ManuallyDrop;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use freminal_clipboard::{
    BackendKind, Clipboard, ClipboardContent, ClipboardError, CompletedRead, MimeSupport, MimeType,
    ReadOutcome, ReadToken, SelectionKind, Waker,
};
use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use tracing::{debug, info, warn};
use winit::event_loop::{ControlFlow, EventLoopProxy};
use winit::window::Window;

use crate::UserEvent;

/// How far ahead the idle wake deadline is set when the Wayland guest
/// clipboard is in use and no repaint is pending.
///
/// The deadline exists only to make winit's Wayland loop run `about_to_wait`
/// for wakes that carry no winit event. Under `ControlFlow::Wait` that loop
/// swallows a socket wake that produces no winit event
/// (`platform_impl/linux/wayland/event_loop/mod.rs` in winit 0.30, where it
/// `continue`s only when its timeout is `None`), so another client's paste
/// request, which reaches only the guest's queue, would wait for the next input
/// event. Under any `WaitUntil` the same wake runs `about_to_wait`, where the
/// guest is dispatched. The deadline is never meant to fire, and it is re-armed
/// on every pass, so its length only has to be long enough that a firing costs
/// nothing.
const FAR_WAKE: Duration = Duration::from_hours(1);

/// The control flow for an event loop that is waiting for something to do.
///
/// `earliest_deadline` is the nearest repaint deadline across all windows.
/// A deadline always wins. With none, only the Wayland guest backend needs the
/// far deadline described at [`FAR_WAKE`]; every other backend sleeps on
/// `Wait`, which costs nothing and has no such blind spot.
pub fn idle_control_flow(
    backend: BackendKind,
    earliest_deadline: Option<Instant>,
    now: Instant,
) -> ControlFlow {
    match (earliest_deadline, backend) {
        (Some(deadline), _) => ControlFlow::WaitUntil(deadline),
        (None, BackendKind::WaylandGuest) => ControlFlow::WaitUntil(now + FAR_WAKE),
        (
            None,
            BackendKind::Arboard | BackendKind::X11 | BackendKind::Windows | BackendKind::Macos,
        ) => ControlFlow::Wait,
    }
}

/// The display protocol a window runs on, as far as the clipboard choice cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayKind {
    Wayland,
    /// X11, through Xlib or XCB.
    X11,
    /// Windows.
    Windows,
    /// macOS, through `AppKit`.
    Macos,
    /// Anything else.
    Other,
}

impl DisplayKind {
    /// The protocol behind `display`.
    pub(crate) const fn of(display: RawDisplayHandle) -> Self {
        match display {
            RawDisplayHandle::Wayland(_) => Self::Wayland,
            RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_) => Self::X11,
            RawDisplayHandle::Windows(_) => Self::Windows,
            RawDisplayHandle::AppKit(_) => Self::Macos,
            _ => Self::Other,
        }
    }
}

/// Why the arboard backend was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArboardReason {
    /// The window is on neither Wayland nor X11, so there is no native
    /// backend to try.
    NoNativeBackend,
    /// The guest could not start, and arboard is the fallback.
    GuestFailed,
    /// The X11 backend could not start, and arboard is the fallback.
    X11Failed,
    /// The Windows backend reported a failure on starting, and arboard is the
    /// fallback. (It opens nothing at start, so a refused or busy clipboard
    /// shows up in the operation that meets it instead.)
    WindowsFailed,
    /// The macOS backend could not start, and arboard is the fallback.
    MacosFailed,
}

/// The backend a window's display gets.
#[derive(Debug, PartialEq, Eq)]
pub enum BackendChoice<G> {
    /// The Wayland guest started; this is the clipboard it built.
    Guest(G),
    /// The X11 backend started; this is the clipboard it built.
    X11(G),
    /// The Windows backend started; this is the clipboard it built.
    Windows(G),
    /// The macOS backend started; this is the clipboard it built.
    Macos(G),
    /// Use `Clipboard::arboard`.
    Arboard(ArboardReason),
}

/// Choose the backend for a display of kind `display`.
///
/// `start_guest` runs only on Wayland, `start_x11` only on X11 and
/// `start_windows` only on Windows and `start_macos` only on macOS, and each
/// at most once. A failure is logged and answered with the arboard fallback,
/// never propagated: a clipboard that cannot start must not stop the terminal
/// from starting.
pub fn choose_backend<G, E: Display>(
    display: DisplayKind,
    start_guest: impl FnOnce() -> Result<G, E>,
    start_x11: impl FnOnce() -> Result<G, E>,
    start_windows: impl FnOnce() -> Result<G, E>,
    start_macos: impl FnOnce() -> Result<G, E>,
) -> BackendChoice<G> {
    match display {
        DisplayKind::Other => BackendChoice::Arboard(ArboardReason::NoNativeBackend),
        DisplayKind::Wayland => match start_guest() {
            Ok(guest) => BackendChoice::Guest(guest),
            Err(error) => {
                warn!(%error, "Wayland guest clipboard unavailable, using the fallback");
                BackendChoice::Arboard(ArboardReason::GuestFailed)
            }
        },
        DisplayKind::X11 => match start_x11() {
            Ok(clipboard) => BackendChoice::X11(clipboard),
            Err(error) => {
                warn!(%error, "X11 clipboard unavailable, using the fallback");
                BackendChoice::Arboard(ArboardReason::X11Failed)
            }
        },
        DisplayKind::Windows => match start_windows() {
            Ok(clipboard) => BackendChoice::Windows(clipboard),
            Err(error) => {
                warn!(%error, "Windows clipboard unavailable, using the fallback");
                BackendChoice::Arboard(ArboardReason::WindowsFailed)
            }
        },
        DisplayKind::Macos => match start_macos() {
            Ok(clipboard) => BackendChoice::Macos(clipboard),
            Err(error) => {
                warn!(%error, "macOS clipboard unavailable, using the fallback");
                BackendChoice::Arboard(ArboardReason::MacosFailed)
            }
        },
    }
}

/// A [`Waker`] that calls `send`, ignoring a failure.
///
/// A read thread can finish after the event loop has exited, when sending to it
/// fails. That is expected and harmless, so it is logged at `debug`, without
/// the error (it can carry the event) or any clipboard text.
pub fn waker_from_sender<E>(send: impl Fn() -> Result<(), E> + Send + Sync + 'static) -> Waker {
    Box::new(move || {
        if send().is_err() {
            debug!("clipboard waker: the event loop has exited");
        }
    })
}

/// A [`Waker`] that posts [`UserEvent::ClipboardReadReady`] to the event loop.
fn proxy_waker(proxy: EventLoopProxy<UserEvent>) -> Waker {
    // The proxy is `Send` but not `Sync` on every platform, and the waker must
    // be both. A poisoned lock still holds a usable proxy.
    let proxy = Mutex::new(proxy);
    waker_from_sender(move || {
        proxy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send_event(UserEvent::ClipboardReadReady)
    })
}

/// Starts the Wayland guest on the display behind `display`.
#[cfg(all(unix, not(target_os = "macos")))]
fn start_wayland_guest(
    display: RawDisplayHandle,
    waker: Waker,
) -> Result<Clipboard, ClipboardError> {
    let RawDisplayHandle::Wayland(handle) = display else {
        return Err(ClipboardError::Unavailable);
    };
    // SAFETY: `handle.display` is the live `wl_display` of a window the event
    // loop just created, and the event loop owns that connection. The returned
    // clipboard goes straight into a `ClipboardHost`, which never drops it
    // implicitly (it holds it in `ManuallyDrop`) and drops it only in
    // `ClipboardHost::release`, called from `exiting`. winit's `run_app` drops
    // the event loop, which disconnects the display, only after `exiting` has
    // returned, so the display outlives the clipboard on every path.
    unsafe { Clipboard::wayland_guest(handle.display, waker) }
}

/// Platforms without Wayland have no guest to start.
#[cfg(not(all(unix, not(target_os = "macos"))))]
fn start_wayland_guest(
    _display: RawDisplayHandle,
    _waker: Waker,
) -> Result<Clipboard, ClipboardError> {
    Err(ClipboardError::Unsupported)
}

/// Starts the X11 clipboard on the display named by `$DISPLAY`.
#[cfg(all(unix, not(target_os = "macos")))]
fn start_x11(waker: Waker) -> Result<Clipboard, ClipboardError> {
    Clipboard::x11(waker)
}

/// Platforms without X11 have no such backend to start.
#[cfg(not(all(unix, not(target_os = "macos"))))]
fn start_x11(_waker: Waker) -> Result<Clipboard, ClipboardError> {
    Err(ClipboardError::Unsupported)
}

/// Starts the Windows clipboard backend.
#[cfg(windows)]
fn start_windows(waker: Waker) -> Result<Clipboard, ClipboardError> {
    Clipboard::windows(waker)
}

/// Platforms other than Windows have no such backend to start.
#[cfg(not(windows))]
fn start_windows(_waker: Waker) -> Result<Clipboard, ClipboardError> {
    Err(ClipboardError::Unsupported)
}

/// Starts the macOS clipboard backend.
#[cfg(target_os = "macos")]
fn start_macos(waker: Waker) -> Result<Clipboard, ClipboardError> {
    Clipboard::macos(waker)
}

/// Platforms other than macOS have no such backend to start.
#[cfg(not(target_os = "macos"))]
fn start_macos(_waker: Waker) -> Result<Clipboard, ClipboardError> {
    Err(ClipboardError::Unsupported)
}

/// What [`write_copies`] needs from a clipboard, so the routing can be tested
/// without a real one.
trait CopySink {
    fn supports(&self, kind: SelectionKind) -> bool;
    fn set_text(&mut self, kind: SelectionKind, text: String) -> Result<(), ClipboardError>;
}

impl CopySink for Clipboard {
    fn supports(&self, kind: SelectionKind) -> bool {
        Self::supports(self, kind)
    }

    fn set_text(&mut self, kind: SelectionKind, text: String) -> Result<(), ClipboardError> {
        Self::set_text(self, kind, text)
    }
}

/// Writes each of `copies` to `sink`, in order.
///
/// A selection the platform does not have (PRIMARY on macOS and Windows) is
/// skipped quietly: egui emits a PRIMARY write for every settled text-field
/// selection and its absence is not a failure. A failed write is logged at
/// `debug` with the error kind only, never the text.
fn write_copies(sink: &mut impl CopySink, copies: Vec<(SelectionKind, String)>) {
    for (kind, text) in copies {
        if !sink.supports(kind) {
            debug!(?kind, "selection not available here, copy skipped");
            continue;
        }
        if let Err(error) = sink.set_text(kind, text) {
            debug!(?kind, %error, "clipboard copy failed");
        }
    }
}

/// What the read bookkeeping needs from a clipboard, so it can be tested
/// without a real one.
pub trait ReadBackend {
    fn dispatch(&mut self);
    fn request_text(&mut self, kind: SelectionKind, token: ReadToken);
    fn take_completed(&mut self) -> Vec<CompletedRead>;
}

impl ReadBackend for Clipboard {
    fn dispatch(&mut self) {
        Self::dispatch(self);
    }

    fn request_text(&mut self, kind: SelectionKind, token: ReadToken) {
        Self::request_text(self, kind, token);
    }

    fn take_completed(&mut self) -> Vec<CompletedRead> {
        Self::take_completed(self)
    }
}

/// What an application read asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadRequest {
    /// The selection's text.
    Text,
    /// The formats the selection is offered in.
    MimeList,
    /// The bytes of one format of the selection.
    Mime(MimeType),
}

/// A [`ReadBackend`] that can also be asked for formats, which only the
/// application's reads do: a paste is always text.
pub trait MimeReadBackend: ReadBackend {
    fn request_mime_list(&mut self, kind: SelectionKind, token: ReadToken);
    fn request_mime(&mut self, kind: SelectionKind, mime: &MimeType, token: ReadToken);
}

impl MimeReadBackend for Clipboard {
    fn request_mime_list(&mut self, kind: SelectionKind, token: ReadToken) {
        Self::request_mime_list(self, kind, token);
    }

    fn request_mime(&mut self, kind: SelectionKind, mime: &MimeType, token: ReadToken) {
        Self::request_mime(self, kind, mime, token);
    }
}

/// Where a requester starts a clipboard read and later collects its answer.
///
/// Every request gets a token that no other request of the process shares, and
/// every request is answered exactly once, even when the clipboard cannot
/// serve it. A requester keeps its own record of the tokens it is waiting for
/// and takes only those from [`Self::take_reads_where`]; reads nobody takes
/// stay held.
pub trait ReadSource {
    /// Starts a read of `kind` and returns the token its answer will carry.
    ///
    /// The backend is dispatched first. A backend that can answer at once
    /// (arboard, or a Wayland selection this process owns) has answered by the
    /// time this returns, so the caller can collect it without waiting for a
    /// wake.
    fn request_text(&mut self, kind: SelectionKind) -> ReadToken;

    /// Removes and returns the held reads for which `wanted` is true, in the
    /// order they completed. Allocates nothing when no read is held.
    fn take_reads_where(
        &mut self,
        wanted: impl FnMut(&CompletedRead) -> bool,
    ) -> Vec<CompletedRead>;
}

/// A [`ReadSource`] that can start any read the application may ask for.
pub trait AppReadSource: ReadSource {
    /// Starts the read `request` of `kind`, with the guarantees of
    /// [`ReadSource::request_text`].
    fn request_read(&mut self, kind: SelectionKind, request: &ReadRequest) -> ReadToken;
}

/// Where the application's content writes go, and what they answer.
pub trait ContentWriter {
    /// Puts `content` on the selection `kind`.
    ///
    /// # Errors
    ///
    /// Whatever the clipboard refuses the write with; [`ClipboardError::Unavailable`]
    /// when there is no clipboard.
    fn write_content(
        &mut self,
        kind: SelectionKind,
        content: &ClipboardContent,
    ) -> Result<(), ClipboardError>;
}

/// Token allocation and the completed reads waiting for their requesters.
pub struct Reads {
    /// The next token to hand out. Only ever grows, so a token is never
    /// reused while its requester can still be waiting.
    next_token: u64,
    /// Reads that completed and have not been taken.
    completed: Vec<CompletedRead>,
}

impl Reads {
    pub(crate) const fn new() -> Self {
        Self {
            next_token: 0,
            completed: Vec::new(),
        }
    }

    /// Starts a read on `backend`, or answers it as unavailable when there is
    /// none (before the first window, after release), and returns its token.
    pub(crate) fn request(
        &mut self,
        backend: Option<&mut impl ReadBackend>,
        kind: SelectionKind,
    ) -> ReadToken {
        self.start(backend, kind, |backend, token| {
            backend.request_text(kind, token);
        })
    }

    /// Starts the application read `request` on `backend`, with the
    /// guarantees of [`Self::request`].
    pub(crate) fn request_read(
        &mut self,
        backend: Option<&mut impl MimeReadBackend>,
        kind: SelectionKind,
        request: &ReadRequest,
    ) -> ReadToken {
        self.start(backend, kind, |backend, token| match request {
            ReadRequest::Text => backend.request_text(kind, token),
            ReadRequest::MimeList => backend.request_mime_list(kind, token),
            ReadRequest::Mime(mime) => backend.request_mime(kind, mime, token),
        })
    }

    /// Allocates a token, lets `ask` start the read on `backend`, or answers
    /// it as unavailable when there is none (before the first window, after
    /// release).
    fn start<B: ReadBackend>(
        &mut self,
        backend: Option<&mut B>,
        kind: SelectionKind,
        ask: impl FnOnce(&mut B, ReadToken),
    ) -> ReadToken {
        let token = ReadToken(self.next_token);
        self.next_token = self.next_token.wrapping_add(1);
        if let Some(backend) = backend {
            backend.dispatch();
            ask(backend, token);
            // A backend that answered inside the request has queued its
            // answer and woken the loop, but the wake is only delivered on a
            // later turn. Taking the answer now lets the requester serve it
            // in this one.
            self.completed.extend(backend.take_completed());
        } else {
            self.completed.push(CompletedRead {
                token,
                kind,
                outcome: ReadOutcome::Failed(ClipboardError::Unavailable),
            });
        }
        token
    }

    /// Dispatches `backend`, then holds every read it has completed. Returns
    /// how many reads are held.
    pub(crate) fn pump(&mut self, backend: Option<&mut impl ReadBackend>) -> usize {
        if let Some(backend) = backend {
            backend.dispatch();
            self.completed.extend(backend.take_completed());
        }
        self.completed.len()
    }

    /// Forgets the held reads. The token counter keeps counting, so a token
    /// from before is never handed out again.
    pub(crate) fn discard_held(&mut self) {
        self.completed.clear();
    }

    pub(crate) fn take_where(
        &mut self,
        mut wanted: impl FnMut(&CompletedRead) -> bool,
    ) -> Vec<CompletedRead> {
        self.completed.extract_if(.., |read| wanted(read)).collect()
    }
}

/// Whether one selection can be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionAvailability {
    /// The selection can be written and read.
    Available,
    /// The selection does not exist here, or there is no clipboard to ask.
    Unavailable,
}

/// Which selections the clipboard can use, as of one moment.
///
/// A copyable answer the event loop reads from the [`ClipboardHost`] when it
/// builds a [`crate::WindowHandle`], so the application can ask without
/// reaching the host. What the platform has is not all there is to it: on a
/// Wayland guest PRIMARY depends on the compositor offering the protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionSupport {
    clipboard: SelectionAvailability,
    primary: SelectionAvailability,
    clipboard_mime: MimeSupport,
    primary_mime: MimeSupport,
}

impl SelectionSupport {
    /// What is supported when there is no clipboard (before the first window,
    /// after release): nothing.
    pub(crate) const NONE: Self = Self {
        clipboard: SelectionAvailability::Unavailable,
        primary: SelectionAvailability::Unavailable,
        clipboard_mime: MimeSupport::TextOnly,
        primary_mime: MimeSupport::TextOnly,
    };

    /// The support of a running clipboard, as `supports` answers it.
    pub(crate) fn probe(supports: impl Fn(SelectionKind) -> bool) -> Self {
        let availability = |kind| {
            if supports(kind) {
                SelectionAvailability::Available
            } else {
                SelectionAvailability::Unavailable
            }
        };
        Self {
            clipboard: availability(SelectionKind::Clipboard),
            primary: availability(SelectionKind::Primary),
            clipboard_mime: MimeSupport::TextOnly,
            primary_mime: MimeSupport::TextOnly,
        }
    }

    /// The same support, with how much content each selection can carry as
    /// `mime_support` answers it. [`Self::probe`] assumes plain text only.
    pub(crate) fn with_mime(self, mime_support: impl Fn(SelectionKind) -> MimeSupport) -> Self {
        Self {
            clipboard_mime: mime_support(SelectionKind::Clipboard),
            primary_mime: mime_support(SelectionKind::Primary),
            ..self
        }
    }

    /// How much content `kind` can carry. [`MimeSupport::TextOnly`] when there
    /// is no clipboard.
    pub(crate) const fn mime_support(self, kind: SelectionKind) -> MimeSupport {
        match kind {
            SelectionKind::Clipboard => self.clipboard_mime,
            SelectionKind::Primary => self.primary_mime,
        }
    }

    /// Whether `kind` can be used.
    pub(crate) const fn availability(self, kind: SelectionKind) -> SelectionAvailability {
        match kind {
            SelectionKind::Clipboard => self.clipboard,
            SelectionKind::Primary => self.primary,
        }
    }

    /// Whether `kind` can be used, as a predicate for the crate's own routing.
    pub(crate) const fn supports(self, kind: SelectionKind) -> bool {
        matches!(self.availability(kind), SelectionAvailability::Available)
    }
}

/// Where the clipboard is in its life.
enum HostState {
    /// No window has existed yet.
    NotStarted,
    /// Built and in use. Held in `ManuallyDrop` so that the only way to drop
    /// it is [`ClipboardHost::release`], which runs while the display is still
    /// connected. A host dropped any other way (an error, a panic unwinding
    /// out of `run_app`) leaks the clipboard instead of dropping it after the
    /// event loop has disconnected the display.
    Running(ManuallyDrop<Clipboard>),
    /// Dropped at loop exit; never started again.
    Released,
}

/// Owner of the process's clipboard, held by the event loop's handler.
pub struct ClipboardHost {
    state: HostState,
    reads: Reads,
}

impl ClipboardHost {
    pub(crate) const fn new() -> Self {
        Self {
            state: HostState::NotStarted,
            reads: Reads::new(),
        }
    }

    /// Builds the clipboard on the first call, from `window`'s display, and
    /// does nothing on later ones.
    ///
    /// Call it right after the first window is created and before it is
    /// mapped: some compositors send no selection to a data device that is
    /// bound later. The choice is logged once, with no payload.
    pub(crate) fn ensure_started(&mut self, window: &Window, proxy: &EventLoopProxy<UserEvent>) {
        if !matches!(self.state, HostState::NotStarted) {
            return;
        }
        let raw = window
            .display_handle()
            .map(|handle| handle.as_raw())
            .map_err(|error| debug!(%error, "window has no display handle"))
            .ok();
        let kind = raw.map_or(DisplayKind::Other, DisplayKind::of);
        let choice = choose_backend(
            kind,
            || {
                raw.map_or_else(
                    || Err(ClipboardError::Unavailable),
                    |raw| start_wayland_guest(raw, proxy_waker(proxy.clone())),
                )
            },
            || start_x11(proxy_waker(proxy.clone())),
            || start_windows(proxy_waker(proxy.clone())),
            || start_macos(proxy_waker(proxy.clone())),
        );
        let clipboard = match choice {
            BackendChoice::Guest(clipboard)
            | BackendChoice::X11(clipboard)
            | BackendChoice::Windows(clipboard)
            | BackendChoice::Macos(clipboard) => clipboard,
            BackendChoice::Arboard(_) => Clipboard::arboard(proxy_waker(proxy.clone())),
        };
        info!(backend = ?clipboard.backend(), "clipboard backend chosen");
        self.state = HostState::Running(ManuallyDrop::new(clipboard));
    }

    /// The backend in use, or `None` before the first window.
    pub(crate) fn backend(&self) -> Option<BackendKind> {
        match &self.state {
            HostState::Running(clipboard) => Some(clipboard.backend()),
            HostState::NotStarted | HostState::Released => None,
        }
    }

    /// Which selections the running clipboard can use, or
    /// [`SelectionSupport::NONE`] before the first window and after release.
    pub(crate) fn selection_support(&self) -> SelectionSupport {
        match &self.state {
            HostState::Running(clipboard) => {
                SelectionSupport::probe(|kind| clipboard.supports(kind))
                    .with_mime(|kind| clipboard.mime_support(kind))
            }
            HostState::NotStarted | HostState::Released => SelectionSupport::NONE,
        }
    }

    /// Runs the backend's main-thread pump. Never blocks.
    pub(crate) fn dispatch(&mut self) {
        if let HostState::Running(clipboard) = &mut self.state {
            clipboard.dispatch();
        }
    }

    /// Writes the copies egui asked for this frame, in order.
    ///
    /// The backend is dispatched first, so a Wayland guest has seen the latest
    /// input serial before it is asked to take the selection. Before the first
    /// window and after release there is no clipboard and the copies are
    /// dropped.
    pub(crate) fn write_copies(&mut self, copies: Vec<(SelectionKind, String)>) {
        if copies.is_empty() {
            return;
        }
        if let HostState::Running(clipboard) = &mut self.state {
            clipboard.dispatch();
            write_copies(&mut **clipboard, copies);
        } else {
            debug!("no clipboard is running, copies dropped");
        }
    }

    /// Writes the application's `content` to `kind`.
    ///
    /// The backend is dispatched first, for the reason [`Self::write_copies`]
    /// gives.
    pub(crate) fn set_content(
        &mut self,
        kind: SelectionKind,
        content: &ClipboardContent,
    ) -> Result<(), ClipboardError> {
        match &mut self.state {
            HostState::Running(clipboard) => {
                clipboard.dispatch();
                clipboard.set_content(kind, content)
            }
            HostState::NotStarted | HostState::Released => Err(ClipboardError::Unavailable),
        }
    }

    /// Dispatches, then moves every completed read into the held queue.
    /// Returns how many reads are held.
    pub(crate) fn pump(&mut self) -> usize {
        self.reads.pump(running(&mut self.state))
    }

    /// Drops the clipboard. Called from `exiting`, before any window and
    /// before winit drops the event loop and with it the display.
    pub(crate) fn release(&mut self) {
        if let HostState::Running(clipboard) =
            std::mem::replace(&mut self.state, HostState::Released)
        {
            drop(ManuallyDrop::into_inner(clipboard));
        }
        self.reads.discard_held();
    }
}

impl ReadSource for ClipboardHost {
    fn request_text(&mut self, kind: SelectionKind) -> ReadToken {
        self.reads.request(running(&mut self.state), kind)
    }

    fn take_reads_where(
        &mut self,
        wanted: impl FnMut(&CompletedRead) -> bool,
    ) -> Vec<CompletedRead> {
        self.reads.take_where(wanted)
    }
}

impl AppReadSource for ClipboardHost {
    fn request_read(&mut self, kind: SelectionKind, request: &ReadRequest) -> ReadToken {
        self.reads
            .request_read(running(&mut self.state), kind, request)
    }
}

impl ContentWriter for ClipboardHost {
    fn write_content(
        &mut self,
        kind: SelectionKind,
        content: &ClipboardContent,
    ) -> Result<(), ClipboardError> {
        self.set_content(kind, content)
    }
}

/// The running clipboard, if there is one.
fn running(state: &mut HostState) -> Option<&mut Clipboard> {
    match state {
        HostState::Running(clipboard) => Some(&mut **clipboard),
        HostState::NotStarted | HostState::Released => None,
    }
}

#[cfg(test)]
mod tests {
    use std::ptr::NonNull;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use raw_window_handle::{
        AndroidDisplayHandle, AppKitDisplayHandle, WaylandDisplayHandle, WindowsDisplayHandle,
        XcbDisplayHandle, XlibDisplayHandle,
    };

    use super::*;

    fn now_and_deadline() -> (Instant, Instant) {
        let now = Instant::now();
        (now, now + Duration::from_millis(250))
    }

    #[test]
    fn a_deadline_wins_for_every_backend() {
        let (now, deadline) = now_and_deadline();
        for backend in [
            BackendKind::WaylandGuest,
            BackendKind::X11,
            BackendKind::Windows,
            BackendKind::Macos,
            BackendKind::Arboard,
        ] {
            assert_eq!(
                idle_control_flow(backend, Some(deadline), now),
                ControlFlow::WaitUntil(deadline),
                "{backend:?}"
            );
        }
    }

    #[test]
    fn the_wayland_guest_never_idles_without_a_deadline() {
        let now = Instant::now();
        assert_eq!(
            idle_control_flow(BackendKind::WaylandGuest, None, now),
            ControlFlow::WaitUntil(now + FAR_WAKE)
        );
    }

    #[test]
    fn arboard_x11_windows_and_macos_idle_on_wait() {
        for backend in [
            BackendKind::Arboard,
            BackendKind::X11,
            BackendKind::Windows,
            BackendKind::Macos,
        ] {
            assert_eq!(
                idle_control_flow(backend, None, Instant::now()),
                ControlFlow::Wait,
                "{backend:?}"
            );
        }
    }

    #[test]
    fn display_kind_follows_the_raw_handle() {
        let wayland = RawDisplayHandle::Wayland(WaylandDisplayHandle::new(NonNull::dangling()));
        let xlib = RawDisplayHandle::Xlib(XlibDisplayHandle::new(None, 0));
        let xcb = RawDisplayHandle::Xcb(XcbDisplayHandle::new(None, 0));
        let appkit = RawDisplayHandle::AppKit(AppKitDisplayHandle::new());
        assert_eq!(DisplayKind::of(wayland), DisplayKind::Wayland);
        assert_eq!(DisplayKind::of(xlib), DisplayKind::X11);
        assert_eq!(DisplayKind::of(xcb), DisplayKind::X11);
        assert_eq!(DisplayKind::of(appkit), DisplayKind::Macos);
        assert_eq!(
            DisplayKind::of(RawDisplayHandle::Android(AndroidDisplayHandle::new())),
            DisplayKind::Other
        );
        assert_eq!(
            DisplayKind::of(RawDisplayHandle::Windows(WindowsDisplayHandle::new())),
            DisplayKind::Windows
        );
    }

    /// Counts how often each starter ran and what each answers.
    struct Starters {
        guest: AtomicUsize,
        x11: AtomicUsize,
        windows: AtomicUsize,
        macos: AtomicUsize,
    }

    impl Starters {
        const fn new() -> Self {
            Self {
                guest: AtomicUsize::new(0),
                x11: AtomicUsize::new(0),
                windows: AtomicUsize::new(0),
                macos: AtomicUsize::new(0),
            }
        }

        fn choose(
            &self,
            display: DisplayKind,
            guest: Result<u8, ClipboardError>,
            x11: Result<u8, ClipboardError>,
            windows: Result<u8, ClipboardError>,
            macos: Result<u8, ClipboardError>,
        ) -> BackendChoice<u8> {
            choose_backend(
                display,
                || {
                    self.guest.fetch_add(1, Ordering::SeqCst);
                    guest
                },
                || {
                    self.x11.fetch_add(1, Ordering::SeqCst);
                    x11
                },
                || {
                    self.windows.fetch_add(1, Ordering::SeqCst);
                    windows
                },
                || {
                    self.macos.fetch_add(1, Ordering::SeqCst);
                    macos
                },
            )
        }

        fn runs(&self) -> (usize, usize, usize, usize) {
            (
                self.guest.load(Ordering::SeqCst),
                self.x11.load(Ordering::SeqCst),
                self.windows.load(Ordering::SeqCst),
                self.macos.load(Ordering::SeqCst),
            )
        }
    }

    #[test]
    fn a_working_guest_is_chosen_on_wayland() {
        let starters = Starters::new();
        let choice = starters.choose(DisplayKind::Wayland, Ok(7), Ok(8), Ok(9), Ok(10));
        assert_eq!(choice, BackendChoice::Guest(7));
        assert_eq!(
            starters.runs(),
            (1, 0, 0, 0),
            "only the guest is tried, once"
        );
    }

    #[test]
    fn a_failed_guest_falls_back_to_arboard() {
        let starters = Starters::new();
        let choice = starters.choose(
            DisplayKind::Wayland,
            Err(ClipboardError::Unavailable),
            Ok(8),
            Ok(9),
            Ok(10),
        );
        assert_eq!(choice, BackendChoice::Arboard(ArboardReason::GuestFailed));
        assert_eq!(starters.runs(), (1, 0, 0, 0));
    }

    #[test]
    fn the_x11_backend_is_chosen_on_x11() {
        let starters = Starters::new();
        let choice = starters.choose(DisplayKind::X11, Ok(7), Ok(8), Ok(9), Ok(10));
        assert_eq!(choice, BackendChoice::X11(8));
        assert_eq!(
            starters.runs(),
            (0, 1, 0, 0),
            "only the X11 backend is tried, once"
        );
    }

    #[test]
    fn a_failed_x11_backend_falls_back_to_arboard() {
        let starters = Starters::new();
        let choice = starters.choose(
            DisplayKind::X11,
            Ok(7),
            Err(ClipboardError::Unavailable),
            Ok(9),
            Ok(10),
        );
        assert_eq!(choice, BackendChoice::Arboard(ArboardReason::X11Failed));
        assert_eq!(starters.runs(), (0, 1, 0, 0));
    }

    #[test]
    fn the_windows_backend_is_chosen_on_windows() {
        let starters = Starters::new();
        let choice = starters.choose(DisplayKind::Windows, Ok(7), Ok(8), Ok(9), Ok(10));
        assert_eq!(choice, BackendChoice::Windows(9));
        assert_eq!(
            starters.runs(),
            (0, 0, 1, 0),
            "only the Windows backend is tried, once"
        );
    }

    #[test]
    fn a_failed_windows_backend_falls_back_to_arboard() {
        let starters = Starters::new();
        let choice = starters.choose(
            DisplayKind::Windows,
            Ok(7),
            Ok(8),
            Err(ClipboardError::Unavailable),
            Ok(10),
        );
        assert_eq!(choice, BackendChoice::Arboard(ArboardReason::WindowsFailed));
        assert_eq!(starters.runs(), (0, 0, 1, 0));
    }

    #[test]
    fn the_macos_backend_is_chosen_on_appkit() {
        let starters = Starters::new();
        let choice = starters.choose(DisplayKind::Macos, Ok(7), Ok(8), Ok(9), Ok(10));
        assert_eq!(choice, BackendChoice::Macos(10));
        assert_eq!(
            starters.runs(),
            (0, 0, 0, 1),
            "only the macOS backend is tried, once"
        );
    }

    #[test]
    fn a_failed_macos_backend_falls_back_to_arboard() {
        let starters = Starters::new();
        let choice = starters.choose(
            DisplayKind::Macos,
            Ok(7),
            Ok(8),
            Ok(9),
            Err(ClipboardError::Unavailable),
        );
        assert_eq!(choice, BackendChoice::Arboard(ArboardReason::MacosFailed));
        assert_eq!(starters.runs(), (0, 0, 0, 1));
    }

    #[test]
    fn no_native_backend_is_tried_elsewhere() {
        let starters = Starters::new();
        let choice = starters.choose(DisplayKind::Other, Ok(7), Ok(8), Ok(9), Ok(10));
        assert_eq!(
            choice,
            BackendChoice::Arboard(ArboardReason::NoNativeBackend)
        );
        assert_eq!(starters.runs(), (0, 0, 0, 0));
    }

    #[test]
    fn the_waker_sends_once_per_call() {
        let sent = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&sent);
        let waker = waker_from_sender(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok::<(), ()>(())
        });
        waker();
        waker();
        assert_eq!(sent.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn the_waker_ignores_a_closed_event_loop() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&attempts);
        let waker = waker_from_sender(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Err::<(), &str>("the loop has exited")
        });
        // Neither call may panic or propagate; the wake is simply lost.
        waker();
        waker();
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_host_before_its_first_window_has_no_backend_and_does_nothing() {
        let mut host = ClipboardHost::new();
        assert_eq!(host.backend(), None);
        host.dispatch();
        assert_eq!(host.pump(), 0);
    }

    #[test]
    fn a_released_host_stays_released() {
        let mut host = ClipboardHost::new();
        host.release();
        assert_eq!(host.backend(), None);
        assert_eq!(host.pump(), 0);
        assert!(matches!(host.state, HostState::Released));
    }

    /// A sink that records what it was given; `fail` makes every write error
    /// and `primary` says whether PRIMARY exists.
    struct RecordingSink {
        primary: bool,
        result: Result<(), ClipboardError>,
        written: Vec<(SelectionKind, String)>,
    }

    impl RecordingSink {
        fn new(primary: bool, result: Result<(), ClipboardError>) -> Self {
            Self {
                primary,
                result,
                written: Vec::new(),
            }
        }
    }

    impl CopySink for RecordingSink {
        fn supports(&self, kind: SelectionKind) -> bool {
            kind == SelectionKind::Clipboard || self.primary
        }

        fn set_text(&mut self, kind: SelectionKind, text: String) -> Result<(), ClipboardError> {
            self.written.push((kind, text));
            self.result
        }
    }

    fn two_copies() -> Vec<(SelectionKind, String)> {
        vec![
            (SelectionKind::Clipboard, "c".to_owned()),
            (SelectionKind::Primary, "p".to_owned()),
        ]
    }

    #[test]
    fn copies_are_written_in_order_to_their_selections() {
        let mut sink = RecordingSink::new(true, Ok(()));
        write_copies(&mut sink, two_copies());
        assert_eq!(sink.written, two_copies());
    }

    #[test]
    fn primary_is_skipped_where_it_does_not_exist() {
        let mut sink = RecordingSink::new(false, Ok(()));
        write_copies(&mut sink, two_copies());
        assert_eq!(
            sink.written,
            [(SelectionKind::Clipboard, "c".to_owned())],
            "the CLIPBOARD write must still happen"
        );
    }

    #[test]
    fn a_failed_write_does_not_stop_the_ones_after_it() {
        let mut sink = RecordingSink::new(true, Err(ClipboardError::Unavailable));
        write_copies(&mut sink, two_copies());
        assert_eq!(sink.written.len(), 2);
    }

    #[test]
    fn a_host_with_no_clipboard_drops_copies_quietly() {
        let mut host = ClipboardHost::new();
        host.write_copies(two_copies());
        host.release();
        host.write_copies(two_copies());
        assert_eq!(host.backend(), None);
    }

    /// A backend that records its calls and completes the reads in `done`.
    #[derive(Default)]
    struct ScriptedBackend {
        calls: Vec<&'static str>,
        /// Answers each request as it is made.
        answer: Option<ReadOutcome>,
        done: Vec<CompletedRead>,
    }

    impl ReadBackend for ScriptedBackend {
        fn dispatch(&mut self) {
            self.calls.push("dispatch");
        }

        fn request_text(&mut self, kind: SelectionKind, token: ReadToken) {
            self.calls.push("request");
            if let Some(outcome) = self.answer.clone() {
                self.done.push(CompletedRead {
                    token,
                    kind,
                    outcome,
                });
            }
        }

        fn take_completed(&mut self) -> Vec<CompletedRead> {
            self.calls.push("take");
            std::mem::take(&mut self.done)
        }
    }

    impl MimeReadBackend for ScriptedBackend {
        fn request_mime_list(&mut self, kind: SelectionKind, token: ReadToken) {
            self.calls.push("request_mime_list");
            self.done.push(CompletedRead {
                token,
                kind,
                outcome: ReadOutcome::MimeList(Vec::new()),
            });
        }

        fn request_mime(&mut self, kind: SelectionKind, mime: &MimeType, token: ReadToken) {
            self.calls.push("request_mime");
            self.done.push(CompletedRead {
                token,
                kind,
                outcome: ReadOutcome::Bytes(mime.as_str().as_bytes().into()),
            });
        }
    }

    #[test]
    fn tokens_are_distinct_and_only_grow() {
        let mut reads = Reads::new();
        let mut backend = ScriptedBackend::default();
        let first = reads.request(Some(&mut backend), SelectionKind::Clipboard);
        let second = reads.request(Some(&mut backend), SelectionKind::Primary);
        let third = reads.request(None::<&mut ScriptedBackend>, SelectionKind::Clipboard);
        assert_eq!(
            [first, second, third],
            [ReadToken(0), ReadToken(1), ReadToken(2)]
        );
    }

    #[test]
    fn a_request_dispatches_before_it_asks_and_collects_after() {
        let mut reads = Reads::new();
        let mut backend = ScriptedBackend::default();
        reads.request(Some(&mut backend), SelectionKind::Clipboard);
        assert_eq!(backend.calls, ["dispatch", "request", "take"]);
    }

    #[test]
    fn an_answer_given_inside_the_request_is_held_at_once() {
        let mut reads = Reads::new();
        let mut backend = ScriptedBackend {
            answer: Some(ReadOutcome::Text("now".to_owned())),
            ..ScriptedBackend::default()
        };
        let token = reads.request(Some(&mut backend), SelectionKind::Clipboard);
        // No `pump`: the answer must already be held.
        let reads_out = reads.take_where(|read| read.token == token);
        assert_eq!(reads_out.len(), 1);
        assert_eq!(reads_out[0].outcome, ReadOutcome::Text("now".to_owned()));
        assert_eq!(reads.take_where(|_| true), Vec::new());
    }

    #[test]
    fn a_request_with_no_backend_is_answered_as_unavailable() {
        let mut reads = Reads::new();
        let token = reads.request(None::<&mut ScriptedBackend>, SelectionKind::Clipboard);
        let reads_out = reads.take_where(|_| true);
        assert_eq!(
            reads_out,
            [CompletedRead {
                token,
                kind: SelectionKind::Clipboard,
                outcome: ReadOutcome::Failed(ClipboardError::Unavailable),
            }]
        );
    }

    #[test]
    fn pump_holds_reads_the_backend_completed_later() {
        let mut reads = Reads::new();
        let mut backend = ScriptedBackend::default();
        let token = reads.request(Some(&mut backend), SelectionKind::Clipboard);
        assert_eq!(reads.pump(Some(&mut backend)), 0);
        backend.done.push(CompletedRead {
            token,
            kind: SelectionKind::Clipboard,
            outcome: ReadOutcome::Empty,
        });
        assert_eq!(reads.pump(Some(&mut backend)), 1);
        assert_eq!(reads.take_where(|_| true).len(), 1);
    }

    #[test]
    fn take_where_leaves_the_reads_it_was_not_asked_for() {
        let mut reads = Reads::new();
        let mut backend = ScriptedBackend {
            answer: Some(ReadOutcome::Empty),
            ..ScriptedBackend::default()
        };
        let first = reads.request(Some(&mut backend), SelectionKind::Clipboard);
        let second = reads.request(Some(&mut backend), SelectionKind::Clipboard);
        let reads_out = reads.take_where(|read| read.token == second);
        assert_eq!(reads_out.len(), 1);
        assert_eq!(reads_out[0].token, second);
        let rest = reads.take_where(|_| true);
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].token, first);
    }

    #[test]
    fn a_host_with_no_clipboard_answers_a_request_as_unavailable() {
        let mut host = ClipboardHost::new();
        let token = host.request_text(SelectionKind::Clipboard);
        let reads_out = host.take_reads_where(|read| read.token == token);
        assert_eq!(reads_out.len(), 1);
        assert_eq!(
            reads_out[0].outcome,
            ReadOutcome::Failed(ClipboardError::Unavailable)
        );
    }

    #[test]
    fn release_drops_held_reads_but_keeps_counting_tokens() {
        let mut host = ClipboardHost::new();
        let before = host.request_text(SelectionKind::Clipboard);
        host.release();
        assert_eq!(host.take_reads_where(|_| true), Vec::new());
        let after = host.request_text(SelectionKind::Clipboard);
        assert_ne!(before, after);
    }

    #[test]
    fn a_host_with_no_clipboard_supports_no_selection() {
        let mut host = ClipboardHost::new();
        let before_start = host.selection_support();
        assert_eq!(
            before_start.mime_support(SelectionKind::Clipboard),
            MimeSupport::TextOnly,
            "no clipboard carries nothing but text"
        );
        assert_eq!(before_start, SelectionSupport::NONE);
        assert!(!before_start.supports(SelectionKind::Clipboard));
        assert!(!before_start.supports(SelectionKind::Primary));

        host.release();
        assert_eq!(
            host.selection_support(),
            SelectionSupport::NONE,
            "a released host has no clipboard to ask"
        );
    }

    #[test]
    fn support_follows_what_the_clipboard_says_per_selection() {
        let with_primary = SelectionSupport::probe(|_| true);
        assert!(with_primary.supports(SelectionKind::Clipboard));
        assert!(with_primary.supports(SelectionKind::Primary));

        // A Wayland compositor without a primary-selection protocol, or macOS
        // and Windows: CLIPBOARD works and PRIMARY does not.
        let without_primary = SelectionSupport::probe(|kind| kind == SelectionKind::Clipboard);
        assert!(without_primary.supports(SelectionKind::Clipboard));
        assert!(!without_primary.supports(SelectionKind::Primary));

        let primary_only = SelectionSupport::probe(|kind| kind == SelectionKind::Primary);
        assert!(!primary_only.supports(SelectionKind::Clipboard));
        assert!(primary_only.supports(SelectionKind::Primary));
    }

    #[test]
    fn availability_names_the_answer_per_selection() {
        let without_primary = SelectionSupport::probe(|kind| kind == SelectionKind::Clipboard);
        assert_eq!(
            without_primary.availability(SelectionKind::Clipboard),
            SelectionAvailability::Available
        );
        assert_eq!(
            without_primary.availability(SelectionKind::Primary),
            SelectionAvailability::Unavailable
        );
        assert_eq!(
            SelectionSupport::NONE.availability(SelectionKind::Clipboard),
            SelectionAvailability::Unavailable
        );
    }

    fn png() -> MimeType {
        MimeType::new("image/png").unwrap_or_else(|error| panic!("valid MIME type: {error}"))
    }

    #[test]
    fn a_mime_list_request_and_a_mime_request_reach_the_backend_under_their_own_tokens() {
        let mut reads = Reads::new();
        let mut backend = ScriptedBackend::default();
        let png = png();
        let list = reads.request_read(
            Some(&mut backend),
            SelectionKind::Primary,
            &ReadRequest::MimeList,
        );
        let bytes = reads.request_read(
            Some(&mut backend),
            SelectionKind::Clipboard,
            &ReadRequest::Mime(png),
        );
        let text = reads.request_read(
            Some(&mut backend),
            SelectionKind::Clipboard,
            &ReadRequest::Text,
        );
        assert_eq!(
            [list, bytes, text],
            [ReadToken(0), ReadToken(1), ReadToken(2)]
        );
        assert_eq!(
            backend.calls,
            [
                "dispatch",
                "request_mime_list",
                "take", //
                "dispatch",
                "request_mime",
                "take", //
                "dispatch",
                "request",
                "take",
            ]
        );
        let held = reads.take_where(|_| true);
        assert_eq!(
            held.iter()
                .map(|read| (read.token, read.kind))
                .collect::<Vec<_>>(),
            [
                (list, SelectionKind::Primary),
                (bytes, SelectionKind::Clipboard)
            ]
        );
        assert_eq!(held[0].outcome, ReadOutcome::MimeList(Vec::new()));
        assert_eq!(
            held[1].outcome,
            ReadOutcome::Bytes(b"image/png".as_slice().into())
        );
    }

    #[test]
    fn a_mime_request_with_no_backend_is_answered_as_unavailable() {
        let mut reads = Reads::new();
        let token = reads.request_read(
            None::<&mut ScriptedBackend>,
            SelectionKind::Clipboard,
            &ReadRequest::MimeList,
        );
        assert_eq!(
            reads.take_where(|_| true),
            [CompletedRead {
                token,
                kind: SelectionKind::Clipboard,
                outcome: ReadOutcome::Failed(ClipboardError::Unavailable),
            }]
        );
    }

    #[test]
    fn a_content_write_with_no_clipboard_fails_as_unavailable() {
        let mut host = ClipboardHost::new();
        let content = ClipboardContent::from_text("x");
        assert_eq!(
            host.set_content(SelectionKind::Clipboard, &content),
            Err(ClipboardError::Unavailable)
        );
        host.release();
        assert_eq!(
            host.set_content(SelectionKind::Primary, &content),
            Err(ClipboardError::Unavailable)
        );
    }

    #[test]
    fn mime_support_is_reported_per_selection_and_is_text_only_without_a_clipboard() {
        let support = SelectionSupport::probe(|_| true).with_mime(|kind| match kind {
            SelectionKind::Clipboard => MimeSupport::AnyMime,
            SelectionKind::Primary => MimeSupport::TextOnly,
        });
        assert_eq!(
            support.mime_support(SelectionKind::Clipboard),
            MimeSupport::AnyMime
        );
        assert_eq!(
            support.mime_support(SelectionKind::Primary),
            MimeSupport::TextOnly
        );
        assert_eq!(
            SelectionSupport::NONE.mime_support(SelectionKind::Clipboard),
            MimeSupport::TextOnly
        );
    }
}
