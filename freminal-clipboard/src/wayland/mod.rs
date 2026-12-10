//! The Wayland guest clipboard.
//!
//! Wayland binds clipboard rights to the connection that holds keyboard
//! focus, and in the application that is the windowing library's connection.
//! The guest therefore attaches to that same `wl_display` as a second
//! consumer: it creates its own event queue, binds its own seat, keyboard and
//! pointer objects (for focus and input serials) and its own data devices, and
//! leaves every other object of the connection alone.
//!
//! The queue is dispatched from the application's main thread through
//! [`Clipboard::dispatch`], which never blocks. Socket reads stay with the
//! windowing library: libwayland hands each event to the queue its object
//! belongs to, so the guest only drains what is already queued.

mod seat;
mod source;
mod state;

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;

use wayland_backend::client::{Backend as ForeignBackend, WaylandError};
use wayland_client::globals::registry_queue_init;
use wayland_client::{Connection, EventQueue};

use crate::{
    Backend, Clipboard, ClipboardError, CompletedRead, ReadOutcome, ReadToken, SelectionKind, Waker,
};
use state::GuestState;

/// The guest clipboard's connection, queue and protocol state.
///
/// Dropping it destroys the guest's own proxies and queue. It does not
/// disconnect the display: the display belongs to whoever created it.
pub struct WaylandBackend {
    // Field order is drop order: the protocol objects in `state` go before
    // the queue they were created on, and both before the connection handle.
    state: GuestState,
    queue: EventQueue<GuestState>,
    connection: Connection,
    waker: Waker,
    completed: Vec<CompletedRead>,
}

impl WaylandBackend {
    /// Attaches to the connection behind `foreign`, binds the globals and
    /// waits for the seats' capabilities to arrive.
    fn attach(foreign: ForeignBackend, waker: Waker) -> Result<Self, ClipboardError> {
        let connection = Connection::from_backend(foreign);
        let (globals, mut queue) =
            registry_queue_init::<GuestState>(&connection).map_err(|error| {
                tracing::warn!(%error, "guest clipboard could not read the registry");
                ClipboardError::Unavailable
            })?;
        let mut state = GuestState::new(&globals, &queue.handle())?;
        // Seat capabilities arrive in answer to the binds above, and the
        // devices are created when they do. One blocking round trip on the
        // guest's own queue makes them known before the first copy. Anything
        // it reads for the windowing library's queue is left queued there.
        queue.roundtrip(&mut state).map_err(|error| {
            tracing::warn!(%error, "guest clipboard setup round trip failed");
            ClipboardError::Unavailable
        })?;
        Ok(Self {
            state,
            queue,
            connection,
            waker,
            completed: Vec::new(),
        })
    }

    pub const fn supports(&self, kind: SelectionKind) -> bool {
        match kind {
            SelectionKind::Clipboard => true,
            SelectionKind::Primary => self.state.has_primary_selection(),
        }
    }

    /// Takes ownership of the selection `kind` with `text` and sends the
    /// request to the compositor. The text is kept as the local copy, and
    /// served to whoever pastes it, until the selection is taken away.
    ///
    /// A compositor refuses a selection without a recent serial and keyboard
    /// focus, so without them this fails with [`ClipboardError::NoSerial`]
    /// before anything is sent.
    pub fn set_text(&mut self, kind: SelectionKind, text: String) -> Result<(), ClipboardError> {
        if !self.supports(kind) {
            return Err(ClipboardError::Unsupported);
        }
        self.state
            .copy_text(kind, Arc::from(text), &self.queue.handle())?;
        // A broken connection means nothing will be delivered, so the copy
        // has failed and the backend is unavailable.
        self.flush().map_err(|error| {
            tracing::warn!(%error, "guest clipboard flush failed after a copy");
            ClipboardError::Unavailable
        })
    }

    pub fn request_text(&mut self, kind: SelectionKind, token: ReadToken) {
        // TODO(160.5): read our own copy, or the current offer, for `kind`.
        self.completed.push(CompletedRead {
            token,
            kind,
            outcome: ReadOutcome::Unsupported,
        });
        (self.waker)();
    }

    pub fn take_completed(&mut self) -> Vec<CompletedRead> {
        std::mem::take(&mut self.completed)
    }

    /// Dispatches the events already queued for the guest, then flushes its
    /// requests. Never blocks and never reads the socket.
    pub fn dispatch(&mut self) {
        if let Err(error) = self.queue.dispatch_pending(&mut self.state) {
            tracing::warn!(%error, "guest clipboard dispatch failed");
        }
        if let Err(error) = self.flush() {
            tracing::warn!(%error, "guest clipboard flush failed");
        }
    }

    /// Flushes the guest's requests to the compositor. A full socket is not a
    /// failure: the requests stay buffered and the windowing library flushes
    /// the connection again on its next pass.
    fn flush(&self) -> Result<(), WaylandError> {
        match self.connection.flush() {
            Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {
                tracing::debug!("guest clipboard flush would block");
                Ok(())
            }
            result => result,
        }
    }
}

impl Clipboard {
    /// Builds the Wayland guest clipboard on an existing connection.
    ///
    /// The clipboard shares the connection that holds keyboard focus, so it
    /// can make selections the compositor accepts. It creates its own event
    /// queue and objects and does one blocking round trip on that queue
    /// before returning. Create it as soon as the first window exists: some
    /// compositors send no selection to a data device created later.
    ///
    /// Dropping the clipboard destroys its own queue and objects only. It
    /// does not disconnect the display.
    ///
    /// # Errors
    ///
    /// [`ClipboardError::Unavailable`] when the compositor offers no data
    /// device manager, or the registry or the setup round trip fails. Callers
    /// are expected to fall back to [`Clipboard::arboard`].
    ///
    /// # Safety
    ///
    /// `display` must point to a live `wl_display`, and that display must
    /// outlive the returned `Clipboard`: the clipboard keeps using it until it
    /// is dropped, and drop must happen before the display is disconnected.
    pub unsafe fn wayland_guest(
        display: NonNull<c_void>,
        waker: Waker,
    ) -> Result<Self, ClipboardError> {
        // SAFETY: `display` is a live `wl_display` that outlives the returned
        // clipboard, which is the contract of this function. The backend
        // created here is owned by the clipboard and dropped with it.
        let foreign = unsafe { ForeignBackend::from_foreign_display(display.as_ptr().cast()) };
        Ok(Self {
            backend: Backend::Wayland(Box::new(WaylandBackend::attach(foreign, waker)?)),
        })
    }
}
