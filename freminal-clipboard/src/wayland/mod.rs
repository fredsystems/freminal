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
//!
//! A paste made while no window of the application has focus uses the last
//! selection offer the guest knew of. Under the core protocol the compositor
//! sends a client a selection only while one of its surfaces has keyboard
//! focus, so an unfocused client has no newer offer to read: a copy made in
//! another application meanwhile becomes visible on the next focus.

mod confirm;
mod fallback;
mod offer;
mod seat;
mod source;
mod state;

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;

use wayland_backend::client::{Backend as ForeignBackend, WaylandError};
use wayland_client::globals::registry_queue_init;
use wayland_client::{Connection, EventQueue};

use crate::completion::CompletionQueue;
use crate::formats::fold_for_listing;
use crate::{
    Backend, Clipboard, ClipboardContent, ClipboardError, CompletedRead, MimeSupport, MimeType,
    ReadOutcome, ReadToken, SelectionKind, Waker,
};
use fallback::LazyFallback;
use offer::{CurrentOffer, PastePlan, TextEncoding};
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
    /// Finished reads, shared with the read threads that complete them.
    completed: Arc<CompletionQueue>,
    /// Writes the copies the guest cannot make without focus. Opened on the
    /// first one, never at startup.
    fallback: LazyFallback,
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
        let mut state = GuestState::new(&globals, &queue.handle(), connection.display())?;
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
            completed: Arc::new(CompletionQueue::new(waker)),
            fallback: LazyFallback::new(),
        })
    }

    pub const fn supports(&self, kind: SelectionKind) -> bool {
        match kind {
            SelectionKind::Clipboard => true,
            SelectionKind::Primary => self.state.has_primary_selection(),
        }
    }

    /// Takes ownership of the selection `kind` with `text` and sends the
    /// request to the compositor. The text is kept as the local copy of the
    /// seat the copy is made on, and served to whoever pastes it, until the
    /// selection is taken away.
    ///
    /// A compositor refuses a selection without a recent serial and keyboard
    /// focus, so without them the guest cannot make the copy (an OSC 52 write
    /// from a background job while no window is focused). That copy is made
    /// through arboard instead, which needs no focus where the compositor
    /// offers a data-control protocol (Hyprland, Sway, `KWin`). On GNOME, which
    /// has none, arboard goes through `XWayland`'s X11 clipboard or fails, and
    /// the failure is returned. The arboard clipboard is opened on the first
    /// such copy. Once arboard has written, another writer owns the selection,
    /// and the guest drops its own sources and local copies for `kind` on
    /// every seat at once.
    /// Any other guest error is returned without a fallback.
    ///
    /// # Errors
    ///
    /// [`ClipboardError::Unsupported`] for a selection the compositor lacks,
    /// [`ClipboardError::Unavailable`] when the connection or the fallback
    /// cannot be used, or [`ClipboardError::Backend`] when arboard fails.
    pub fn set_text(&mut self, kind: SelectionKind, text: String) -> Result<(), ClipboardError> {
        let content = ClipboardContent {
            entries: vec![(MimeType::text_plain(), Arc::from(text.into_bytes()))],
            aliases: Vec::new(),
        };
        self.copy(kind, &Arc::new(content))
    }

    /// Takes ownership of the selection `kind` with `content`, as
    /// [`WaylandBackend::set_text`] does with text.
    ///
    /// Every entry and alias of `content` is offered and served, and when it
    /// has a plain-text form the text spellings too. A copy that has to go
    /// through the fallback (no serial or focus) carries the plain-text form
    /// only: arboard cannot carry another format, so a mixed-content copy
    /// made that way keeps its text and drops the rest.
    ///
    /// # Errors
    ///
    /// As [`WaylandBackend::set_text`], and [`ClipboardError::NotRepresentable`]
    /// when the fallback is needed and the content has no plain-text form or
    /// that text is not valid UTF-8.
    pub fn set_content(
        &mut self,
        kind: SelectionKind,
        content: &ClipboardContent,
    ) -> Result<(), ClipboardError> {
        self.copy(kind, &Arc::new(content.clone()))
    }

    fn copy(
        &mut self,
        kind: SelectionKind,
        content: &Arc<ClipboardContent>,
    ) -> Result<(), ClipboardError> {
        if !self.supports(kind) {
            return Err(ClipboardError::Unsupported);
        }
        // Events already queued (a focus change, an input serial) are applied
        // first, so the copy is made with the current focus and serial.
        if let Err(error) = self.queue.dispatch_pending(&mut self.state) {
            tracing::warn!(%error, "guest clipboard dispatch failed before a copy");
        }
        self.state
            .copy_content_or(kind, content, &self.queue.handle(), |text| {
                self.fallback.set_text(kind, text)
            })?;
        // A broken connection means nothing will be delivered, so the copy
        // has failed and the backend is unavailable.
        self.flush().map_err(|error| {
            tracing::warn!(%error, "guest clipboard flush failed after a copy");
            ClipboardError::Unavailable
        })
    }

    /// Starts a read of the selection `kind`; the answer arrives through
    /// [`WaylandBackend::take_completed`].
    ///
    /// The read goes to one seat: the focused one, else the lowest-numbered
    /// seat with a copy or an offer. A selection that seat owns is answered
    /// from its local copy, and an empty or unreadable one at once; both go
    /// through the same queue as a read from another client, which is done on
    /// a short-lived thread so the main thread never waits for the
    /// selection's owner. Another seat's copy or offer never answers it.
    pub fn request_text(&self, kind: SelectionKind, token: ReadToken) {
        if !self.supports(kind) {
            self.complete(kind, token, ReadOutcome::Unsupported);
            return;
        }
        let own = self.state.own_text(kind);
        // Both lookups resolve the same reading seat. With a local copy the
        // offer is not looked at: the copy answers.
        let offer = if own.is_some() {
            None
        } else {
            self.state.current_offer(kind)
        };
        let mime_types = offer.as_ref().map(CurrentOffer::mime_types);
        match offer::plan_paste(own, mime_types.as_deref()) {
            PastePlan::Local(text) => {
                self.complete(kind, token, ReadOutcome::Text(String::from(&*text)));
            }
            PastePlan::Nothing => self.complete(kind, token, ReadOutcome::Empty),
            PastePlan::Receive(mime) => match offer {
                Some(offer) => self.receive(kind, token, &offer, &mime),
                // A type was chosen from an offer's list, so there is one.
                None => self.complete(kind, token, ReadOutcome::Empty),
            },
        }
    }

    /// Starts a read of the formats the selection `kind` is offered in; the
    /// answer is a [`ReadOutcome::MimeList`] through
    /// [`WaylandBackend::take_completed`], completed at once with no pipe.
    ///
    /// It lists our own copy's formats when we own the selection, else the
    /// current offer's. Every spelling of plain text is listed as
    /// `text/plain` and a name that is not a valid MIME type is skipped.
    pub fn request_mime_list(&self, kind: SelectionKind, token: ReadToken) {
        if !self.supports(kind) {
            self.complete(kind, token, ReadOutcome::Unsupported);
            return;
        }
        let listed = self.formats(kind);
        tracing::debug!(
            ?kind,
            types = listed.len(),
            "guest clipboard listed formats"
        );
        self.complete(kind, token, ReadOutcome::MimeList(listed));
    }

    /// Starts a read of one format of the selection `kind`; the answer is a
    /// [`ReadOutcome::Bytes`], [`ReadOutcome::Empty`] when the selection has
    /// nothing in that format, or a failure, through
    /// [`WaylandBackend::take_completed`].
    ///
    /// Our own copy answers from memory. A foreign offer is read on a thread
    /// under the same limits as a text read, except that data over the size
    /// cap fails with [`ClipboardError::TooLarge`] instead of delivering a
    /// prefix. A spelling of plain text takes the first spelling the offer
    /// carries from [`crate::TEXT_PLAIN_READ_ORDER`] and is delivered as
    /// UTF-8; any other name must be offered under exactly that name.
    pub fn request_mime(&self, kind: SelectionKind, mime: &MimeType, token: ReadToken) {
        if !self.supports(kind) {
            self.complete(kind, token, ReadOutcome::Unsupported);
            return;
        }
        if let Some(content) = self.state.own_content(kind) {
            let bytes = if mime.is_text_plain_spelling() {
                content.text_plain()
            } else {
                content.bytes_for(mime)
            };
            let outcome = bytes.map_or(ReadOutcome::Empty, |bytes| {
                ReadOutcome::Bytes(Arc::clone(bytes))
            });
            self.complete(kind, token, outcome);
            return;
        }
        let Some(offer) = self.state.current_offer(kind) else {
            self.complete(kind, token, ReadOutcome::Empty);
            return;
        };
        let Some(plan) = offer::plan_mime_read(mime, &offer.mime_types()) else {
            self.complete(kind, token, ReadOutcome::Empty);
            return;
        };
        let Some(reader) = self.open_read(kind, token, &offer, &plan.name) else {
            return;
        };
        if let Err(error) = offer::spawn_read_mime(
            reader,
            kind,
            token,
            plan.format,
            Arc::clone(&self.completed),
        ) {
            self.complete(kind, token, ReadOutcome::Failed(error));
        }
    }

    /// How much of a selection's content this backend carries: every format.
    pub const MIME_SUPPORT: MimeSupport = MimeSupport::AnyMime;

    /// The folded formats of our own copy of `kind`, else of the current
    /// offer; empty when there is neither.
    fn formats(&self, kind: SelectionKind) -> Vec<MimeType> {
        if let Some(content) = self.state.own_content(kind) {
            return fold_for_listing(content.offered_types().iter().map(MimeType::as_str));
        }
        self.state
            .current_offer(kind)
            .map_or_else(Vec::new, |offer| {
                let names = offer.mime_types();
                fold_for_listing(names.iter().map(String::as_str))
            })
    }

    /// Asks the owner of `offer` for `mime`, flushes the request, and returns
    /// the read end of the pipe the owner will write to. On a failure the
    /// request is completed with it and `None` is returned.
    fn open_read(
        &self,
        kind: SelectionKind,
        token: ReadToken,
        offer: &CurrentOffer,
        mime: &str,
    ) -> Option<std::io::PipeReader> {
        let reader = match offer::begin_receive(offer, mime) {
            Ok(reader) => reader,
            Err(error) => {
                self.complete(kind, token, ReadOutcome::Failed(error));
                return None;
            }
        };
        // The request must reach the compositor before anything waits on the
        // pipe, or the owner is never asked to write.
        if let Err(error) = self.flush() {
            tracing::warn!(%error, ?kind, "guest clipboard flush failed after a paste request");
            self.complete(
                kind,
                token,
                ReadOutcome::Failed(ClipboardError::Unavailable),
            );
            return None;
        }
        // The format name is chosen by a program and is not logged.
        tracing::debug!(?kind, "guest clipboard asked for the selection");
        Some(reader)
    }

    /// Asks the owner of `offer` for `mime` and reads the answer on a thread.
    fn receive(&self, kind: SelectionKind, token: ReadToken, offer: &CurrentOffer, mime: &str) {
        let Some(reader) = self.open_read(kind, token, offer, mime) else {
            return;
        };
        if let Err(error) = offer::spawn_read(
            reader,
            kind,
            token,
            TextEncoding::for_mime(mime),
            Arc::clone(&self.completed),
        ) {
            self.complete(kind, token, ReadOutcome::Failed(error));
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

    pub fn take_completed(&self) -> Vec<CompletedRead> {
        self.completed.take()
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

impl Drop for WaylandBackend {
    /// Releases the guest's own protocol objects and flushes, while the queue
    /// and the connection they were created on still exist: fields drop only
    /// after this body, so the order the fields are declared in is kept.
    fn drop(&mut self) {
        self.state.shutdown();
        if let Err(error) = self.flush() {
            tracing::debug!(%error, "guest clipboard flush failed while shutting down");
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
        let (shared_waker, backend_waker) = crate::share_waker(waker);
        Ok(Self::from_backend(
            Backend::Wayland(Box::new(WaylandBackend::attach(foreign, backend_waker)?)),
            shared_waker,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wayland_backend_carries_any_mime_type() {
        assert_eq!(WaylandBackend::MIME_SUPPORT, MimeSupport::AnyMime);
    }
}
