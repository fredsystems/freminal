//! The X11 clipboard backend.
//!
//! The backend is its own selection owner on its own connection, so it
//! carries any MIME type and does not depend on arboard's server thread.
//!
//! One thread, the owner (see [`owner`]), holds what this process has copied
//! and answers other clients' requests for it, in one piece or as an `INCR`
//! series. Writes go to it over a channel and a `ClientMessage` wakes it. Every
//! read runs on its own short-lived thread with its own connection (see
//! [`reader`]), so the main thread never waits for a selection owner. A read
//! of a selection this process owns is answered from memory.
//!
//! [`Clipboard::dispatch`] has nothing to do here: both kinds of thread own
//! their connections outright and nothing is queued for the main thread.

mod atom_budget;
mod conn;
mod handoff;
mod incr;
mod own;
mod owner;
mod reader;
mod serve;
mod targets;
mod wait;

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::thread::JoinHandle;
use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{Atom, ClientMessageEvent, ConnectionExt as _, EventMask, Window};
use x11rb::rust_connection::RustConnection;

use crate::completion::CompletionQueue;
use crate::formats::fold_for_listing;
use crate::thread_slots::ThreadSlots;
use crate::write_gate::WriteGate;
use crate::{
    Backend, BackendFailure, Clipboard, ClipboardContent, ClipboardError, CompletedRead,
    MimeSupport, MimeType, ReadOutcome, ReadToken, SelectionKind, Waker,
};
use conn::{Failure, HiddenWindow, open_hidden_window};
use handoff::HANDOFF_TIMEOUT;
use own::OwnState;
use owner::{Command, Owner, OwnerAtoms};
use reader::ReadWhat;

/// How long a copy waits for the owner thread to take the selection. It is
/// longer than the owner's own wait for the server ([`ACQUIRE_TIMEOUT`]), so
/// the owner's answer, not this timeout, is what normally ends the wait; this
/// one only covers an owner thread that is stuck or gone, so a stuck X server
/// can never hang the caller.
const SET_REPLY_TIMEOUT: Duration = Duration::from_secs(3);

/// How long dropping the backend waits for the owner thread to end, beyond the
/// [`HANDOFF_TIMEOUT`] the thread may spend handing the clipboard to a
/// clipboard manager first. The thread is told to stop and wakes at once; a
/// thread that does not end in time is left to finish on its own, because it
/// holds nothing the caller needs.
const JOIN_TIMEOUT: Duration = Duration::from_secs(1);

/// The most read threads alive at once. A read thread is bounded by the total
/// read timeout, so this caps the connections and threads a flood of pastes
/// can open. A read over it fails at once with [`ClipboardError::TimedOut`],
/// the answer a stranded read gets from the arboard backend.
pub const MAX_READ_THREADS: usize = 4;

/// The commands that may wait for the owner thread at once.
const COMMAND_QUEUE: usize = 8;

/// Sends on drop, so the backend knows the owner thread has ended however it
/// ended, a panic included.
struct DoneSignal(SyncSender<()>);

impl Drop for DoneSignal {
    fn drop(&mut self) {
        if self.0.try_send(()).is_err() {
            tracing::debug!("X11 clipboard owner thread ended with nobody waiting for it");
        }
    }
}

/// The X11 clipboard.
pub struct X11Backend {
    commands: SyncSender<Command>,
    /// A connection used only to send the owner thread its wake-up message.
    /// The owner reads its own connection, so nothing here can race it.
    wake_conn: RustConnection,
    window: Window,
    wake_atom: Atom,
    own: Arc<OwnState>,
    completed: Arc<CompletionQueue>,
    readers: ThreadSlots,
    owner: Option<JoinHandle<()>>,
    done: Receiver<()>,
}

impl X11Backend {
    /// How much of a selection's content this backend carries: every format.
    pub const MIME_SUPPORT: MimeSupport = MimeSupport::AnyMime;

    /// Connects to `$DISPLAY`, starts the owner thread, and returns.
    fn connect(waker: Waker) -> Result<Self, ClipboardError> {
        let unavailable = |failure: Failure| {
            tracing::warn!(%failure, "X11 clipboard could not start");
            ClipboardError::Unavailable
        };
        let HiddenWindow { conn, window } =
            open_hidden_window(EventMask::PROPERTY_CHANGE).map_err(unavailable)?;
        let atoms = OwnerAtoms::intern(&conn).map_err(unavailable)?;
        let (wake_conn, _) =
            RustConnection::connect(None).map_err(|error| unavailable(Failure::from(error)))?;
        let own = Arc::new(OwnState::default());
        let (commands, command_rx) = mpsc::sync_channel(COMMAND_QUEUE);
        let (done_tx, done) = mpsc::sync_channel(1);
        let owner_state = Owner::new(conn, window, atoms, command_rx, Arc::clone(&own));
        let owner = std::thread::Builder::new()
            .name("freminal-clip-x11".to_owned())
            .spawn(move || {
                let _done = DoneSignal(done_tx);
                owner_state.run();
            })
            .map_err(|error| {
                tracing::warn!(%error, "X11 clipboard could not start its owner thread");
                ClipboardError::Unavailable
            })?;
        Ok(Self {
            commands,
            wake_conn,
            window,
            wake_atom: atoms.wake,
            own,
            completed: Arc::new(CompletionQueue::new(waker)),
            readers: ThreadSlots::new(MAX_READ_THREADS),
            owner: Some(owner),
            done,
        })
    }

    /// Both selections exist on X11.
    pub const fn supports(_kind: SelectionKind) -> bool {
        true
    }

    /// Takes ownership of the selection `kind` with `text`.
    ///
    /// # Errors
    ///
    /// As [`X11Backend::set_content`].
    pub fn set_text(&self, kind: SelectionKind, text: &str) -> Result<(), ClipboardError> {
        self.set_content(kind, &ClipboardContent::from_text(text))
    }

    /// Takes ownership of the selection `kind` with `content`: every entry and
    /// alias is offered, and when the content has a plain-text form the text
    /// spellings too.
    ///
    /// The owner thread takes the selection with a server timestamp and checks
    /// it is ours; this waits for its answer for at most [`SET_REPLY_TIMEOUT`].
    ///
    /// # Errors
    ///
    /// [`ClipboardError::Unavailable`] when the owner thread has ended,
    /// [`ClipboardError::Backend`] when the server did not answer in time, the
    /// request failed, or another client holds the selection afterwards.
    pub fn set_content(
        &self,
        kind: SelectionKind,
        content: &ClipboardContent,
    ) -> Result<(), ClipboardError> {
        let (reply, answer) = mpsc::sync_channel(1);
        let gate = Arc::new(WriteGate::new());
        self.commands
            .try_send(Command::Set {
                kind,
                content: Arc::new(content.clone()),
                gate: Arc::clone(&gate),
                reply,
            })
            .map_err(|error| match error {
                TrySendError::Full(_) => ClipboardError::Backend(BackendFailure::Other),
                TrySendError::Disconnected(_) => ClipboardError::Unavailable,
            })?;
        self.wake().map_err(|failure| {
            tracing::warn!(%failure, ?kind, "X11 clipboard could not wake its owner thread");
            ClipboardError::Backend(BackendFailure::Other)
        })?;
        match answer.recv_timeout(SET_REPLY_TIMEOUT) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => {
                // A copy the owner thread has not started never will; one it
                // has started cannot be taken back.
                let cancel = gate.cancel();
                tracing::warn!(
                    ?kind,
                    ?cancel,
                    "X11 clipboard copy got no answer from the X server"
                );
                Err(ClipboardError::Backend(BackendFailure::Other))
            }
            Err(RecvTimeoutError::Disconnected) => Err(ClipboardError::Unavailable),
        }
    }

    /// Sends the owner thread's window a message, which wakes its wait.
    fn wake(&self) -> Result<(), Failure> {
        let message = ClientMessageEvent::new(32, self.window, self.wake_atom, [0_u32; 5]);
        self.wake_conn
            .send_event(false, self.window, EventMask::NO_EVENT, message)?;
        self.wake_conn.flush()?;
        Ok(())
    }

    /// Starts a read of `kind` as text. A selection this process owns is
    /// answered at once; any other on a read thread.
    pub fn request_text(&self, kind: SelectionKind, token: ReadToken) {
        if let Some(content) = self.own.get(kind) {
            self.complete(kind, token, own_text_outcome(&content));
            return;
        }
        self.spawn_read(kind, token, ReadWhat::Text);
    }

    /// Starts a read of the formats `kind` is offered in; the answer is a
    /// [`ReadOutcome::MimeList`].
    pub fn request_mime_list(&self, kind: SelectionKind, token: ReadToken) {
        if let Some(content) = self.own.get(kind) {
            let listed = fold_for_listing(content.offered_types().iter().map(MimeType::as_str));
            self.complete(kind, token, ReadOutcome::MimeList(listed));
            return;
        }
        self.spawn_read(kind, token, ReadWhat::List);
    }

    /// Starts a read of one format of `kind`; the answer is a
    /// [`ReadOutcome::Bytes`], [`ReadOutcome::Empty`] when the selection has
    /// nothing in that format, or a failure. Data over the read cap fails with
    /// [`ClipboardError::TooLarge`].
    pub fn request_mime(&self, kind: SelectionKind, mime: &MimeType, token: ReadToken) {
        if let Some(content) = self.own.get(kind) {
            self.complete(kind, token, own_mime_outcome(&content, mime));
            return;
        }
        self.spawn_read(kind, token, ReadWhat::Mime(mime.clone()));
    }

    /// Runs a read on a thread under the thread cap.
    fn spawn_read(&self, kind: SelectionKind, token: ReadToken, what: ReadWhat) {
        let Some(slot) = self.readers.acquire() else {
            tracing::debug!(
                ?kind,
                threads = self.readers.active(),
                "too many X11 clipboard reads are waiting on a selection owner; refusing a new one"
            );
            self.complete(kind, token, ReadOutcome::Failed(ClipboardError::TimedOut));
            return;
        };
        let queue = Arc::clone(&self.completed);
        let spawned = std::thread::Builder::new()
            .name("freminal-clip-x11-read".to_owned())
            .spawn(move || {
                // Held until the thread ends, however it ends.
                let _slot = slot;
                let outcome = reader::run(kind, &what);
                queue.push(CompletedRead {
                    token,
                    kind,
                    outcome,
                });
            });
        if let Err(error) = spawned {
            tracing::warn!(%error, ?kind, "X11 clipboard could not start a read thread");
            self.complete(
                kind,
                token,
                ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Other)),
            );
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

    /// Drains the reads that have completed since the last call.
    pub fn take_completed(&self) -> Vec<CompletedRead> {
        self.completed.take()
    }
}

impl Drop for X11Backend {
    /// Tells the owner thread to stop and waits a bounded time for it: the
    /// handoff to a clipboard manager, then [`JOIN_TIMEOUT`]. What the process
    /// still owned is released with the connection.
    fn drop(&mut self) {
        if self.commands.try_send(Command::Shutdown).is_err() {
            tracing::debug!("X11 clipboard owner thread was already gone when stopped");
        }
        if let Err(failure) = self.wake() {
            tracing::debug!(%failure, "X11 clipboard could not wake its owner thread to stop it");
        }
        if let Some(owner) = self.owner.take() {
            if self
                .done
                .recv_timeout(HANDOFF_TIMEOUT + JOIN_TIMEOUT)
                .is_ok()
            {
                drop(owner.join());
            } else {
                tracing::warn!("X11 clipboard owner thread did not stop in time; leaving it");
            }
        }
    }
}

/// The answer to a text read of a selection this process owns: the plain-text
/// form, as the arboard backend answered for its own copy.
fn own_text_outcome(content: &ClipboardContent) -> ReadOutcome {
    content.text_plain().map_or(ReadOutcome::Empty, |bytes| {
        std::str::from_utf8(bytes).map_or(
            ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::ConversionFailure)),
            |text| ReadOutcome::Text(text.to_owned()),
        )
    })
}

/// The answer to a read of `mime` of a selection this process owns.
fn own_mime_outcome(content: &ClipboardContent, mime: &MimeType) -> ReadOutcome {
    let bytes = if mime.is_text_plain_spelling() {
        content.text_plain()
    } else {
        content.bytes_for(mime)
    };
    bytes.map_or(ReadOutcome::Empty, |bytes| {
        ReadOutcome::Bytes(Arc::clone(bytes))
    })
}

impl Clipboard {
    /// Builds the X11 clipboard on the display named by `$DISPLAY`.
    ///
    /// The clipboard is its own selection owner on its own connections and
    /// carries any MIME type, on both the clipboard and PRIMARY. It does not
    /// need the windowing library's connection.
    ///
    /// # Errors
    ///
    /// [`ClipboardError::Unavailable`] when the display cannot be reached or
    /// the backend cannot start. Callers are expected to fall back to
    /// [`Clipboard::arboard`].
    pub fn x11(waker: Waker) -> Result<Self, ClipboardError> {
        let (shared_waker, backend_waker) = crate::share_waker(waker);
        Ok(Self::from_backend(
            Backend::X11(Box::new(X11Backend::connect(backend_waker)?)),
            shared_waker,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::owner::ACQUIRE_TIMEOUT;
    use super::*;

    fn mime(name: &str) -> MimeType {
        MimeType::new(name).expect("valid mime type")
    }

    fn content(entries: &[(&str, &[u8])], aliases: &[(&str, &str)]) -> ClipboardContent {
        ClipboardContent {
            entries: entries
                .iter()
                .map(|(name, data)| (mime(name), Arc::from(*data)))
                .collect(),
            aliases: aliases
                .iter()
                .map(|(alias, target)| (mime(alias), mime(target)))
                .collect(),
        }
    }

    #[test]
    fn the_x11_backend_carries_any_mime_type() {
        assert_eq!(X11Backend::MIME_SUPPORT, MimeSupport::AnyMime);
    }

    #[test]
    fn the_set_wait_outlasts_the_owners_own_wait() {
        assert!(SET_REPLY_TIMEOUT > ACQUIRE_TIMEOUT);
    }

    #[test]
    fn our_own_text_is_answered_from_memory() {
        let held = content(&[("text/plain", b"hello")], &[]);
        assert_eq!(
            own_text_outcome(&held),
            ReadOutcome::Text("hello".to_owned())
        );
    }

    #[test]
    fn our_own_copy_without_text_is_empty_for_a_text_read() {
        let held = content(&[("image/png", b"png")], &[]);
        assert_eq!(own_text_outcome(&held), ReadOutcome::Empty);
    }

    #[test]
    fn our_own_non_utf8_text_is_a_conversion_failure() {
        let held = content(&[("text/plain", &[0xff, 0xfe])], &[]);
        assert_eq!(
            own_text_outcome(&held),
            ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::ConversionFailure))
        );
    }

    #[test]
    fn our_own_formats_are_answered_by_name_or_alias() {
        let held = content(
            &[("image/png", b"png"), ("text/plain", b"hi")],
            &[("image/x-png", "image/png")],
        );
        assert_eq!(
            own_mime_outcome(&held, &mime("image/png")),
            ReadOutcome::Bytes(Arc::from(&b"png"[..]))
        );
        assert_eq!(
            own_mime_outcome(&held, &mime("image/x-png")),
            ReadOutcome::Bytes(Arc::from(&b"png"[..]))
        );
        assert_eq!(
            own_mime_outcome(&held, &mime("UTF8_STRING")),
            ReadOutcome::Bytes(Arc::from(&b"hi"[..]))
        );
        assert_eq!(
            own_mime_outcome(&held, &mime("text/html")),
            ReadOutcome::Empty
        );
    }

    #[test]
    fn the_done_signal_fires_when_its_thread_ends_even_by_panic() {
        let (tx, rx) = mpsc::sync_channel(1);
        let handle = std::thread::spawn(move || {
            let _done = DoneSignal(tx);
            panic!("the owner thread fails");
        });
        assert!(handle.join().is_err());
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
    }
}
