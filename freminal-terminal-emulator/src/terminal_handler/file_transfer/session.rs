// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! One file-transfer session: its identity, its state machine, and the paced
//! source that carries every reply it sends.
//!
//! A session is the unit the client names with `id`. It lives from the
//! `send` or `receive` command that starts it until a `cancel`, a `finish`, a
//! refusal or a protocol violation ends it. Its replies are not written
//! straight to the PTY queue, which drops what does not fit: the client waits
//! for `OK`, `PROGRESS` and `CANCELED`, so each session owns a
//! [`SessionReplies`] source that the handler pumps without dropping a chunk.

use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    time::Instant,
};

use freminal_common::buffer_states::{
    consent::ConsentId,
    file_transfer::{
        FtAction, FtCommand, FtDataEnd, FtError, FtName, FtQuiet, FtReply, FtStatus,
        FtTransmission, MAX_FT_DATA_BYTES, SafeString,
    },
};

#[cfg(any(test, feature = "test-utils"))]
use super::work_meter::WorkMeter;
use super::{
    FT_IDLE_EXPIRY, MAX_FT_RESOLVED_PER_PUMP,
    budget::{BudgetHold, ByteBudget},
    fs_read::{Listing, ListingLimits, ResolvedRequest, look_at_request},
    fs_write::DestinationRoot,
    receive::{
        DataJob, DataRequests, DataStep, ListingJob, ListingStep, SignatureIntake, plan_data,
        refusal,
    },
    reply_cap::{QueuedReplyCap, RepliesFull},
    rsync::{MAX_FT_RSYNC_STREAM_BYTES, Progress, SignatureWriter},
    send::{SendTransfer, resolve_root},
    send_rsync::RsyncBasis,
};
use crate::terminal_handler::{PacedSource, PacedStep, SessionKey};

/// Which way the files move, named from the terminal's side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtDirection {
    /// The client sends files; the terminal writes them locally.
    Send,
    /// The client asks for local files; the terminal reads them.
    Receive,
}

/// One path a receive session asked for, as the client named it.
///
/// An invalid name is kept so a later step can answer it with the error for
/// its `fid`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtReceiveSpec {
    /// The client's id for the spec.
    pub file_id: SafeString,
    /// The requested path.
    pub name: FtName,
    /// What the name resolved to and what was there when the user was asked
    /// (or, for a client that skips the prompt, when the session was
    /// accepted). `None` until then, and for a name that is absent or invalid.
    pub resolved: Option<ResolvedRequest>,
}

/// Where a session is in its life.
#[derive(Debug)]
pub enum SessionState {
    /// A receive session collecting the `file` commands that name its paths.
    CollectingSpecs {
        /// How many `file` commands the `receive` command announced.
        expected: usize,
        /// The ones that have arrived.
        specs: Vec<FtReceiveSpec>,
    },
    /// A receive session that has every path it announced and is looking at
    /// them, a few at a time, before the user is asked. The client hears
    /// nothing meanwhile.
    Resolving {
        /// The paths; those before `done` have been looked at.
        specs: Vec<FtReceiveSpec>,
        /// How many have been looked at.
        done: usize,
    },
    /// The user has been asked and has not answered.
    AwaitingConsent {
        /// The pending request, withdrawn if the session ends first.
        consent: ConsentId,
        /// The paths a receive session asked for; empty for a send session.
        specs: Vec<FtReceiveSpec>,
    },
    /// A receive session the user agreed to, and which was told `OK`.
    Accepted {
        /// The paths the session asked for.
        specs: Vec<FtReceiveSpec>,
    },
    /// A send session the user agreed to, and which was told `OK`: the files
    /// it is receiving.
    Sending(Box<SendTransfer>),
}

/// Whether a resolving session has paths left to look at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveWork {
    /// Paths are left: the next batch is due at once.
    Pending,
    /// Nothing left to look at.
    Idle,
}

/// Whether the user is asked before the session is accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptRule {
    /// The user is asked.
    AskUser,
    /// The client proved it knows the configured password, so nobody is asked.
    Bypassed,
}

/// A live session.
#[derive(Debug)]
pub struct Session {
    /// Key of this session's consent request and reply source.
    pub key: SessionKey,
    /// The client's id for the session.
    pub id: SafeString,
    /// Which way the files move.
    pub direction: FtDirection,
    /// How much the client wants to hear back, from the command that started
    /// the session.
    pub quiet: FtQuiet,
    /// Where the session is.
    pub state: SessionState,
    /// Whether the user is asked. A receive session needs this once its paths
    /// have all arrived.
    pub prompt: PromptRule,
    /// When the session last had a command from the client, or a reply or
    /// work from the terminal.
    last_activity: Instant,
    /// Where the session's send transfer counts its work, when the terminal
    /// keeps count.
    #[cfg(any(test, feature = "test-utils"))]
    work: Option<WorkMeter>,
}

/// What the handler must do after a command has been applied to a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStep {
    /// Nothing more.
    Stay,
    /// A receive session has every path it announced: ask the user.
    SpecsComplete,
    /// A command for the files a send session is receiving: the handler
    /// applies it to them.
    SendCommand,
    /// An accepted receive session asked for the data of a listed file: the
    /// handler hands the request to the session's reply source.
    DataRequest,
    /// An accepted receive session sent a packet of the signature that goes
    /// with a delta it asked for: the handler hands it to the session's reply
    /// source.
    SignaturePacket,
    /// The command broke the protocol: answer with an error and end the
    /// session.
    Violation,
    /// End the session without a reply.
    Abandon,
}

impl Session {
    /// A session that starts at `now`, the moment its start command arrived.
    #[must_use]
    pub const fn new(
        key: SessionKey,
        id: SafeString,
        direction: FtDirection,
        quiet: FtQuiet,
        state: SessionState,
        prompt: PromptRule,
        now: Instant,
    ) -> Self {
        Self {
            key,
            id,
            direction,
            quiet,
            state,
            prompt,
            last_activity: now,
            #[cfg(any(test, feature = "test-utils"))]
            work: None,
        }
    }

    /// The session, counting the work of its send transfer into `work`.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn with_work_meter(mut self, work: WorkMeter) -> Self {
        self.work = Some(work);
        self
    }

    /// Note that the session was active at `now`: the client sent a command,
    /// or the terminal produced a reply or did work for it. Never moves the
    /// activity time backwards, so a stale reading of the clock cannot make a
    /// live session look older.
    pub fn touch(&mut self, now: Instant) {
        self.last_activity = self.last_activity.max(now);
    }

    /// Whether the session has been idle, with neither the client nor the
    /// terminal active, for longer than [`FT_IDLE_EXPIRY`] as of `now`. Exactly [`FT_IDLE_EXPIRY`] is not yet too long.
    #[must_use]
    pub fn is_idle_past_expiry(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_activity) > FT_IDLE_EXPIRY
    }

    /// Apply a command that is neither a start, a `cancel` nor a `status`.
    ///
    /// Before the user has agreed, a send session drops on any command and a
    /// receive session accepts only the `file` commands it announced; anything
    /// else is a violation. Once a send session is accepted its file commands
    /// go to the handler; an accepted receive session answers a `file` command
    /// as a request for data and its `data` and `end_data` commands as the
    /// signature of a delta it asked for; its other commands are ignored.
    pub fn on_command(&mut self, command: &FtCommand) -> SessionStep {
        match (&mut self.state, self.direction) {
            (SessionState::Sending(_), _) => match command.action {
                FtAction::File | FtAction::Data | FtAction::EndData | FtAction::Finish => {
                    SessionStep::SendCommand
                }
                FtAction::Send | FtAction::Receive | FtAction::Cancel | FtAction::Status => {
                    SessionStep::Stay
                }
            },
            (SessionState::Accepted { .. }, _) => match command.action {
                FtAction::Finish => SessionStep::Abandon,
                FtAction::File => SessionStep::DataRequest,
                FtAction::Data | FtAction::EndData => SessionStep::SignaturePacket,
                FtAction::Send | FtAction::Receive | FtAction::Cancel | FtAction::Status => {
                    SessionStep::Stay
                }
            },
            // A client that talks before the terminal has said `OK` is
            // dropped without a word.
            (_, FtDirection::Send) => SessionStep::Abandon,
            (
                SessionState::Resolving { .. } | SessionState::AwaitingConsent { .. },
                FtDirection::Receive,
            ) => SessionStep::Violation,
            (SessionState::CollectingSpecs { expected, specs }, FtDirection::Receive) => {
                if command.action != FtAction::File {
                    return SessionStep::Violation;
                }
                let Some(file_id) = command.file_id.as_ref() else {
                    tracing::debug!("OSC 5113 file command without a file id; ignored");
                    return SessionStep::Stay;
                };
                specs.push(FtReceiveSpec {
                    file_id: file_id.clone(),
                    name: command.name.clone(),
                    resolved: None,
                });
                if specs.len() >= *expected {
                    SessionStep::SpecsComplete
                } else {
                    SessionStep::Stay
                }
            }
        }
    }

    /// Move the paths a receive session collected out of its state.
    pub fn take_specs(&mut self) -> Vec<FtReceiveSpec> {
        match &mut self.state {
            SessionState::CollectingSpecs { specs, .. }
            | SessionState::Resolving { specs, .. }
            | SessionState::AwaitingConsent { specs, .. }
            | SessionState::Accepted { specs } => std::mem::take(specs),
            SessionState::Sending(_) => Vec::new(),
        }
    }

    /// A receive session has every path it announced: start looking at them.
    pub fn begin_resolving(&mut self) {
        let specs = self.take_specs();
        self.state = SessionState::Resolving { specs, done: 0 };
    }

    /// Look at the next [`MAX_FT_RESOLVED_PER_PUMP`] paths of a session that
    /// is resolving against `root`, as the listing will, and record what is
    /// there. The listing later refuses a path that is something else by
    /// then. [`ResolveWork::Idle`] when every path has been looked at, or the
    /// session is not resolving.
    pub fn resolve_batch(&mut self, root: Option<&DestinationRoot>) -> ResolveWork {
        let SessionState::Resolving { specs, done } = &mut self.state else {
            return ResolveWork::Idle;
        };
        let end = done
            .saturating_add(MAX_FT_RESOLVED_PER_PUMP)
            .min(specs.len());
        if let Some(batch) = specs.get_mut(*done..end) {
            for spec in batch {
                spec.resolved = look_at_request(&spec.name, root);
            }
        }
        *done = end;
        if end >= specs.len() {
            ResolveWork::Idle
        } else {
            ResolveWork::Pending
        }
    }

    /// Whether the session is still looking at the paths it was asked for.
    #[must_use]
    pub const fn is_resolving(&self) -> bool {
        matches!(self.state, SessionState::Resolving { .. })
    }

    /// Whether the session is waiting for the user's answer.
    #[must_use]
    pub const fn is_awaiting_consent(&self) -> bool {
        matches!(self.state, SessionState::AwaitingConsent { .. })
    }

    /// The user agreed: the session moves to [`SessionState::Accepted`], or,
    /// for a send session, starts receiving files below `fixed_root` (or home,
    /// when there is none).
    pub fn accept(&mut self, fixed_root: Option<&DestinationRoot>) {
        self.state = match self.direction {
            FtDirection::Send => {
                let transfer = SendTransfer::new(resolve_root(fixed_root));
                #[cfg(any(test, feature = "test-utils"))]
                let transfer = match &self.work {
                    Some(work) => transfer.with_work_meter(work.clone()),
                    None => transfer,
                };
                SessionState::Sending(Box::new(transfer))
            }
            FtDirection::Receive => SessionState::Accepted {
                specs: self.take_specs(),
            },
        };
    }

    /// The listing an accepted receive session owes its client: the paths it
    /// asked for, taken out of the session. `None` for any other session.
    ///
    /// `root` is where `~` and relative names start, and `limits` are the caps
    /// the listing is held to, `hold` drawing its path text from the pane's
    /// budget.
    pub fn take_listing_job(
        &mut self,
        root: Option<DestinationRoot>,
        limits: ListingLimits,
        hold: BudgetHold,
    ) -> Option<ListingJob> {
        if self.direction != FtDirection::Receive
            || !matches!(self.state, SessionState::Accepted { .. })
        {
            return None;
        }
        Some(ListingJob::new(
            self.id.clone(),
            self.quiet,
            self.take_specs(),
            root,
            limits,
            hold,
        ))
    }
}

/// Whether a [`SessionReplies`] source can still be given replies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplyIntake {
    /// The session is live and may queue more.
    Open,
    /// The session is over: what is queued still goes out, then the source
    /// ends.
    Closed,
}

/// The signature of one file's existing destination, to be streamed to the
/// client so it can send only what changed.
///
/// The job holds no file: the basis is opened when the job reaches the front
/// of its session's replies, so a transfer that announces many files holds no
/// descriptors for the signatures still waiting their turn.
#[derive(Debug)]
pub struct SignatureJob {
    id: SafeString,
    fid: SafeString,
    basis: RsyncBasis,
}

impl SignatureJob {
    /// The signature of `basis`, for file `fid` of session `id`.
    #[must_use]
    pub const fn new(id: SafeString, fid: SafeString, basis: RsyncBasis) -> Self {
        Self { id, fid, basis }
    }
}

/// A signature that is being streamed: the open basis and what has been
/// computed and not yet sent.
struct SignatureStream {
    id: SafeString,
    fid: SafeString,
    writer: SignatureWriter<File>,
    /// Entries computed but not yet sent: at most one packet and one batch of
    /// whole entries more.
    pending: Vec<u8>,
    progress: Progress,
    /// How much of the file had been read when the stream last yielded.
    yield_mark: u64,
}

impl std::fmt::Debug for SignatureStream {
    /// Names nothing from the stream: a signature describes a local file.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignatureStream")
            .field("pending", &self.pending.len())
            .field("progress", &self.progress)
            .finish_non_exhaustive()
    }
}

impl SignatureStream {
    /// How much of the file has been read so far.
    #[cfg(any(test, feature = "test-utils"))]
    const fn work(&self) -> u64 {
        self.writer.input_read()
    }

    /// Open the basis of `job` and begin its signature.
    ///
    /// A basis that is no longer the file the client was told about, or that
    /// cannot be read, is [`FtError::ReadFailed`].
    fn open(job: SignatureJob) -> Result<Self, FtError> {
        let file = job.basis.open(FtError::ReadFailed)?;
        let writer =
            SignatureWriter::new(file, job.basis.block_size()).map_err(|_| FtError::ReadFailed)?;
        Ok(Self {
            id: job.id,
            fid: job.fid,
            writer,
            pending: Vec::new(),
            progress: Progress::More,
            yield_mark: 0,
        })
    }

    /// The next packet of at most [`MAX_FT_DATA_BYTES`] bytes and whether it
    /// is the last. A read failure is [`FtError::ReadFailed`].
    ///
    /// Whole entries are computed until more than a packet is held (or the
    /// file ends), so the last packet is known to be the last and the
    /// signature never ends in an empty packet.
    ///
    /// Reading and hashing the file is the cost of a packet, and it does not
    /// shrink with the packet, so once about [`SIGNATURE_INPUT_PER_YIELD`]
    /// bytes of the file have been read since the last yield and the packet is
    /// still not complete, this gives [`SignatureStep::Yield`] instead.
    fn next_packet(&mut self) -> Result<SignatureStep, FtError> {
        while self.pending.len() <= MAX_FT_DATA_BYTES && self.progress == Progress::More {
            let used = self.writer.input_read().saturating_sub(self.yield_mark);
            if used >= SIGNATURE_INPUT_PER_YIELD {
                self.yield_mark = self.writer.input_read();
                return Ok(SignatureStep::Yield);
            }
            self.progress = self
                .writer
                .fill_within(
                    &mut self.pending,
                    MAX_FT_DATA_BYTES,
                    SIGNATURE_INPUT_PER_YIELD - used,
                )
                .map_err(|error| {
                    tracing::debug!("OSC 5113 rsync: signature read failed: {error}");
                    FtError::ReadFailed
                })?;
        }
        let (chunk, end) = if self.pending.len() <= MAX_FT_DATA_BYTES {
            (std::mem::take(&mut self.pending), FtDataEnd::Last)
        } else {
            let rest = self.pending.split_off(MAX_FT_DATA_BYTES);
            (std::mem::replace(&mut self.pending, rest), FtDataEnd::More)
        };
        Ok(SignatureStep::Packet(
            FtReply::Data {
                id: self.id.clone(),
                file_id: self.fid.clone(),
                chunk,
                end,
            },
            end,
        ))
    }
}

/// What asking a [`SignatureStream`] for its next packet came to.
enum SignatureStep {
    /// A packet, and whether it ends the signature.
    Packet(FtReply, FtDataEnd),
    /// The stream has done its share of reading for now.
    Yield,
}

/// About how many bytes of the old file a signature reads and hashes before it
/// yields its turn in the pump. A signature entry is twenty bytes whatever the
/// block size, so the pump's bound on output bytes does not limit this work.
const SIGNATURE_INPUT_PER_YIELD: u64 = 1 << 20;

/// A reply queued in answer to a client command, with the bytes it was charged
/// against the session's cap, so what is released when it is taken is what was
/// charged when it was pushed.
#[derive(Debug)]
struct QueuedReply {
    reply: FtReply,
    bytes: usize,
}

/// Whether a [`SessionReplies`] source still takes replies. Once one has been
/// refused for want of room, none after it is taken, so a smaller reply cannot
/// slip in behind the one that was lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplyRoom {
    /// Replies are taken while the caps allow.
    Available,
    /// A reply was refused: the session is being ended.
    Overflowed,
}

/// The bytes `reply` writes, as the pump will serialise it.
fn encoded_len(reply: &FtReply) -> usize {
    let mut text = String::new();
    reply.serialize_into(&mut text);
    text.len()
}

/// Whether `new` supersedes `queued`: both are `PROGRESS` for the same file of
/// the same session. The size they carry is cumulative, so the later one says
/// all the earlier one did.
fn supersedes(queued: &FtReply, new: &FtReply) -> bool {
    /// The session and file a `PROGRESS` is about.
    const fn progress_of(reply: &FtReply) -> Option<(&SafeString, &SafeString)> {
        match reply {
            FtReply::Status {
                id,
                file_id: Some(file),
                status: FtStatus::Progress,
                ..
            } => Some((id, file)),
            _ => None,
        }
    }
    progress_of(queued).is_some() && progress_of(queued) == progress_of(new)
}

/// One thing a session has to say: a status, the signature of a file, the
/// listing of the paths a receive session asked for, or the data of one of
/// them.
#[derive(Debug)]
enum ReplyItem {
    /// A reply that is ready.
    Reply(QueuedReply),
    /// A signature that has not been started.
    Waiting(SignatureJob),
    /// A signature that is being streamed.
    Streaming(Box<SignatureStream>),
    /// A listing that is being gathered and sent.
    Listing(Box<ListingJob>),
    /// A file's data, waiting its turn or being sent.
    Data(Box<DataJob>),
}

/// The replies one session has queued, as a paced source.
///
/// Replies leave in the order they were queued. A signature job queued among
/// them is a run of data packets that takes its place in that order: what is
/// queued after it waits until its last packet is out, and the packets
/// themselves are produced only as the writer takes them, so a client that is
/// slow to read holds the signature back instead of the signature piling up in
/// memory. A listing job and a data job are queued the same way, so the files
/// a client asks for are sent one at a time, in the order it asked. After
/// [`Self::close`] the
/// source finishes once the queue is empty, so a final `CANCELED` or error is
/// still delivered after the session itself is gone.
#[derive(Debug)]
pub struct SessionReplies {
    queue: VecDeque<ReplyItem>,
    intake: ReplyIntake,
    /// What the session's last finished listing found, kept so the session can
    /// check later requests against it.
    listing: Option<Listing>,
    /// The ids the client has asked for data under.
    data_requests: DataRequests,
    /// Bytes of signature the session's data jobs hold in memory, from the
    /// first packet of each until the job ends, taken from the pane's
    /// signature budget. A signature is held until its delta has been sent,
    /// and any number may be waiting at once across all of the pane's
    /// sessions, so the total is capped like one. Whatever the session still
    /// holds goes back when the source is dropped.
    signature: BudgetHold,
    /// Where each queued data job is, by its `fid`, as a count from the first
    /// item ever queued (see [`Self::taken`]). A packet of a signature finds
    /// its job here instead of scanning a queue that may hold thousands.
    data_slots: HashMap<SafeString, u64>,
    /// How many items have been taken off the front and not put back. A
    /// slot minus this is the item's place in `queue`, which stays right as
    /// the front is taken and put back.
    taken: u64,
    /// The replies queued in answer to client commands, and what they write:
    /// charged by [`Self::push`] and released when the pump takes one.
    queued: QueuedReplyCap,
    /// Whether a reply has been refused for want of room.
    room: ReplyRoom,
    /// Where the jobs queued here count their work.
    #[cfg(any(test, feature = "test-utils"))]
    work: WorkMeter,
}

impl SessionReplies {
    /// An empty, open source.
    #[must_use]
    pub fn new() -> Self {
        Self::with_signature_budget(&ByteBudget::new(MAX_FT_RSYNC_STREAM_BYTES))
    }

    /// An empty, open source whose signatures are taken from `budget`, which
    /// the pane's other sessions share.
    #[must_use]
    pub fn with_signature_budget(budget: &ByteBudget) -> Self {
        Self {
            queue: VecDeque::new(),
            intake: ReplyIntake::Open,
            listing: None,
            data_requests: DataRequests::default(),
            signature: budget.hold(),
            data_slots: HashMap::new(),
            taken: 0,
            queued: QueuedReplyCap::default(),
            room: ReplyRoom::Available,
            #[cfg(any(test, feature = "test-utils"))]
            work: WorkMeter::default(),
        }
    }

    /// The source, counting the work of the jobs queued here into `work`.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn with_work_meter(mut self, work: WorkMeter) -> Self {
        self.work = work;
        self
    }

    /// How many replies queued for client commands the source holds, and the
    /// bytes they write.
    #[cfg(test)]
    pub(super) const fn queued_replies(&self) -> (usize, usize) {
        self.queued.totals()
    }

    /// Take the item at the front of the queue.
    fn take_front(&mut self) -> Option<ReplyItem> {
        let item = self.queue.pop_front()?;
        self.taken = self.taken.saturating_add(1);
        Some(item)
    }

    /// Put back at the front an item [`Self::take_front`] took, or the item
    /// that stands in for it.
    fn put_front(&mut self, item: ReplyItem) {
        self.queue.push_front(item);
        self.taken = self.taken.saturating_sub(1);
    }

    /// Queue the data `job` for `fid` behind everything already queued.
    fn push_data(&mut self, fid: &SafeString, job: DataJob) {
        let slot = self
            .taken
            .saturating_add(u64::try_from(self.queue.len()).unwrap_or(u64::MAX));
        self.data_slots.insert(fid.clone(), slot);
        self.queue.push_back(ReplyItem::Data(Box::new(job)));
    }

    /// The queued data job collecting a signature for `fid`, if any.
    fn collecting_job(&mut self, fid: &SafeString) -> Option<&mut DataJob> {
        let slot = self.data_slots.get(fid).copied()?;
        let place = slot
            .checked_sub(self.taken)
            .and_then(|place| usize::try_from(place).ok());
        let Some(place) = place else {
            // The job has left the queue.
            self.data_slots.remove(fid);
            return None;
        };
        match self.queue.get_mut(place) {
            Some(ReplyItem::Data(job)) if job.is_collecting(fid) => Some(job),
            _ => None,
        }
    }

    /// Queue `reply` behind everything already queued.
    ///
    /// A `PROGRESS` for the file whose `PROGRESS` is the last item replaces it
    /// instead of following it. A reply that would take the session over
    /// [`MAX_QUEUED_REPLIES`](super::reply_cap::MAX_QUEUED_REPLIES) or
    /// [`MAX_QUEUED_REPLY_BYTES`](super::reply_cap::MAX_QUEUED_REPLY_BYTES) is
    /// not queued and the source takes no more: the caller ends the session,
    /// with no reply, as for an idle one. What is queued still goes out.
    ///
    /// # Errors
    ///
    /// [`RepliesFull`] when the reply was not queued.
    pub fn push(&mut self, reply: FtReply) -> Result<(), RepliesFull> {
        if self.room == ReplyRoom::Overflowed {
            return Err(RepliesFull);
        }
        let bytes = encoded_len(&reply);
        let charged = match self.queue.back_mut() {
            Some(ReplyItem::Reply(last)) if supersedes(&last.reply, &reply) => {
                let charged = self.queued.replace(last.bytes, bytes);
                if charged.is_ok() {
                    *last = QueuedReply { reply, bytes };
                }
                charged
            }
            _ => {
                let charged = self.queued.charge(bytes);
                if charged.is_ok() {
                    self.queue
                        .push_back(ReplyItem::Reply(QueuedReply { reply, bytes }));
                }
                charged
            }
        };
        if charged.is_err() {
            self.room = ReplyRoom::Overflowed;
            tracing::debug!("OSC 5113 too many replies queued; session ends");
        }
        charged
    }

    /// Queue the signature `job` behind everything already queued.
    pub fn push_signature(&mut self, job: SignatureJob) {
        self.queue.push_back(ReplyItem::Waiting(job));
    }

    /// Queue the listing `job` behind everything already queued.
    pub fn push_listing(&mut self, job: ListingJob) {
        self.queue.push_back(ReplyItem::Listing(Box::new(job)));
    }

    /// Take a request for the data of a listed file, from `command`, for
    /// session `id` whose client wants `quiet` replies.
    ///
    /// The file's job is queued behind everything already queued. A request
    /// that is refused is answered with an error for its `fid` (unless `q`
    /// hides errors) in the same place in the order. A command with no `fid`
    /// names nothing to answer and is ignored.
    ///
    /// # Errors
    ///
    /// [`RepliesFull`] when the refusal could not be queued (see
    /// [`Self::push`]).
    pub fn request_data(
        &mut self,
        id: &SafeString,
        quiet: FtQuiet,
        command: &FtCommand,
    ) -> Result<(), RepliesFull> {
        let Some(fid) = command.file_id.as_ref() else {
            tracing::debug!("OSC 5113 data request without a file id; ignored");
            return Ok(());
        };
        let planned = self
            .data_requests
            .admit(fid)
            .and_then(|()| plan_data(self.listing.as_ref(), command));
        match planned {
            Ok(position) => {
                let job = match command.transmission {
                    FtTransmission::Simple => DataJob::new(
                        id.clone(),
                        fid.clone(),
                        quiet,
                        position,
                        command.compression,
                    ),
                    FtTransmission::Rsync => DataJob::awaiting_signature(
                        id.clone(),
                        fid.clone(),
                        quiet,
                        position,
                        command.compression,
                        self.signature.cap(),
                    ),
                };
                self.push_data(fid, job);
                Ok(())
            }
            Err(error) => {
                tracing::debug!("OSC 5113 data request refused");
                refusal(id, fid, quiet, error).map_or(Ok(()), |reply| self.push(reply))
            }
        }
    }

    /// Take a packet of the signature of a delta the client asked for: a
    /// `data` or `end_data` command, whichever place in the queue its job is
    /// in. A packet for a `fid` that is not waiting for a signature is
    /// ignored.
    pub fn signature_packet(&mut self, command: &FtCommand) {
        let Some(fid) = command.file_id.as_ref() else {
            tracing::debug!("OSC 5113 data without a file id for a receive session; ignored");
            return;
        };
        let end = match command.action {
            FtAction::EndData => FtDataEnd::Last,
            _ => FtDataEnd::More,
        };
        // The room is the pane's: what its other sessions hold is gone from it.
        let room = self.signature.room();
        let Some(job) = self.collecting_job(fid) else {
            tracing::debug!("OSC 5113 data for a file that is not waiting for a signature");
            return;
        };
        let before = job.signature_held();
        let intake = job.take_signature(&command.data, end, room);
        let after = job.signature_held();
        // The job took no more than `room`, so the charge fits.
        self.signature.release(before);
        self.signature.charge(after);
        if intake == SignatureIntake::Refused {
            tracing::debug!("OSC 5113 a signature was refused");
        }
    }

    /// Drop every signature, started or not, closing the file of the one being
    /// streamed, every data job (with the signature it was collecting or
    /// holding), and every listing that has not finished. Replies already
    /// queued are kept, in order. What the session held of the pane's budgets
    /// goes back: the signatures and the finished listing, which nothing can
    /// ask about once the data jobs are gone.
    pub fn drop_jobs(&mut self) {
        self.queue
            .retain(|item| matches!(item, ReplyItem::Reply(_)));
        self.data_slots.clear();
        self.signature.release_all();
        self.listing = None;
    }

    /// Accept no more work: the source ends once its queue drains.
    pub const fn close(&mut self) {
        self.intake = ReplyIntake::Closed;
    }

    /// A data job has ended: the session no longer holds its signature.
    fn release_signature(&mut self, job: &DataJob) {
        self.signature.release(job.signature_held());
    }

    /// The next reply of a signature, which was taken off the front of the
    /// queue: the packet it produces, with the signature put back at the front
    /// when it has more.
    ///
    /// A basis that cannot be opened, or a read that fails, ends the signature
    /// with an error for its file; the client hears of it in place of the
    /// packets that will not come.
    fn signature_reply(
        &mut self,
        stream: Result<SignatureStream, FtError>,
        id: SafeString,
        fid: SafeString,
    ) -> Option<FtReply> {
        #[cfg(any(test, feature = "test-utils"))]
        let work = self.work.clone();
        let step = stream.and_then(|mut stream| {
            #[cfg(any(test, feature = "test-utils"))]
            let before = stream.work();
            let next = stream.next_packet();
            #[cfg(any(test, feature = "test-utils"))]
            work.add_bytes(stream.work().saturating_sub(before));
            next.map(|step| (stream, step))
        });
        match step {
            Ok((stream, SignatureStep::Packet(reply, FtDataEnd::More))) => {
                self.put_front(ReplyItem::Streaming(Box::new(stream)));
                Some(reply)
            }
            Ok((_, SignatureStep::Packet(reply, FtDataEnd::Last))) => Some(reply),
            Ok((stream, SignatureStep::Yield)) => {
                self.put_front(ReplyItem::Streaming(Box::new(stream)));
                None
            }
            Err(error) => Some(FtReply::Status {
                id,
                file_id: Some(fid),
                status: FtStatus::Error(error),
                size: None,
                transmission: None,
                name: None,
            }),
        }
    }
}

impl Default for SessionReplies {
    fn default() -> Self {
        Self::new()
    }
}

/// How many data requests that end without a reply one pump may get through
/// before it yields. Each can cost an open and a stat (a receive that asks for
/// deltas opens the old file), and a client may queue thousands of them, so an
/// unbounded run would hold the PTY thread for all of them at once. 64 keeps a
/// pump to about a hundred filesystem calls, the same order as one step of a
/// listing, and costs a long run only one extra pump per 64 requests.
const MAX_SILENT_STEPS_PER_PUMP: usize = 64;

impl PacedSource for SessionReplies {
    fn next_chunk(&mut self, out: &mut String) -> PacedStep {
        let mut silent_steps = 0_usize;
        loop {
            let reply = match self.take_front() {
                Some(ReplyItem::Reply(queued)) => {
                    self.queued.release(queued.bytes);
                    queued.reply
                }
                Some(ReplyItem::Waiting(job)) => {
                    let (id, fid) = (job.id.clone(), job.fid.clone());
                    match self.signature_reply(SignatureStream::open(job), id, fid) {
                        Some(reply) => reply,
                        None => return PacedStep::Yielded,
                    }
                }
                Some(ReplyItem::Streaming(stream)) => {
                    let (id, fid) = (stream.id.clone(), stream.fid.clone());
                    match self.signature_reply(Ok(*stream), id, fid) {
                        Some(reply) => reply,
                        None => return PacedStep::Yielded,
                    }
                }
                Some(ReplyItem::Listing(mut job)) => {
                    #[cfg(any(test, feature = "test-utils"))]
                    let before = job.steps();
                    let step = job.step();
                    #[cfg(any(test, feature = "test-utils"))]
                    self.work
                        .add_listing_steps(job.steps().saturating_sub(before));
                    match step {
                        ListingStep::Reply(reply) => {
                            self.put_front(ReplyItem::Listing(job));
                            reply
                        }
                        ListingStep::Yield => {
                            self.put_front(ReplyItem::Listing(job));
                            return PacedStep::Yielded;
                        }
                        // What follows the listing in the queue goes next.
                        ListingStep::Finished(listing) => {
                            self.listing = Some(listing);
                            continue;
                        }
                    }
                }
                Some(ReplyItem::Data(mut job)) => {
                    #[cfg(any(test, feature = "test-utils"))]
                    let before = job.work();
                    let step = job.step(self.listing.as_ref());
                    #[cfg(any(test, feature = "test-utils"))]
                    self.work.add_bytes(job.work().saturating_sub(before));
                    match step {
                        DataStep::Reply(reply) => {
                            self.put_front(ReplyItem::Data(job));
                            reply
                        }
                        DataStep::Last(reply) => {
                            self.release_signature(&job);
                            reply
                        }
                        DataStep::Yield => {
                            self.put_front(ReplyItem::Data(job));
                            return PacedStep::Yielded;
                        }
                        // The front job lacks its signature, so what is behind it
                        // waits: files go out one at a time, in order.
                        DataStep::Pending => {
                            self.put_front(ReplyItem::Data(job));
                            return PacedStep::Waiting;
                        }
                        DataStep::Silent => {
                            self.release_signature(&job);
                            silent_steps = silent_steps.saturating_add(1);
                            if silent_steps >= MAX_SILENT_STEPS_PER_PUMP {
                                // The queue holds what is left and the job is
                                // gone, so the next pump carries on from here.
                                return PacedStep::Yielded;
                            }
                            continue;
                        }
                    }
                }
                None => {
                    return match self.intake {
                        ReplyIntake::Open => PacedStep::Waiting,
                        ReplyIntake::Closed => PacedStep::Done,
                    };
                }
            };
            reply.serialize_into(out);
            return PacedStep::Emitted;
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::terminal_handler::file_transfer::rsync::default_block_size;

    /// How much of the file the front signature has read, `0` when none is
    /// streaming.
    fn input_read(replies: &SessionReplies) -> u64 {
        match replies.queue.front() {
            Some(ReplyItem::Streaming(stream)) => stream.writer.input_read(),
            _ => 0,
        }
    }

    #[test]
    fn a_long_run_of_requests_that_fail_silently_is_spread_over_several_pumps() {
        use freminal_common::buffer_states::file_transfer::FtCompression;

        const REQUESTS: usize = 1_000;
        let safe = |text: &str| SafeString::new(text).expect("a safe string");
        let mut replies = SessionReplies::new();
        for n in 0..REQUESTS {
            let fid = safe(&format!("f{n}"));
            // The session has no listing, so every one of these fails, and at
            // the highest quiet level nothing is said about it.
            let job = DataJob::new(
                safe("s"),
                fid.clone(),
                FtQuiet::Silent,
                n,
                FtCompression::None,
            );
            replies.push_data(&fid, job);
        }

        let mut yields = 0_usize;
        let mut out = String::new();
        loop {
            match replies.next_chunk(&mut out) {
                PacedStep::Yielded => yields += 1,
                PacedStep::Waiting | PacedStep::Done => break,
                PacedStep::Emitted => panic!("nothing is said at this quiet level"),
            }
            assert!(yields <= REQUESTS, "the pump makes progress");
        }

        // 64 requests to a pump: the first 15 pumps each stop at the bound and
        // the 16th finds the 40 left and the empty queue.
        assert_eq!(yields, REQUESTS / MAX_SILENT_STEPS_PER_PUMP);
        assert!(yields >= REQUESTS.div_ceil(MAX_SILENT_STEPS_PER_PUMP) - 1);
        assert_eq!(out, "");
        assert!(replies.queue.is_empty(), "every request was taken");
        assert_eq!(replies.signature.held(), 0);
    }

    #[test]
    fn a_new_source_holds_signatures_to_the_protocol_cap() {
        assert_eq!(
            SessionReplies::new().signature.cap(),
            MAX_FT_RSYNC_STREAM_BYTES,
            "64 MiB"
        );
        assert_eq!(MAX_FT_RSYNC_STREAM_BYTES, 64 * 1024 * 1024);
    }

    #[test]
    fn a_signature_for_a_job_that_is_not_waiting_for_one_is_ignored() {
        let mut replies = SessionReplies::new();
        let mut command = FtCommand::new(FtAction::Data);
        command.file_id = SafeString::new("f1");
        command.data = freminal_common::buffer_states::file_transfer::FtData::Bytes(vec![1; 40]);

        replies.signature_packet(&command);
        command.file_id = None;
        replies.signature_packet(&command);

        assert_eq!(replies.signature.held(), 0);
        assert!(replies.queue.is_empty());
    }

    #[test]
    fn a_signature_packet_finds_a_job_behind_many_others_after_the_front_moved() {
        use freminal_common::buffer_states::file_transfer::{FtCompression, FtData};

        let safe = |text: &str| SafeString::new(text).expect("a safe string");
        let mut replies = SessionReplies::new();
        for _ in 0..50 {
            replies
                .push(FtReply::Status {
                    id: safe("s"),
                    file_id: None,
                    status: FtStatus::Ok,
                    size: None,
                    transmission: None,
                    name: None,
                })
                .expect("room for 50");
        }
        for n in 0..300 {
            let fid = safe(&format!("f{n}"));
            let job = DataJob::awaiting_signature(
                safe("s"),
                fid.clone(),
                FtQuiet::Verbose,
                0,
                FtCompression::None,
                1 << 20,
            );
            replies.push_data(&fid, job);
        }
        // The replies go out and the first job is taken and put back, so the
        // front of the queue has moved since the jobs were queued.
        for _ in 0..50 {
            assert!(matches!(
                replies.next_chunk(&mut String::new()),
                PacedStep::Emitted
            ));
        }
        assert!(matches!(
            replies.next_chunk(&mut String::new()),
            PacedStep::Waiting
        ));

        let last = safe("f299");
        assert!(replies.collecting_job(&last).is_some());
        let mut command = FtCommand::new(FtAction::Data);
        command.file_id = Some(last.clone());
        command.data = FtData::Bytes(vec![1; 40]);
        replies.signature_packet(&command);

        assert!(
            replies.collecting_job(&last).is_none(),
            "the packet reached the job for its fid"
        );
        assert!(
            replies.collecting_job(&safe("f298")).is_some(),
            "and no other"
        );
        assert!(replies.collecting_job(&safe("f0")).is_some());
    }

    #[test]
    fn a_signature_reads_at_most_the_bound_of_the_file_between_yields() {
        const FILE_LEN: usize = 8 << 20;
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("old.bin");
        let content: Vec<u8> = (0..FILE_LEN)
            .map(|n| u8::try_from(n % 251).unwrap_or(0))
            .collect();
        std::fs::write(&path, &content).expect("write");
        let basis = RsyncBasis::probe(&path).expect("a single-link file");
        let block = u64::from(default_block_size(basis.size()));
        let mut replies = SessionReplies::new();
        replies.push_signature(SignatureJob::new(
            SafeString::new("s1").expect("id"),
            SafeString::new("f1").expect("fid"),
            basis,
        ));

        let mut yields = 0_u32;
        let mut read_at_last_yield = 0_u64;
        let mut packets = 0_u32;
        loop {
            let mut out = String::new();
            match replies.next_chunk(&mut out) {
                PacedStep::Emitted => packets += 1,
                PacedStep::Yielded => {
                    yields += 1;
                    let read = input_read(&replies);
                    assert!(
                        read - read_at_last_yield <= SIGNATURE_INPUT_PER_YIELD + block,
                        "read {} between yields",
                        read - read_at_last_yield
                    );
                    assert!(read > read_at_last_yield, "a yield follows real work");
                    read_at_last_yield = read;
                }
                PacedStep::Waiting => break,
                PacedStep::Done => panic!("an open source does not finish"),
            }
            assert!(yields < 100, "never ends");
        }

        assert!(yields >= 7, "8 MiB took {yields} yields");
        assert!(packets >= 1, "and still produced its packets");
    }
}
