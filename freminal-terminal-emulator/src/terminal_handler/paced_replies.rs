// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Replies that must reach the child in full, however large, without ever
//! being dropped.
//!
//! An ordinary reply (DA1, a cursor position report, a colour answer) goes
//! straight to the PTY writer queue and is dropped, and counted, when the queue
//! has no room: a child that is not reading cannot use it anyway.  A protocol
//! that streams data to the child (file contents, a directory listing, the
//! clipboard) cannot lose a chunk.  Such a protocol hands the handler a
//! [`PacedSource`] and the handler pumps it: a chunk is written only while the
//! reply queue has room for it, and a chunk that does not fit stays staged
//! until it does.
//!
//! The pump runs after every batch of input and PTY reads, and again on a
//! timer while a chunk is staged ([`TerminalHandler::time_until_paced_retry`]),
//! so a source resumes when the writer thread has drained the queue even if the
//! child sends nothing in the meantime.
//!
//! A paced chunk is admitted only while the whole queue (ordinary replies
//! included) holds less than a quarter of its byte and message bounds, so
//! ordinary replies keep the rest while a transfer is in flight.  The other
//! side of that is that a flood of ordinary replies the child does not read
//! also holds paced streams back until the writer drains it.
//! Ordinary replies are written directly and may overtake paced chunks that are
//! queued; both protocols allow that.  Order is kept within each owner, so an
//! owner that needs a status reply to follow its data must emit it through its
//! own source rather than as an ordinary reply.
//!
//! An owner can reach its running source again
//! ([`TerminalHandler::paced_source_mut`]) to add work, such as the next file
//! to stream or a closing status; see [`PacedSource`] for the ordering.
//!
//! Several owners are served round-robin, one chunk each per turn, so a long
//! transfer cannot starve another.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::interface::{MAX_QUEUED_REPLY_BYTES, REPLY_QUEUE_CAPACITY};

use super::file_transfer::ResolveWork;
use super::pty_writer::PacedWrite;
use super::{InputHold, ProtocolOwner, TerminalHandler};

/// The queued bytes, ordinary replies included, up to which a paced chunk is
/// admitted: a quarter of [`MAX_QUEUED_REPLY_BYTES`], so ordinary replies keep
/// the rest.
pub const PACED_REPLY_IN_FLIGHT_BYTES: usize = MAX_QUEUED_REPLY_BYTES / 4;

/// The queued messages, ordinary replies included, below which a paced chunk is
/// admitted: a quarter of [`REPLY_QUEUE_CAPACITY`], so ordinary replies keep
/// the rest.
pub const PACED_REPLY_IN_FLIGHT_MESSAGES: usize = REPLY_QUEUE_CAPACITY / 4;

const _: () = assert!(PACED_REPLY_IN_FLIGHT_BYTES < MAX_QUEUED_REPLY_BYTES);
const _: () = assert!(PACED_REPLY_IN_FLIGHT_MESSAGES < REPLY_QUEUE_CAPACITY);
const _: () = assert!(PACED_REPLY_IN_FLIGHT_BYTES == 1024 * 1024);
const _: () = assert!(PACED_REPLY_IN_FLIGHT_MESSAGES == 256);

/// The most paced sources one handler runs at once (one per owner).
pub const MAX_PACED_SOURCES: usize = 32;

/// The most chunks one pump queues before it yields, so a source of empty or
/// tiny bodies cannot hold the PTY thread either.
pub const MAX_PACED_CHUNKS_PER_PUMP: usize = PACED_REPLY_IN_FLIGHT_MESSAGES;

/// The most chunk bytes one pump queues before it yields.
///
/// Bounds the work one pump does on the PTY thread, so parsing and input
/// interleave with a long stream even when the child reads as fast as chunks
/// are queued. One chunk may carry the total past the cap.
pub const MAX_PACED_BYTES_PER_PUMP: usize = PACED_REPLY_IN_FLIGHT_BYTES;

/// The shortest delay before the pump retries a chunk that did not fit.
pub const PACED_REPLY_RETRY_MIN: Duration = Duration::from_millis(1);

/// The longest delay before the pump retries a chunk that did not fit. A child
/// that stops reading therefore costs at most ten wakes per second.
pub const PACED_REPLY_RETRY_MAX: Duration = Duration::from_millis(100);

/// Why the pump is running.
///
/// The retry delay backs off only across pumps the timer itself asked for, so
/// the pump that follows every input or read on a busy pane does not grow it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PumpTrigger {
    /// Input or PTY output arrived.
    Activity,
    /// The retry timer ([`TerminalHandler::time_until_paced_retry`]) fired.
    Timer,
}

/// Whether releasing a held reply (a paste event, or a read answer) started
/// its stream. Both are held while the other kind of stream is running, so the
/// two never interleave, and are released from [`TerminalHandler::pump_paced_replies`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HeldReplyRelease {
    /// Nothing was held, or the stream it waits for is still running.
    NothingSent,
    /// The held reply's stream was started.
    Sent,
}

/// What a [`PacedSource`] did when asked for its next chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacedStep {
    /// `out` now holds one OSC body, without introducer or terminator.
    Emitted,
    /// There is nothing to send until more input arrives. The pump is called
    /// again after every PTY read.
    Waiting,
    /// The source is finished and is dropped.
    Done,
    /// There is more to produce, but the source has done its share of work
    /// for this pump (work that is not output bytes, such as reading a file).
    /// `out` is discarded. The source goes to the back of the line and the pump
    /// ends as if it had reached its per-pump bound: it is due again at once,
    /// after the consumer has serviced anything else that is ready. The next
    /// pump asks this source again.
    Yielded,
}

/// A producer of reply chunks for one owner.
///
/// A source is `Any` so its owner can reach it again with
/// [`PacedReplies::source_mut`] and add work while it runs. Work added that way
/// is produced after everything the source has already produced: a chunk
/// already staged on a full queue stays first, so order within the owner holds.
/// A source that returned [`PacedStep::Waiting`] is asked again on the next
/// pump, which is when it picks the new work up; adding work pumps nothing.
pub trait PacedSource: std::any::Any + Send {
    /// Produce the next chunk into `out`, which is empty on entry.
    ///
    /// Text written to `out` is discarded unless the result is
    /// [`PacedStep::Emitted`].
    ///
    /// A source whose chunks cost more than their size to make returns
    /// [`PacedStep::Yielded`] once it has done a bounded amount of work, so
    /// one pump never does an unbounded amount.
    fn next_chunk(&mut self, out: &mut String) -> PacedStep;
}

/// What [`PacedReplies::start`] made of a new source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum PacedStart {
    /// The source is running.
    Started,
    /// The owner already has a source; it was left alone.
    OwnerBusy,
    /// [`MAX_PACED_SOURCES`] sources are already running.
    Full,
}

/// How the last pump ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacedProgress {
    /// Nothing is waiting on the writer: there are no sources, or every one is
    /// waiting for input.
    Idle,
    /// A chunk did not fit in the reply queue and is staged for a retry.
    Blocked,
    /// The per-pump bound ([`MAX_PACED_BYTES_PER_PUMP`]) was reached with more
    /// to send; the pump wants to run again at once, after the consumer has
    /// serviced anything else that is ready.
    Yielded,
}

/// Whether one pump queued any chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PumpQueued {
    /// At least one chunk was queued.
    AnyChunk,
    /// No chunk was queued.
    NoChunk,
}

/// One running source and the chunk it produced that did not fit yet.
struct Entry {
    owner: ProtocolOwner,
    source: Box<dyn PacedSource>,
    staged: Option<String>,
}

/// The paced sources of one handler, served round-robin.
pub struct PacedReplies {
    entries: VecDeque<Entry>,
    /// The retry delay to report, set only by a pump that ended
    /// [`PacedProgress::Blocked`].
    retry: Option<Duration>,
    /// The delay the retry is armed at while a chunk stays staged.
    next_delay: Duration,
    /// A reusable buffer, so a chunk that is queued costs no extra allocation
    /// for its text.
    scratch: String,
    /// The owners whose source queued a chunk or yielded (did work that is not
    /// output) in the last pump, each once. A source that only waited, or
    /// whose chunk found no room, is not here. At most [`MAX_PACED_SOURCES`].
    progressed: Vec<ProtocolOwner>,
}

impl std::fmt::Debug for PacedReplies {
    /// Names the owners only: a source is opaque and a staged chunk is payload.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PacedReplies")
            .field(
                "owners",
                &self.entries.iter().map(|e| e.owner).collect::<Vec<_>>(),
            )
            .field("retry", &self.retry)
            .finish_non_exhaustive()
    }
}

impl Default for PacedReplies {
    fn default() -> Self {
        Self::new()
    }
}

impl PacedReplies {
    /// An empty set of sources.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            retry: None,
            next_delay: PACED_REPLY_RETRY_MIN,
            scratch: String::new(),
            progressed: Vec::new(),
        }
    }

    /// The owners whose source made progress in the last pump.
    #[must_use]
    pub fn progressed(&self) -> &[ProtocolOwner] {
        &self.progressed
    }

    fn note_progress(&mut self, owner: ProtocolOwner) {
        if !self.progressed.contains(&owner) {
            self.progressed.push(owner);
        }
    }

    /// Start pumping `source` for `owner`.
    ///
    /// An owner that already has a source is refused, not replaced.
    pub fn start(&mut self, owner: ProtocolOwner, source: Box<dyn PacedSource>) -> PacedStart {
        if self.entries.iter().any(|entry| entry.owner == owner) {
            return PacedStart::OwnerBusy;
        }
        if self.entries.len() >= MAX_PACED_SOURCES {
            return PacedStart::Full;
        }
        self.entries.push_back(Entry {
            owner,
            source,
            staged: None,
        });
        PacedStart::Started
    }

    /// Drop `owner`'s source and the chunk it had staged.
    pub fn cancel(&mut self, owner: ProtocolOwner) {
        self.entries.retain(|entry| entry.owner != owner);
        if self.entries.is_empty() {
            self.retry = None;
        }
    }

    /// `owner`'s running source as type `S`, to add work to it.
    ///
    /// `None` when the owner has no source, or its source is not an `S`.
    pub fn source_mut<S: PacedSource>(&mut self, owner: ProtocolOwner) -> Option<&mut S> {
        let entry = self.entries.iter_mut().find(|entry| entry.owner == owner)?;
        let source: &mut dyn std::any::Any = &mut *entry.source;
        source.downcast_mut::<S>()
    }

    /// `owner`'s running source as type `S`, read only.
    pub(super) fn source_ref<S: PacedSource>(&self, owner: ProtocolOwner) -> Option<&S> {
        let entry = self.entries.iter().find(|entry| entry.owner == owner)?;
        let source: &dyn std::any::Any = &*entry.source;
        source.downcast_ref::<S>()
    }

    /// Whether `owner`'s source has a chunk staged on a full queue.
    pub(super) fn has_staged(&self, owner: ProtocolOwner) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.owner == owner && entry.staged.is_some())
    }

    /// Whether no source is running.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// How many sources are running.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// The delay before the pump should run again: `Some(ZERO)` after a pump
    /// that yielded at its per-pump bound, `Some(delay)` while a chunk is
    /// staged on a full queue, and `None` otherwise.
    #[must_use]
    pub const fn time_until_retry(&self) -> Option<Duration> {
        self.retry
    }

    /// Give every source its turns, writing each chunk through `write`.
    ///
    /// One chunk per source per turn, in round-robin order; a source's own
    /// chunks stay in order. Stops at the first chunk `write` has no room for
    /// (kept staged at the front of the line), when every remaining source is
    /// waiting for input, when [`MAX_PACED_BYTES_PER_PUMP`] bytes have been
    /// queued or [`MAX_PACED_CHUNKS_PER_PUMP`] chunks have (the next source in
    /// line goes first on the next pump), or when
    /// `write` reports the channel closed, which drops every source.
    pub(super) fn pump(
        &mut self,
        trigger: PumpTrigger,
        mut write: impl FnMut(&str) -> PacedWrite,
    ) -> PacedProgress {
        self.progressed.clear();
        if self.entries.is_empty() {
            self.retry = None;
            return PacedProgress::Idle;
        }

        let mut queued = PumpQueued::NoChunk;
        let mut queued_bytes = 0_usize;
        let mut queued_chunks = 0_usize;
        // Consecutive turns that produced nothing: once it covers every
        // source, a whole pass made no progress.
        let mut waiting_streak = 0_usize;

        let progress = loop {
            if self.entries.is_empty() || waiting_streak >= self.entries.len() {
                break PacedProgress::Idle;
            }
            let Some(mut entry) = self.entries.pop_front() else {
                break PacedProgress::Idle;
            };

            let mut chunk = if let Some(staged) = entry.staged.take() {
                staged
            } else {
                let mut out = std::mem::take(&mut self.scratch);
                out.clear();
                match entry.source.next_chunk(&mut out) {
                    PacedStep::Emitted => out,
                    PacedStep::Waiting => {
                        self.scratch = out;
                        self.entries.push_back(entry);
                        waiting_streak += 1;
                        continue;
                    }
                    PacedStep::Done => {
                        self.scratch = out;
                        continue;
                    }
                    PacedStep::Yielded => {
                        self.scratch = out;
                        self.note_progress(entry.owner);
                        self.entries.push_back(entry);
                        break PacedProgress::Yielded;
                    }
                }
            };

            match write(&chunk) {
                PacedWrite::Queued => {
                    queued_bytes = queued_bytes.saturating_add(chunk.len());
                    queued_chunks += 1;
                    chunk.clear();
                    self.scratch = chunk;
                    self.note_progress(entry.owner);
                    self.entries.push_back(entry);
                    queued = PumpQueued::AnyChunk;
                    waiting_streak = 0;
                    if queued_bytes >= MAX_PACED_BYTES_PER_PUMP
                        || queued_chunks >= MAX_PACED_CHUNKS_PER_PUMP
                    {
                        break PacedProgress::Yielded;
                    }
                }
                PacedWrite::NoRoom => {
                    entry.staged = Some(chunk);
                    self.entries.push_front(entry);
                    break PacedProgress::Blocked;
                }
                PacedWrite::Closed => {
                    self.entries.clear();
                    break PacedProgress::Idle;
                }
            }
        };

        self.note_outcome(progress, trigger, queued);
        progress
    }

    /// Update the retry delay after a pump.
    ///
    /// Any queued chunk resets the delay to the minimum. A blocked pump that
    /// queued nothing arms the retry at the current delay, and only a timer
    /// pump, whose last retry has just failed, doubles it first.
    fn note_outcome(&mut self, progress: PacedProgress, trigger: PumpTrigger, queued: PumpQueued) {
        match progress {
            PacedProgress::Idle => {
                self.retry = None;
                self.next_delay = PACED_REPLY_RETRY_MIN;
            }
            PacedProgress::Yielded => {
                // Due at once: a zero deadline fires immediately, and the
                // consumer services anything else that is ready first.
                self.retry = Some(Duration::ZERO);
                self.next_delay = PACED_REPLY_RETRY_MIN;
            }
            PacedProgress::Blocked => {
                if queued == PumpQueued::AnyChunk {
                    self.next_delay = PACED_REPLY_RETRY_MIN;
                } else if trigger == PumpTrigger::Timer {
                    self.next_delay = self.next_delay.saturating_mul(2).min(PACED_REPLY_RETRY_MAX);
                }
                self.retry = Some(self.next_delay);
            }
        }
    }
}

impl TerminalHandler {
    /// Start streaming `source` to the child on behalf of `owner`.
    ///
    /// The source is pumped by [`Self::pump_paced_replies`].
    pub fn start_paced_replies(
        &mut self,
        owner: ProtocolOwner,
        source: Box<dyn PacedSource>,
    ) -> PacedStart {
        self.paced_replies.start(owner, source)
    }

    /// Stop `owner`'s source and drop any chunk it had staged.
    ///
    /// A reply held back until that source ended is released now.
    pub fn cancel_paced_replies(&mut self, owner: ProtocolOwner) {
        self.paced_replies.cancel(owner);
        if self.release_held_replies() == HeldReplyRelease::Sent {
            let _progress = self.pump_paced_replies(PumpTrigger::Activity);
        }
    }

    /// `owner`'s running source as type `S`, to add work to it.
    ///
    /// Work added is emitted after everything the source has already produced,
    /// and is picked up by the next [`Self::pump_paced_replies`]; nothing is
    /// pumped here. `None` when the owner has no source, or its source is not
    /// an `S`.
    pub fn paced_source_mut<S: PacedSource>(&mut self, owner: ProtocolOwner) -> Option<&mut S> {
        self.paced_replies.source_mut::<S>(owner)
    }

    /// Write as many paced chunks as the reply queue has room for.
    ///
    /// `trigger` says why the pump runs; see [`PumpTrigger`]. Cheap when no
    /// source is running, which is the usual case: the consumer calls this on
    /// every pass.
    #[inline]
    pub fn pump_paced_replies(&mut self, trigger: PumpTrigger) -> PacedProgress {
        // The idle pump, by far the most common, is this one length check.
        // Every live file-transfer session owns a running reply source until
        // it ends, so no sources means no session to expire either.
        if self.paced_replies.is_empty() {
            return PacedProgress::Idle;
        }
        self.pump_running_sources(trigger, Instant::now)
    }

    /// Whether any paced reply source is running.
    #[must_use]
    pub fn has_paced_replies(&self) -> bool {
        !self.paced_replies.is_empty()
    }

    /// [`Self::pump_paced_replies`] with the clock injected. `clock` is read
    /// only when a file-transfer session is live, so the idle pump never asks
    /// the system for the time. For tests, which age sessions without waiting.
    #[cfg(any(test, feature = "test-utils"))]
    pub(crate) fn pump_paced_replies_with_clock(
        &mut self,
        trigger: PumpTrigger,
        clock: impl FnOnce() -> Instant,
    ) -> PacedProgress {
        if self.paced_replies.is_empty() {
            return PacedProgress::Idle;
        }
        self.pump_running_sources(trigger, clock)
    }

    /// The pump once at least one source is running. Kept out of line so the
    /// idle check in the entry points stays a few instructions.
    #[inline(never)]
    fn pump_running_sources(
        &mut self,
        trigger: PumpTrigger,
        clock: impl FnOnce() -> Instant,
    ) -> PacedProgress {
        // A session that has gone quiet is dropped on whichever wake comes
        // first.
        let now = if self.has_file_transfers() {
            let now = clock();
            self.expire_file_transfers_at(now);
            // A delta packet that is partly applied gets one more bounded
            // step before the replies go out, so its progress is in them.
            self.advance_file_transfer_holds_at(now);
            Some(now)
        } else {
            None
        };
        let mut running = self.paced_replies.len();
        let mut progress = self.pump_paced_sources(trigger, now);
        // Statuses, a paste event held back while a read reply streamed, or a
        // read answer held back while a paste event streamed, can only become
        // releasable when a stream ends, so they are tried only then. (The
        // other place a stream ends is `cancel_paced_replies`.) What a release
        // starts is pumped, and may itself end at once, which is a stream
        // ending too.
        while self.paced_replies.len() < running
            && self.release_held_replies() == HeldReplyRelease::Sent
        {
            running = self.paced_replies.len();
            progress = self.pump_paced_sources(trigger, now);
        }
        progress
    }

    /// Release what was held back until a stream ended: the waiting statuses
    /// first, then the paste event or read answer, if the streams they wait
    /// for are gone.
    fn release_held_replies(&mut self) -> HeldReplyRelease {
        if self.release_waiting_kitty_statuses() == HeldReplyRelease::Sent {
            return HeldReplyRelease::Sent;
        }
        if self.release_held_kitty_paste_event() == HeldReplyRelease::Sent
            || self.release_held_kitty_read_answer() == HeldReplyRelease::Sent
        {
            HeldReplyRelease::Sent
        } else {
            HeldReplyRelease::NothingSent
        }
    }

    /// The pump itself: [`Self::pump_paced_replies`] without releasing held
    /// replies. `now` is the time a live file-transfer session is refreshed
    /// against, when one is.
    fn pump_paced_sources(&mut self, trigger: PumpTrigger, now: Option<Instant>) -> PacedProgress {
        // The sources are taken out for the pump so the writer can borrow the
        // rest of the handler.
        let mut paced = std::mem::take(&mut self.paced_replies);
        let progress = paced.pump(trigger, |body| self.write_paced_osc(body));
        // A session whose source emitted, or did work, is not idle: the
        // client is the one being served.
        if let Some(now) = now {
            self.refresh_file_transfers(paced.progressed(), now);
        }
        self.paced_replies = paced;
        progress
    }

    /// How long until the pump should run again on its own: zero after a pump
    /// that yielded at its per-pump bound, the retry delay while a chunk is
    /// staged on a full queue, and `None` when nothing is pending or every
    /// source is waiting for input. Also zero while a delta packet is partly
    /// applied: the next step of it is due at once, and the consumer services
    /// anything else that is ready first.
    #[must_use]
    pub fn time_until_paced_retry(&self) -> Option<Duration> {
        if self.file_transfer_hold() == InputHold::Held
            || self.file_transfer_resolving() == ResolveWork::Pending
        {
            return Some(Duration::ZERO);
        }
        self.paced_replies.time_until_retry()
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use crossbeam_channel::{Receiver, bounded, unbounded};
    use freminal_common::{buffer_states::modes::s8c1t::S8c1t, pty_write::PtyWrite};

    use super::*;
    use crate::terminal_handler::SessionKey;
    use crate::terminal_handler::reset::ResetKind;

    /// One scripted step of a [`Script`].
    enum Beat {
        Chunk(String),
        Wait,
    }

    /// A source that plays back its beats and then finishes. Sets `dropped`
    /// when it is dropped.
    struct Script {
        beats: VecDeque<Beat>,
        dropped: Arc<AtomicBool>,
    }

    impl Script {
        fn new(beats: Vec<Beat>) -> (Box<Self>, Arc<AtomicBool>) {
            let dropped = Arc::new(AtomicBool::new(false));
            let source = Box::new(Self {
                beats: beats.into(),
                dropped: Arc::clone(&dropped),
            });
            (source, dropped)
        }

        fn chunks(bodies: Vec<String>) -> (Box<Self>, Arc<AtomicBool>) {
            Self::new(bodies.into_iter().map(Beat::Chunk).collect())
        }
    }

    impl Drop for Script {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::Relaxed);
        }
    }

    impl PacedSource for Script {
        fn next_chunk(&mut self, out: &mut String) -> PacedStep {
            match self.beats.pop_front() {
                Some(Beat::Chunk(body)) => {
                    out.push_str(&body);
                    PacedStep::Emitted
                }
                Some(Beat::Wait) => PacedStep::Waiting,
                None => PacedStep::Done,
            }
        }
    }

    /// A source that never has anything to send.
    struct AlwaysWaiting;

    impl PacedSource for AlwaysWaiting {
        fn next_chunk(&mut self, _out: &mut String) -> PacedStep {
            PacedStep::Waiting
        }
    }

    fn owner(n: u64) -> ProtocolOwner {
        ProtocolOwner::FileTransfer(SessionKey::new(n))
    }

    /// A handler wired to a reply channel with a byte counter, plus the end the
    /// writer thread would read.
    struct Wire {
        handler: TerminalHandler,
        rx: Receiver<PtyWrite>,
        queued: Arc<AtomicUsize>,
    }

    impl Wire {
        fn bounded(capacity: usize) -> Self {
            let (tx, rx) = bounded(capacity);
            let queued = Arc::new(AtomicUsize::new(0));
            let mut handler = TerminalHandler::new(80, 24);
            handler.set_write_tx(tx);
            handler.set_reply_budget(Arc::clone(&queued));
            Self {
                handler,
                rx,
                queued,
            }
        }

        fn unbounded() -> Self {
            let (tx, rx) = unbounded();
            let mut handler = TerminalHandler::new(80, 24);
            handler.set_write_tx(tx);
            Self {
                handler,
                rx,
                queued: Arc::new(AtomicUsize::new(0)),
            }
        }

        /// Read everything queued, releasing its bytes the way the writer
        /// thread does.
        fn drain(&self) -> Vec<Vec<u8>> {
            let mut out = Vec::new();
            while let Ok(PtyWrite::Write(bytes)) = self.rx.try_recv() {
                self.queued.fetch_sub(bytes.len(), Ordering::Relaxed);
                out.push(bytes);
            }
            out
        }
    }

    /// The text between the 7-bit OSC introducer and its terminator.
    fn body_of(bytes: &[u8]) -> String {
        let text = String::from_utf8_lossy(bytes);
        text.strip_prefix("\x1b]")
            .and_then(|rest| rest.strip_suffix("\x1b\\"))
            .map_or_else(|| text.to_string(), str::to_owned)
    }

    fn numbered(count: usize, filler: usize) -> Vec<String> {
        (0..count)
            .map(|i| format!("{i:03};{}", "x".repeat(filler)))
            .collect()
    }

    fn first_index(bytes: &[u8]) -> usize {
        body_of(bytes)[..3].parse().expect("a numbered chunk")
    }

    /// A source that emits `<label><sequence>` bodies of `size` bytes forever.
    struct Endless {
        label: char,
        next: usize,
        size: usize,
    }

    impl PacedSource for Endless {
        fn next_chunk(&mut self, out: &mut String) -> PacedStep {
            let _ = write!(out, "{}{:06};", self.label, self.next);
            while out.len() < self.size {
                out.push('x');
            }
            self.next += 1;
            PacedStep::Emitted
        }
    }

    /// Run one pump whose writer always has room, recording every chunk. A
    /// guard turns a missing per-pump bound into `NoRoom` instead of a hang.
    fn pump_always_queued(replies: &mut PacedReplies, seen: &mut Vec<String>) -> PacedProgress {
        let mut calls = 0_usize;
        replies.pump(PumpTrigger::Timer, |body| {
            calls += 1;
            if calls > 10_000 {
                return PacedWrite::NoRoom;
            }
            seen.push(body.to_owned());
            PacedWrite::Queued
        })
    }

    #[test]
    fn one_pump_queues_at_most_the_per_pump_bound_then_yields_and_resumes_in_sequence() {
        const SIZE: usize = 10_000;
        let mut replies = PacedReplies::new();
        let source = Endless {
            label: 'A',
            next: 0,
            size: SIZE,
        };
        let _ = replies.start(owner(1), Box::new(source));

        let mut first = Vec::new();
        assert_eq!(
            pump_always_queued(&mut replies, &mut first),
            PacedProgress::Yielded
        );
        let bytes: usize = first.iter().map(String::len).sum();
        assert!(bytes >= MAX_PACED_BYTES_PER_PUMP, "{bytes}");
        assert!(bytes < MAX_PACED_BYTES_PER_PUMP + SIZE, "{bytes}");
        assert_eq!(replies.time_until_retry(), Some(Duration::ZERO));

        let mut second = Vec::new();
        assert_eq!(
            pump_always_queued(&mut replies, &mut second),
            PacedProgress::Yielded
        );
        let all: Vec<&str> = first.iter().chain(&second).map(String::as_str).collect();
        for (i, body) in all.iter().enumerate() {
            assert_eq!(&body[..7], format!("A{i:06}"), "no gap or repeat at {i}");
        }
        assert_eq!(replies.time_until_retry(), Some(Duration::ZERO));
    }

    /// Emits `001`, `002`, ... and yields its turn after every `per_turn`
    /// chunks, before the next one.
    struct Yielding {
        label: char,
        next: usize,
        per_turn: usize,
        left: usize,
        total: usize,
    }

    impl PacedSource for Yielding {
        fn next_chunk(&mut self, out: &mut String) -> PacedStep {
            if self.next == self.total {
                return PacedStep::Done;
            }
            if self.left == 0 {
                self.left = self.per_turn;
                // Text written on a yield is discarded.
                out.push_str("discarded");
                return PacedStep::Yielded;
            }
            self.left -= 1;
            let _ = write!(out, "{}{:03}", self.label, self.next);
            self.next += 1;
            PacedStep::Emitted
        }
    }

    #[test]
    fn a_source_that_yields_ends_the_pump_due_at_once_and_continues_on_the_next() {
        let mut replies = PacedReplies::new();
        for (n, label) in [(1, 'A'), (2, 'B')] {
            let source = Yielding {
                label,
                next: 0,
                per_turn: 2,
                left: 2,
                total: 6,
            };
            let _ = replies.start(owner(n), Box::new(source));
        }

        let mut first = Vec::new();
        assert_eq!(
            pump_always_queued(&mut replies, &mut first),
            PacedProgress::Yielded
        );
        // A and B each emit two chunks in turn, then A asks again and yields.
        assert_eq!(first, ["A000", "B000", "A001", "B001"]);
        assert_eq!(
            replies.time_until_retry(),
            Some(Duration::ZERO),
            "due at once, with no timer"
        );

        let mut rest = Vec::new();
        let mut pumps = 1;
        while replies.time_until_retry().is_some() {
            let _ = pump_always_queued(&mut replies, &mut rest);
            pumps += 1;
            assert!(pumps < 20, "the sources never finish");
        }
        let a: Vec<&String> = first
            .iter()
            .chain(&rest)
            .filter(|body| body.starts_with('A'))
            .collect();
        assert_eq!(a, ["A000", "A001", "A002", "A003", "A004", "A005"]);
        let b: Vec<&String> = first
            .iter()
            .chain(&rest)
            .filter(|body| body.starts_with('B'))
            .collect();
        assert_eq!(b, ["B000", "B001", "B002", "B003", "B004", "B005"]);
        assert!(replies.is_empty(), "both ran to the end");
    }

    #[test]
    fn round_robin_order_continues_across_a_yield() {
        // 100 chunks reach the bound: not a multiple of the three owners.
        const SIZE: usize = 10_500;
        let mut replies = PacedReplies::new();
        for (n, label) in [(1, 'A'), (2, 'B'), (3, 'C')] {
            let source = Endless {
                label,
                next: 0,
                size: SIZE,
            };
            let _ = replies.start(owner(n), Box::new(source));
        }

        let mut seen = Vec::new();
        assert_eq!(
            pump_always_queued(&mut replies, &mut seen),
            PacedProgress::Yielded
        );
        let first_len = seen.len();
        assert_eq!(
            pump_always_queued(&mut replies, &mut seen),
            PacedProgress::Yielded
        );

        let labels: Vec<char> = seen.iter().filter_map(|b| b.chars().next()).collect();
        let expected: Vec<char> = "ABC".chars().cycle().take(labels.len()).collect();
        assert_eq!(labels, expected, "strict rotation, also across the yield");
        assert!(first_len % 3 != 0, "the yield fell mid-rotation");
    }

    #[test]
    fn stalled_writer_stops_at_the_byte_ceiling_and_resumes_with_the_staged_chunk() {
        let mut wire = Wire::bounded(REPLY_QUEUE_CAPACITY);
        let (source, _) = Script::chunks(numbered(20, 100_000));
        assert_eq!(
            wire.handler.start_paced_replies(owner(1), source),
            PacedStart::Started
        );

        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Blocked
        );
        // Each message is 100 004 bytes framed: ten fit under 1 MiB, an
        // eleventh would not.
        assert_eq!(wire.rx.len(), 10);
        assert!(wire.queued.load(Ordering::Relaxed) <= PACED_REPLY_IN_FLIGHT_BYTES);
        assert_eq!(wire.handler.dropped_replies(), 0);

        // Still stalled: nothing more is emitted.
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Blocked
        );
        assert_eq!(wire.rx.len(), 10);

        let first = wire.drain();
        assert_eq!(first.len(), 10);
        // The other ten chunks now fit.
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Idle
        );
        let second = wire.drain();
        assert_eq!(second.len(), 10);
        assert_eq!(
            first_index(&second[0]),
            10,
            "the staged chunk goes out first"
        );
        let indices: Vec<usize> = first
            .iter()
            .chain(&second)
            .map(|b| first_index(b))
            .collect();
        assert!(indices.windows(2).all(|w| w[1] == w[0] + 1), "{indices:?}");
        assert_eq!(wire.handler.dropped_replies(), 0);
    }

    #[test]
    fn stalled_writer_stops_at_the_message_ceiling_and_resumes_with_the_staged_chunk() {
        let mut wire = Wire::bounded(REPLY_QUEUE_CAPACITY);
        let (source, _) = Script::chunks(numbered(300, 0));
        let _ = wire.handler.start_paced_replies(owner(1), source);

        // The message ceiling is also the per-pump chunk bound, so the first
        // pump yields exactly at it and the next finds the queue full.
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Yielded
        );
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Blocked
        );
        assert_eq!(wire.rx.len(), PACED_REPLY_IN_FLIGHT_MESSAGES);
        assert_eq!(wire.handler.dropped_replies(), 0);

        let first = wire.drain();
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Idle
        );
        let second = wire.drain();
        assert_eq!(first.len(), PACED_REPLY_IN_FLIGHT_MESSAGES);
        assert_eq!(first_index(&second[0]), PACED_REPLY_IN_FLIGHT_MESSAGES);
        assert_eq!(first.len() + second.len(), 300);
    }

    #[test]
    fn a_full_queue_never_counts_a_paced_chunk_as_dropped() {
        // A queue far smaller than the paced ceilings, so the send itself
        // reports `Full`.
        let mut wire = Wire::bounded(4);
        let (source, _) = Script::chunks(numbered(10, 8));
        let _ = wire.handler.start_paced_replies(owner(1), source);

        let mut received = Vec::new();
        for _ in 0..10 {
            let _ = wire.handler.pump_paced_replies(PumpTrigger::Timer);
            assert_eq!(wire.handler.dropped_replies(), 0);
            received.extend(wire.drain());
        }
        let indices: Vec<usize> = received.iter().map(|b| first_index(b)).collect();
        assert_eq!(indices, (0..10).collect::<Vec<_>>());
        assert_eq!(wire.handler.dropped_replies(), 0);
    }

    #[test]
    fn ordinary_replies_keep_room_while_paced_chunks_sit_at_the_byte_ceiling() {
        let mut wire = Wire::bounded(REPLY_QUEUE_CAPACITY);
        let (source, _) = Script::chunks(numbered(20, 100_000));
        let _ = wire.handler.start_paced_replies(owner(1), source);
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Blocked
        );
        assert_eq!(wire.rx.len(), 10);

        wire.handler.write_csi_response("?62;c");

        assert_eq!(wire.rx.len(), 11, "the reply was queued");
        assert_eq!(wire.handler.dropped_replies(), 0);
    }

    #[test]
    fn ordinary_replies_keep_room_while_paced_chunks_sit_at_the_message_ceiling() {
        let mut wire = Wire::bounded(REPLY_QUEUE_CAPACITY);
        let (source, _) = Script::chunks(numbered(300, 0));
        let _ = wire.handler.start_paced_replies(owner(1), source);
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Yielded
        );
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Blocked
        );

        wire.handler.write_csi_response("?62;c");

        assert_eq!(wire.rx.len(), PACED_REPLY_IN_FLIGHT_MESSAGES + 1);
        assert_eq!(wire.handler.dropped_replies(), 0);
    }

    #[test]
    fn retry_delay_is_reported_only_after_a_blocked_pump() {
        let mut wire = Wire::bounded(2);
        assert_eq!(wire.handler.time_until_paced_retry(), None);
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Idle
        );
        assert_eq!(wire.handler.time_until_paced_retry(), None);

        // A source that only waits for input needs no timer.
        let _ = wire
            .handler
            .start_paced_replies(owner(9), Box::new(AlwaysWaiting));
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Idle
        );
        assert_eq!(wire.handler.time_until_paced_retry(), None);
        wire.handler.cancel_paced_replies(owner(9));

        let (source, _) = Script::chunks(numbered(5, 0));
        let _ = wire.handler.start_paced_replies(owner(1), source);

        // Two chunks fit, the third does not: progress, then blocked.
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Blocked
        );
        assert_eq!(
            wire.handler.time_until_paced_retry(),
            Some(PACED_REPLY_RETRY_MIN)
        );

        // No progress: the delay doubles up to the cap and stays there.
        let mut seen = Vec::new();
        for _ in 0..9 {
            assert_eq!(
                wire.handler.pump_paced_replies(PumpTrigger::Timer),
                PacedProgress::Blocked
            );
            seen.push(wire.handler.time_until_paced_retry().expect("blocked"));
        }
        let millis: Vec<u128> = seen.iter().map(Duration::as_millis).collect();
        assert_eq!(millis, vec![2, 4, 8, 16, 32, 64, 100, 100, 100]);

        // Progress resets it.
        assert_eq!(wire.drain().len(), 2);
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Blocked
        );
        assert_eq!(
            wire.handler.time_until_paced_retry(),
            Some(PACED_REPLY_RETRY_MIN)
        );

        // Finishing clears it.
        assert_eq!(wire.drain().len(), 2);
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Idle
        );
        assert_eq!(wire.handler.time_until_paced_retry(), None);
    }

    #[test]
    fn activity_pumps_keep_the_delay_and_only_timer_pumps_back_off() {
        let mut wire = Wire::bounded(2);
        let (source, _) = Script::chunks(numbered(5, 0));
        let _ = wire.handler.start_paced_replies(owner(1), source);

        // Two chunks fit, the third is staged.
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Activity),
            PacedProgress::Blocked
        );
        for _ in 0..8 {
            assert_eq!(
                wire.handler.pump_paced_replies(PumpTrigger::Activity),
                PacedProgress::Blocked
            );
            assert_eq!(
                wire.handler.time_until_paced_retry(),
                Some(PACED_REPLY_RETRY_MIN),
                "input and reads on a busy pane do not grow the delay"
            );
        }

        for expected in [2, 4, 8] {
            assert_eq!(
                wire.handler.pump_paced_replies(PumpTrigger::Timer),
                PacedProgress::Blocked
            );
            assert_eq!(
                wire.handler
                    .time_until_paced_retry()
                    .map(|delay| delay.as_millis()),
                Some(expected)
            );
        }

        // An activity pump that still cannot write keeps the grown delay.
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Activity),
            PacedProgress::Blocked
        );
        assert_eq!(
            wire.handler.time_until_paced_retry(),
            Some(Duration::from_millis(8))
        );

        // Any queued chunk resets it, whatever the trigger.
        assert_eq!(wire.drain().len(), 2);
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Activity),
            PacedProgress::Blocked
        );
        assert_eq!(
            wire.handler.time_until_paced_retry(),
            Some(PACED_REPLY_RETRY_MIN)
        );
    }

    /// A source of `count` empty bodies.
    struct Empties(usize);

    impl PacedSource for Empties {
        fn next_chunk(&mut self, _out: &mut String) -> PacedStep {
            if self.0 == 0 {
                return PacedStep::Done;
            }
            self.0 -= 1;
            PacedStep::Emitted
        }
    }

    #[test]
    fn a_pump_yields_after_the_chunk_bound_even_when_every_body_is_empty() {
        let mut replies = PacedReplies::new();
        let _ = replies.start(owner(1), Box::new(Empties(MAX_PACED_CHUNKS_PER_PUMP * 3)));

        let mut written = 0_usize;
        let progress = replies.pump(PumpTrigger::Timer, |_| {
            written += 1;
            PacedWrite::Queued
        });

        assert_eq!(progress, PacedProgress::Yielded);
        assert_eq!(written, MAX_PACED_CHUNKS_PER_PUMP);
        assert_eq!(replies.time_until_retry(), Some(Duration::ZERO));
    }

    #[test]
    fn two_owners_interleave_fairly_and_each_keeps_its_order() {
        let mut wire = Wire::unbounded();
        let a = (1..=3).map(|i| format!("A{i}")).collect();
        let b = (1..=3).map(|i| format!("B{i}")).collect();
        let (source_a, _) = Script::chunks(a);
        let (source_b, _) = Script::chunks(b);
        let _ = wire.handler.start_paced_replies(owner(1), source_a);
        let _ = wire.handler.start_paced_replies(owner(2), source_b);

        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Idle
        );

        let bodies: Vec<String> = wire.drain().iter().map(|b| body_of(b)).collect();
        assert_eq!(bodies, ["A1", "B1", "A2", "B2", "A3", "B3"]);
    }

    #[test]
    fn a_waiting_owner_does_not_hold_up_another() {
        let mut wire = Wire::unbounded();
        let (source_a, _) = Script::new(vec![Beat::Wait, Beat::Chunk("A1".into())]);
        let (source_b, _) = Script::chunks(vec!["B1".into(), "B2".into()]);
        let _ = wire.handler.start_paced_replies(owner(1), source_a);
        let _ = wire.handler.start_paced_replies(owner(2), source_b);

        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Idle
        );

        let bodies: Vec<String> = wire.drain().iter().map(|b| body_of(b)).collect();
        assert_eq!(bodies, ["B1", "A1", "B2"]);
    }

    #[test]
    fn text_left_in_the_buffer_by_a_waiting_step_is_discarded() {
        struct Sloppy(u8);
        impl PacedSource for Sloppy {
            fn next_chunk(&mut self, out: &mut String) -> PacedStep {
                self.0 += 1;
                match self.0 {
                    1 => {
                        out.push_str("junk");
                        PacedStep::Waiting
                    }
                    2 => {
                        out.push_str("ok");
                        PacedStep::Emitted
                    }
                    _ => PacedStep::Done,
                }
            }
        }
        let mut wire = Wire::unbounded();
        let _ = wire
            .handler
            .start_paced_replies(owner(1), Box::new(Sloppy(0)));

        // The waiting step ends the pump; the next one (after more input)
        // asks again.
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Idle
        );
        assert_eq!(wire.drain().len(), 0);
        let _ = wire.handler.pump_paced_replies(PumpTrigger::Timer);

        let bodies: Vec<String> = wire.drain().iter().map(|b| body_of(b)).collect();
        assert_eq!(bodies, ["ok"]);
    }

    #[test]
    fn cancel_drops_the_source_and_its_staged_chunk_and_the_owner_can_start_again() {
        let mut wire = Wire::bounded(REPLY_QUEUE_CAPACITY);
        let (source, dropped) = Script::chunks(numbered(20, 100_000));
        let _ = wire.handler.start_paced_replies(owner(1), source);
        let (other, _) = Script::chunks(vec!["B1".into()]);
        let _ = wire.handler.start_paced_replies(owner(2), other);
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Blocked
        );
        assert!(wire.handler.time_until_paced_retry().is_some());
        let _ = wire.drain();

        wire.handler.cancel_paced_replies(owner(1));
        assert!(dropped.load(Ordering::Relaxed), "the source was dropped");

        // Only the other owner remains, and the staged chunk of the first is
        // gone with it.
        let _ = wire.handler.pump_paced_replies(PumpTrigger::Timer);
        let bodies: Vec<String> = wire.drain().iter().map(|b| body_of(b)).collect();
        assert!(
            bodies.iter().all(|b| !b.starts_with('0')),
            "no chunk of the cancelled owner: {:?}",
            bodies.iter().map(String::len).collect::<Vec<_>>()
        );

        let (again, _) = Script::chunks(vec!["again".into()]);
        assert_eq!(
            wire.handler.start_paced_replies(owner(1), again),
            PacedStart::Started
        );
        let _ = wire.handler.pump_paced_replies(PumpTrigger::Timer);
        let bodies: Vec<String> = wire.drain().iter().map(|b| body_of(b)).collect();
        assert!(bodies.contains(&"again".to_owned()), "{bodies:?}");
        assert_eq!(wire.handler.time_until_paced_retry(), None);
    }

    #[test]
    fn start_is_refused_at_the_source_cap_and_for_a_busy_owner() {
        let mut replies = PacedReplies::new();
        for n in 0..u64::try_from(MAX_PACED_SOURCES).expect("fits") {
            assert_eq!(
                replies.start(owner(n), Box::new(AlwaysWaiting)),
                PacedStart::Started
            );
        }
        assert_eq!(replies.len(), MAX_PACED_SOURCES);
        assert_eq!(
            replies.start(owner(1_000), Box::new(AlwaysWaiting)),
            PacedStart::Full
        );
        assert_eq!(
            replies.start(owner(0), Box::new(AlwaysWaiting)),
            PacedStart::OwnerBusy,
            "an owner that already runs is busy even when the set is full"
        );
        assert_eq!(replies.len(), MAX_PACED_SOURCES);

        replies.cancel(owner(0));
        assert_eq!(
            replies.start(owner(1_000), Box::new(AlwaysWaiting)),
            PacedStart::Started
        );
    }

    #[test]
    fn a_busy_owner_keeps_its_original_source() {
        let mut wire = Wire::unbounded();
        let (first, _) = Script::chunks(vec!["first".into()]);
        let (second, second_dropped) = Script::chunks(vec!["second".into()]);
        let _ = wire.handler.start_paced_replies(owner(1), first);
        assert_eq!(
            wire.handler.start_paced_replies(owner(1), second),
            PacedStart::OwnerBusy
        );
        assert!(second_dropped.load(Ordering::Relaxed));

        let _ = wire.handler.pump_paced_replies(PumpTrigger::Timer);
        let bodies: Vec<String> = wire.drain().iter().map(|b| body_of(b)).collect();
        assert_eq!(bodies, ["first"]);
    }

    #[test]
    fn a_finished_source_frees_its_slot() {
        let mut wire = Wire::unbounded();
        let (source, dropped) = Script::chunks(vec!["only".into()]);
        let _ = wire.handler.start_paced_replies(owner(1), source);
        let _ = wire.handler.pump_paced_replies(PumpTrigger::Timer);
        assert!(dropped.load(Ordering::Relaxed));
        assert!(wire.handler.paced_replies.is_empty());
    }

    #[test]
    fn chunks_are_framed_as_osc_in_seven_and_eight_bit_mode() {
        for (mode, expected) in [
            (S8c1t::SevenBit, b"\x1b]5113;x\x1b\\".to_vec()),
            (S8c1t::EightBit, b"\x9d5113;x\x9c".to_vec()),
        ] {
            let mut wire = Wire::unbounded();
            wire.handler.set_s8c1t_mode(mode);
            let (source, _) = Script::chunks(vec!["5113;x".into()]);
            let _ = wire.handler.start_paced_replies(owner(1), source);
            let _ = wire.handler.pump_paced_replies(PumpTrigger::Timer);
            assert_eq!(wire.drain(), vec![expected]);
        }
    }

    #[test]
    fn a_reset_leaves_a_running_source_running() {
        for kind in [ResetKind::Hard, ResetKind::Soft] {
            let mut wire = Wire::unbounded();
            let (source, dropped) = Script::new(vec![Beat::Wait, Beat::Chunk("late".into())]);
            let _ = wire.handler.start_paced_replies(owner(1), source);
            let _ = wire.handler.pump_paced_replies(PumpTrigger::Timer);

            wire.handler.reset(kind);

            assert!(!dropped.load(Ordering::Relaxed), "{kind:?} dropped it");
            let _ = wire.handler.pump_paced_replies(PumpTrigger::Timer);
            let bodies: Vec<String> = wire.drain().iter().map(|b| body_of(b)).collect();
            assert_eq!(bodies, ["late"], "{kind:?}");
        }
    }

    #[test]
    fn a_closed_channel_drops_every_source() {
        let mut wire = Wire::unbounded();
        let (a, a_dropped) = Script::chunks(numbered(3, 0));
        let (b, b_dropped) = Script::chunks(numbered(3, 0));
        let _ = wire.handler.start_paced_replies(owner(1), a);
        let _ = wire.handler.start_paced_replies(owner(2), b);
        let Wire {
            mut handler, rx, ..
        } = wire;
        drop(rx);

        assert_eq!(
            handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Idle
        );

        assert!(a_dropped.load(Ordering::Relaxed));
        assert!(b_dropped.load(Ordering::Relaxed));
        assert!(handler.paced_replies.is_empty());
        assert_eq!(handler.time_until_paced_retry(), None);
        assert_eq!(handler.dropped_replies(), 0);
    }

    /// A source an owner can append to while it runs.
    #[derive(Default)]
    struct Queue {
        items: VecDeque<String>,
    }

    impl PacedSource for Queue {
        fn next_chunk(&mut self, out: &mut String) -> PacedStep {
            self.items.pop_front().map_or(PacedStep::Waiting, |item| {
                out.push_str(&item);
                PacedStep::Emitted
            })
        }
    }

    fn push(handler: &mut TerminalHandler, who: ProtocolOwner, item: &str) {
        handler
            .paced_source_mut::<Queue>(who)
            .expect("a running queue")
            .items
            .push_back(item.to_owned());
    }

    #[test]
    fn work_added_to_a_running_source_follows_what_it_already_produced() {
        let mut wire = Wire::unbounded();
        let mut queue = Queue::default();
        queue.items.push_back("a".into());
        let _ = wire.handler.start_paced_replies(owner(1), Box::new(queue));

        // The source has emitted "a" and is now waiting.
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Idle
        );
        push(&mut wire.handler, owner(1), "b");
        push(&mut wire.handler, owner(1), "c");
        assert_eq!(wire.rx.len(), 1, "adding work pumps nothing");
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Idle
        );

        let bodies: Vec<String> = wire.drain().iter().map(|b| body_of(b)).collect();
        assert_eq!(bodies, ["a", "b", "c"]);
    }

    #[test]
    fn work_added_while_a_chunk_is_staged_comes_after_the_staged_chunk() {
        let mut wire = Wire::bounded(2);
        let mut queue = Queue::default();
        for item in ["0", "1", "2"] {
            queue.items.push_back(item.into());
        }
        let _ = wire.handler.start_paced_replies(owner(1), Box::new(queue));

        // "0" and "1" fit; "2" is staged.
        assert_eq!(
            wire.handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Blocked
        );
        push(&mut wire.handler, owner(1), "3");

        let mut bodies: Vec<String> = Vec::new();
        for _ in 0..4 {
            bodies.extend(wire.drain().iter().map(|b| body_of(b)));
            let _ = wire.handler.pump_paced_replies(PumpTrigger::Timer);
        }
        bodies.extend(wire.drain().iter().map(|b| body_of(b)));
        assert_eq!(bodies, ["0", "1", "2", "3"]);
        assert_eq!(wire.handler.dropped_replies(), 0);
    }

    #[test]
    fn source_mut_is_none_without_a_source_or_for_another_type() {
        let mut wire = Wire::unbounded();
        assert!(wire.handler.paced_source_mut::<Queue>(owner(1)).is_none());

        let _ = wire
            .handler
            .start_paced_replies(owner(1), Box::new(AlwaysWaiting));
        let _ = wire
            .handler
            .start_paced_replies(owner(2), Box::new(Queue::default()));
        assert!(
            wire.handler.paced_source_mut::<Queue>(owner(1)).is_none(),
            "owner 1 runs a different type"
        );
        assert!(wire.handler.paced_source_mut::<Queue>(owner(2)).is_some());
        assert!(
            wire.handler
                .paced_source_mut::<AlwaysWaiting>(owner(2))
                .is_none()
        );
        assert!(wire.handler.paced_source_mut::<Queue>(owner(3)).is_none());
    }

    #[test]
    fn a_handler_without_a_channel_drops_its_sources() {
        let mut handler = TerminalHandler::new(80, 24);
        let (source, dropped) = Script::chunks(numbered(2, 0));
        let _ = handler.start_paced_replies(owner(1), source);

        assert_eq!(
            handler.pump_paced_replies(PumpTrigger::Timer),
            PacedProgress::Idle
        );

        assert!(dropped.load(Ordering::Relaxed));
    }
}
