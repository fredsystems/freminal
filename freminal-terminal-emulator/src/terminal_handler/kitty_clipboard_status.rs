// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The status packets of `OSC 5522`, kept in one queue per pane and written by
//! one paced source.
//!
//! A status (`EPERM`, `EBUSY`, `ENOSYS`, `EFBIG`, `DONE` of a write, ...) is a
//! lone packet that answers one request. Written straight to the reply queue
//! it could be dropped when a program that stopped reading let the queue fill,
//! and a program that never gets its answer waits for ever. Here a status is
//! queued instead and written through the paced path, which retries when the
//! writer has no room and never drops.
//!
//! Statuses are packets of their own, so one that came due while a read reply
//! or a paste event is being streamed must not land inside it. They wait for
//! that stream's `DONE` and are written after it, in order. That holds until
//! more than [`MAX_STATUSES_BEHIND_A_STREAM`] are waiting; then those waiting
//! are written at once, taking turns with the stream, because a program that
//! sends that many requests during one stream is better served by an answer
//! in the middle of it than by none. A later status waits again, even while the
//! status source that overflow started is still running: it is held, and joins
//! that source at the stream's end or on the next overflow. The streamed `OK`/`DATA`/`DONE` of a read
//! reply and of a paste event are not statuses and stay in their own sources.
//!
//! Only a program that has stopped reading its replies can fill the queue to
//! [`MAX_QUEUED_KITTY_CLIPBOARD_STATUSES`]; past that a status is dropped and
//! counted in `dropped_replies` like any other reply.
//!
//! A status is written before a DA1 that follows it, as every reply is, except
//! while a read reply or paste event is streaming (it waits for that by
//! design) and while the program has stopped reading (it waits for room, and a
//! DA1 can be queued first).
//!
//! While the status source is draining, a new read reply or paste event is
//! held (see the held-reply release in `paced_replies`), so the two never
//! interleave outside the flood case.

use std::collections::VecDeque;

use super::TerminalHandler;
use super::paced_replies::{HeldReplyRelease, PacedSource, PacedStart, PacedStep, PumpTrigger};
use super::protocol_owner::ProtocolOwner;

/// The most statuses that wait behind a running read reply or paste event.
///
/// Past it they are written at once, taking turns with the stream. The count is of the
/// statuses held for the stream, not of those a status source already has.
pub const MAX_STATUSES_BEHIND_A_STREAM: usize = 16;

/// The most statuses that wait to be written. A status past it is dropped and
/// counted in `dropped_replies`, which only a program that has stopped reading
/// its replies can reach.
pub const MAX_QUEUED_KITTY_CLIPBOARD_STATUSES: usize = 4096;

/// The owner of the pane's status source: one per pane, as a handler is.
const STATUS_OWNER: ProtocolOwner = ProtocolOwner::KittyClipboardStatus;

/// Status packet bodies in the order they came due.
///
/// A body can carry a program's `id`, so `Debug` shows the count only.
#[derive(Default)]
pub(super) struct StatusQueue(VecDeque<String>);

impl std::fmt::Debug for StatusQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StatusQueue")
            .field("len", &self.0.len())
            .finish()
    }
}

impl StatusQueue {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn push(&mut self, body: String) {
        self.0.push_back(body);
    }
}

/// The paced source that writes the statuses queued in it, then finishes.
#[derive(Default)]
struct StatusSource {
    queue: StatusQueue,
}

impl PacedSource for StatusSource {
    fn next_chunk(&mut self, out: &mut String) -> PacedStep {
        self.queue.0.pop_front().map_or(PacedStep::Done, |body| {
            out.push_str(&body);
            PacedStep::Emitted
        })
    }
}

impl TerminalHandler {
    /// Queue the status packet `body` (without introducer or terminator).
    ///
    /// It is written at once unless a read reply or paste event is streaming,
    /// in which case it waits for that stream's end, unless more than
    /// [`MAX_STATUSES_BEHIND_A_STREAM`] are waiting.
    pub(super) fn queue_kitty_status(&mut self, body: String) {
        if self.kitty_statuses_waiting() >= MAX_QUEUED_KITTY_CLIPBOARD_STATUSES {
            self.note_dropped_reply("OSC 5522 status queue full");
            return;
        }
        if self.kitty_reply_streaming() {
            // Held, even when a status source is already running because an
            // earlier overflow started it: a status that came due inside a
            // stream is written after it, not between its packets.
            self.kitty_clipboard_reads.statuses.push(body);
            if self.kitty_clipboard_reads.statuses.len() <= MAX_STATUSES_BEHIND_A_STREAM {
                tracing::debug!("OSC 5522 status waits for the stream in progress");
                return;
            }
        } else if let Some(source) = self.paced_replies.source_mut::<StatusSource>(STATUS_OWNER) {
            source.queue.push(body);
        } else {
            self.kitty_clipboard_reads.statuses.push(body);
        }
        // Pumped here whether the source was just started or was already
        // running (it may have yielded, or hold a chunk the writer now has room
        // for), so the status is written before anything the program asked
        // after it, such as a DA1.
        let _started = self.start_kitty_status_source();
        let _progress = self.pump_paced_replies(PumpTrigger::Activity);
    }

    /// Whether a read reply or a paste event is being streamed to the program.
    pub(super) fn kitty_reply_streaming(&mut self) -> bool {
        self.kitty_clipboard_read_streaming() || self.kitty_paste_event_streaming()
    }

    /// How many statuses are waiting to be written: those held for a stream,
    /// those in the running source, and a staged one.
    fn kitty_statuses_waiting(&self) -> usize {
        let in_source = self
            .paced_replies
            .source_ref::<StatusSource>(STATUS_OWNER)
            .map_or(0, |s| s.queue.len());
        self.kitty_clipboard_reads.statuses.len()
            + in_source
            + usize::from(self.paced_replies.has_staged(STATUS_OWNER))
    }

    /// Whether the status source is running: statuses are being written, so a
    /// read reply or paste event waits for it.
    pub(super) fn kitty_status_draining(&mut self) -> bool {
        self.paced_replies
            .source_mut::<StatusSource>(STATUS_OWNER)
            .is_some()
    }

    /// Hand the waiting statuses to a running status source, starting one if
    /// needed. [`HeldReplyRelease::Sent`] when the source holds them now, so a
    /// pump will write them.
    ///
    /// When the pane's paced sources are full the statuses stay queued here
    /// and this is tried again at the next point a stream ends, so none is
    /// lost.
    pub(super) fn start_kitty_status_source(&mut self) -> HeldReplyRelease {
        if self.kitty_clipboard_reads.statuses.is_empty() {
            return HeldReplyRelease::NothingSent;
        }
        match self.start_paced_replies(STATUS_OWNER, Box::new(StatusSource::default())) {
            PacedStart::Started | PacedStart::OwnerBusy => {}
            PacedStart::Full => {
                tracing::debug!("OSC 5522 statuses kept: no paced source is free to write them");
                return HeldReplyRelease::NothingSent;
            }
        }
        let Some(source) = self.paced_replies.source_mut::<StatusSource>(STATUS_OWNER) else {
            return HeldReplyRelease::NothingSent;
        };
        source
            .queue
            .0
            .append(&mut self.kitty_clipboard_reads.statuses.0);
        HeldReplyRelease::Sent
    }

    /// Start the status source for the statuses that waited for a stream, now
    /// that none is running.
    pub(super) fn release_waiting_kitty_statuses(&mut self) -> HeldReplyRelease {
        if self.kitty_clipboard_reads.statuses.is_empty() || self.kitty_reply_streaming() {
            return HeldReplyRelease::NothingSent;
        }
        self.start_kitty_status_source()
    }
}
