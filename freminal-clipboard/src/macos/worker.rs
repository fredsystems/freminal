//! The pasteboard thread.
//!
//! One thread fetches the general pasteboard once and serves every operation
//! sent to it, so the `Retained<NSPasteboard>` never leaves it. Reads answer
//! through the completion queue; a write answers on the bounded reply channel
//! its request carries.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender};

use objc2::rc::autoreleasepool;
use objc2_app_kit::NSPasteboard;

use super::ops;
use crate::completion::CompletionQueue;
use crate::write_gate::{StartWrite, WriteGate};
use crate::{ClipboardContent, ClipboardError, CompletedRead, MimeType, ReadToken, SelectionKind};

/// What a read asks of the pasteboard.
pub enum ReadWhat {
    /// The pasteboard's text.
    Text,
    /// The types the pasteboard holds, as MIME types.
    List,
    /// The bytes of one MIME type.
    Mime(MimeType),
}

/// One operation for the pasteboard thread.
pub enum Request {
    /// A read, answered through the completion queue.
    Read {
        kind: SelectionKind,
        token: ReadToken,
        what: ReadWhat,
    },
    /// A write, answered on `reply`. It runs only if `gate` still lets it.
    Write {
        content: ClipboardContent,
        gate: Arc<WriteGate>,
        reply: SyncSender<Result<(), ClipboardError>>,
    },
    /// Stop the thread.
    Shutdown,
}

/// Sends on drop, so the backend knows the thread has ended however it ended,
/// a panic included.
pub struct DoneSignal(pub SyncSender<()>);

impl Drop for DoneSignal {
    fn drop(&mut self) {
        if self.0.try_send(()).is_err() {
            tracing::debug!("macOS clipboard thread ended with nobody waiting for it");
        }
    }
}

/// Fetches the pasteboard, reports on `ready` that it holds it, then serves
/// `requests` until a [`Request::Shutdown`] arrives or every sender is gone.
pub fn run(requests: &Receiver<Request>, ready: &SyncSender<()>, completed: &CompletionQueue) {
    // The only fetch of the pasteboard. objc2 declares `generalPasteboard` as
    // never NULL and panics if the operating system returns NULL. arboard's
    // check, which does handle NULL, ran immediately before this thread was
    // started and this fetch happens once, so a NULL could only occur in the
    // instant between that check and this fetch at startup.
    let pasteboard = NSPasteboard::generalPasteboard();
    if ready.send(()).is_err() {
        return;
    }
    while let Ok(request) = requests.recv() {
        match request {
            Request::Shutdown => break,
            Request::Read { kind, token, what } => {
                let outcome = autoreleasepool(|_| match &what {
                    ReadWhat::Text => ops::read_text(&pasteboard),
                    ReadWhat::List => ops::list_mimes(&pasteboard),
                    ReadWhat::Mime(mime) => ops::read_mime(&pasteboard, mime),
                });
                completed.push(CompletedRead {
                    token,
                    kind,
                    outcome,
                });
            }
            Request::Write {
                content,
                gate,
                reply,
            } => {
                // A caller that stopped waiting has been told the write
                // failed: it must not change the pasteboard now.
                if gate.start() == StartWrite::Skip {
                    tracing::debug!("macOS clipboard write skipped: its caller gave up");
                    continue;
                }
                let result = autoreleasepool(|_| ops::write_content(&pasteboard, &content));
                if reply.send(result).is_err() {
                    tracing::debug!("macOS clipboard write finished after its caller gave up");
                }
            }
        }
    }
}
