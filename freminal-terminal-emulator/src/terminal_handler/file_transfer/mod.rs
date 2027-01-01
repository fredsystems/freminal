// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The kitty file-transfer protocol (OSC 5113): session lifecycle.
//!
//! [`FileTransfers`] holds the live sessions of one terminal and applies each
//! command to them. This module owns what happens around a session: starting
//! it under the security policy and the session caps, asking the user, and
//! ending it on a cancel, a refusal or a violation. The session's own state
//! machine and its reply source are in [`session`].
//!
//! Every reply a session sends goes through [`FtCtx::reply`], the one place
//! the client's `q` level is applied, and travels on the session's own paced
//! source, so a client that is slow to read still receives every status.
//! A session ends through [`FtCtx::end_session`] (or, when the user's answer
//! already settled the prompt, [`FtCtx::close_replies`]), which lets the
//! replies already queued, a final `CANCELED` or error among them, go out.
//!
//! A client that sends the right `pw` skips the prompt, once per session id and
//! until it has sent three wrong ones ([`bypass`]). A session
//! that is silent in both directions for [`FT_IDLE_EXPIRY`] is dropped (a reply
//! or work the terminal does for it counts as activity), and so is every
//! session when the security policy is turned off: both end through
//! [`FtCtx::end_session`], the one place a session is taken down.
//!
//! Terminal output is untrusted input: the session count per direction and
//! the paths a receive session may name are capped, and nothing a command
//! carries (an id, a name, data, the bypass password) is ever logged.

mod budget;
mod bypass;
mod commit;
mod fs_links;
mod fs_metadata;
mod fs_read;
mod fs_write;
mod receive;
mod redacted;
mod refusals;
mod reply_cap;
// Visible outside the crate only to the fuzz harness (through `test-utils`).
pub mod rsync;
mod send;
mod send_rsync;
mod session;
#[cfg(any(test, feature = "test-utils"))]
mod work_meter;

#[cfg(test)]
mod expiry_tests;

use std::time::{Duration, Instant};

use budget::{BudgetHold, ByteBudget};
use bypass::{BypassLedger, BypassOutcome};
use freminal_common::{
    buffer_states::{
        consent::{ConsentDecision, ConsentId, ConsentProtocol, RequestedPath, SessionChoice},
        file_transfer::{FtAction, FtCommand, FtError, FtQuiet, FtReply, FtStatus, SafeString},
        window_manipulation::WindowManipulation,
    },
    config::FileTransferPassword,
    host_capabilities::FileTransferPolicy,
};
use fs_read::{ListingLimits, MAX_FT_LISTING_MEMORY_BYTES};
use fs_write::DestinationRoot;
use receive::ListingJob;
use refusals::RefusalReplies;
use rsync::MAX_FT_RSYNC_STREAM_BYTES;
use send::{SendStep, resolve_root};
pub(super) use session::ResolveWork;
use session::{
    FtDirection, PromptRule, Session, SessionReplies, SessionState, SessionStep, SignatureJob,
};
#[cfg(any(test, feature = "test-utils"))]
use work_meter::WorkMeter;

use super::{
    ConsentReceipt, ConsentRequests, PacedReplies, PacedStart, ProtocolOwner, PumpTrigger,
    SessionKey, TerminalHandler,
};

/// The most sessions one terminal keeps in each direction. A command that
/// would start one more is ignored without a reply: it names a session the
/// terminal does not have, so there is nothing to answer.
pub const MAX_FT_SESSIONS_PER_DIRECTION: usize = 10;

/// The most paths one receive session may ask for. Each is buffered until the
/// user is asked, so the announced count is bounded before any is accepted.
pub const MAX_FT_RECEIVE_SPECS: usize = 1024;

/// How many requested paths a receive session looks at in one pump before it
/// yields. Looking at a path is a `canonicalize` and a `stat`, which is
/// microseconds on a local disk but can stall on a slow or network mount, so
/// the work is cut into batches that let keystrokes and output through
/// between them. 32 keeps a full 1,024-path request to 32 batches.
pub const MAX_FT_RESOLVED_PER_PUMP: usize = 32;

/// How long a session may go without a command from the client before it is
/// dropped. kitty expires an idle session after the same ten minutes.
pub const FT_IDLE_EXPIRY: Duration = Duration::from_secs(600);

/// Whether the terminal may take more of the program's output now.
///
/// A delta packet is applied a bounded step at a time, so that a packet that
/// makes the terminal copy a great deal from an old file does not stall the
/// thread that also serves the window. While the packet is partly applied the
/// output that follows it must not be acted on, since it may be the next
/// packet of the same file or a command that cancels it: it is read and kept,
/// and acted on, in order, once the packet is done.
///
/// The consumer takes no further output while the hold lasts. The channel the
/// reader thread fills is bounded, so the reader then stops reading the
/// terminal, the kernel's buffer fills and the program blocks in `write`: the
/// hold stalls the program rather than queueing its output without a bound
/// (see `PTY_READ_QUEUE_CAPACITY`). The same hold serves an image-file request
/// that waits for the user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InputHold {
    /// Output is acted on as it arrives.
    #[default]
    Flowing,
    /// A packet is partly applied: output waits for it.
    Held,
}

/// Whether the terminal still acts on OSC 5113 commands.
///
/// It stays open for the life of the program. Once the program has ended it is
/// closed for good: no one is left to read a reply, and what the program had
/// still to say must reach the screen without starting more work.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FileTransferIntake {
    /// Commands are acted on.
    #[default]
    Open,
    /// The program has ended: commands are parsed and dropped.
    Closed,
}

/// What a command is applied under: the host's policy and password, and the
/// moment it arrived.
#[derive(Clone, Copy)]
struct CommandEnv<'a> {
    policy: FileTransferPolicy,
    password: Option<&'a FileTransferPassword>,
    now: Instant,
}

/// How the user's answer, or the lack of one, settled a consent request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConsentOutcome {
    /// The user agreed.
    Allowed,
    /// The user refused.
    Refused,
    /// Nobody was asked, because too many requests were pending.
    NotAsked,
}

/// The parts of the handler a session operation reaches, borrowed together so
/// [`FileTransfers`] can be borrowed beside them.
struct FtCtx<'a> {
    consent: &'a mut ConsentRequests,
    window_commands: &'a mut Vec<WindowManipulation>,
    paced: &'a mut PacedReplies,
    /// The sessions whose reply queue overflowed during this operation. The
    /// operation cannot end them where the reply was queued, so the caller
    /// does, through [`FileTransfers::end_overflowed`].
    overflowed: Vec<SessionKey>,
}

impl<'a> FtCtx<'a> {
    const fn new(
        consent: &'a mut ConsentRequests,
        window_commands: &'a mut Vec<WindowManipulation>,
        paced: &'a mut PacedReplies,
    ) -> Self {
        Self {
            consent,
            window_commands,
            paced,
            overflowed: Vec::new(),
        }
    }
}

impl FtCtx<'_> {
    /// Queue `reply` on session `key`'s paced source, unless the session's `q`
    /// level suppresses that kind of reply. This is the only place a session
    /// reply is queued.
    fn reply(&mut self, key: SessionKey, quiet: FtQuiet, reply: FtReply) {
        if !quiet.allows(reply.class()) {
            return;
        }
        if let Some(source) = self
            .paced
            .source_mut::<SessionReplies>(ProtocolOwner::FileTransfer(key))
        {
            if source.push(reply).is_err() {
                self.overflowed.push(key);
            }
        } else {
            tracing::debug!("OSC 5113 reply for a session with no reply source; dropped");
        }
    }

    /// Queue the signature `job` on session `key`'s paced source, behind
    /// everything already queued. A signature is data the client asked for, so
    /// the session's `q` level never suppresses it.
    fn queue_signature(&mut self, key: SessionKey, job: SignatureJob) {
        if let Some(source) = self
            .paced
            .source_mut::<SessionReplies>(ProtocolOwner::FileTransfer(key))
        {
            source.push_signature(job);
        } else {
            tracing::debug!("OSC 5113 signature for a session with no reply source; dropped");
        }
    }

    /// Queue the listing `job` on session `key`'s paced source, behind
    /// everything already queued. A listing is data the client asked for, so
    /// the session's `q` level never suppresses it (the job applies `q` to the
    /// errors inside it).
    fn queue_listing(&mut self, key: SessionKey, job: ListingJob) {
        if let Some(source) = self
            .paced
            .source_mut::<SessionReplies>(ProtocolOwner::FileTransfer(key))
        {
            source.push_listing(job);
        } else {
            tracing::debug!("OSC 5113 listing for a session with no reply source; dropped");
        }
    }

    /// Hand a request for the data of a listed file to session `key`'s paced
    /// source, which queues it or answers it with an error. The data is what
    /// the client asked for, so it is never suppressed by `q`; the source
    /// applies `q` to an error.
    fn request_data(
        &mut self,
        key: SessionKey,
        id: &SafeString,
        quiet: FtQuiet,
        command: &FtCommand,
    ) {
        if let Some(source) = self
            .paced
            .source_mut::<SessionReplies>(ProtocolOwner::FileTransfer(key))
        {
            if source.request_data(id, quiet, command).is_err() {
                self.overflowed.push(key);
            }
        } else {
            tracing::debug!("OSC 5113 data request for a session with no reply source; dropped");
        }
    }

    /// Hand a packet of the signature of a requested delta to session `key`'s
    /// paced source, which gives it to the job it belongs to.
    fn signature_packet(&mut self, key: SessionKey, command: &FtCommand) {
        if let Some(source) = self
            .paced
            .source_mut::<SessionReplies>(ProtocolOwner::FileTransfer(key))
        {
            source.signature_packet(command);
        } else {
            tracing::debug!("OSC 5113 signature for a session with no reply source; dropped");
        }
    }

    /// Answer a `send` or `receive` that starts no session with `error`.
    ///
    /// The reply travels on the pane's one refusal source, behind the refusals
    /// already queued, so it is never reordered and never dropped while the
    /// reader stalls, up to `MAX_QUEUED_REFUSALS`; one over that
    /// is dropped. The source is started by the first refusal and ends when
    /// its queue drains, so refusals never hold more than one of the pane's
    /// paced sources.
    fn refuse_new(&mut self, id: &SafeString, quiet: FtQuiet, error: FtError) {
        let reply = status_reply(id, FtStatus::Error(error));
        if !quiet.allows(reply.class()) {
            return;
        }
        let owner = ProtocolOwner::FileTransferRefusals;
        if self.paced.source_mut::<RefusalReplies>(owner).is_none() {
            let started = self.paced.start(owner, Box::<RefusalReplies>::default());
            if !matches!(started, PacedStart::Started) {
                tracing::debug!("OSC 5113 reply stream unavailable; refusal not sent");
                return;
            }
        }
        if let Some(source) = self.paced.source_mut::<RefusalReplies>(owner)
            && source.push(reply).is_err()
        {
            tracing::debug!("OSC 5113 too many refusals queued; refusal not sent");
        }
    }

    /// Let session `key`'s queued replies go out and then end its source.
    fn close_replies(&mut self, key: SessionKey) {
        if let Some(source) = self
            .paced
            .source_mut::<SessionReplies>(ProtocolOwner::FileTransfer(key))
        {
            source.close();
        }
    }

    /// End `session`: take back its prompt if the user has not answered, and
    /// close its replies so what is queued still flushes.
    ///
    /// This is the one place a session is taken down, so anything a session
    /// owns beyond its prompt and replies is released here too: the temporary
    /// files a transfer writes go when the session is dropped, and the
    /// signatures not yet sent, with the old file one of them has open, and a
    /// listing not yet sent are dropped here. Replies already queued still go
    /// out.
    fn end_session(&mut self, session: &Session) {
        if let SessionState::AwaitingConsent { consent, .. } = session.state {
            self.consent.withdraw(consent, self.window_commands);
        }
        if let Some(source) = self
            .paced
            .source_mut::<SessionReplies>(ProtocolOwner::FileTransfer(session.key))
        {
            source.drop_jobs();
        }
        self.close_replies(session.key);
    }

    /// Ask the user to approve session `key`. On a refusal to ask, tell the
    /// client nobody was asked, close the session's replies and return `None`.
    fn ask_user(
        &mut self,
        key: SessionKey,
        quiet: FtQuiet,
        id: &SafeString,
        protocol: ConsentProtocol,
    ) -> Option<ConsentId> {
        match self.consent.request(
            protocol,
            SessionChoice::NotOffered,
            ProtocolOwner::FileTransfer(key),
            self.window_commands,
        ) {
            Ok(consent) => Some(consent),
            Err(refused) => {
                tracing::debug!("OSC 5113 consent request refused: {refused:?}");
                self.reply(
                    key,
                    quiet,
                    status_reply(id, FtStatus::Error(FtError::NotAsked)),
                );
                self.close_replies(key);
                None
            }
        }
    }
}

/// A `status` reply about the whole session.
fn status_reply(id: &SafeString, status: FtStatus) -> FtReply {
    FtReply::Status {
        id: id.clone(),
        file_id: None,
        status,
        size: None,
        transmission: None,
        name: None,
    }
}

/// The user (or the bypass password) agreed: accept `session`, tell the client
/// `OK`, and for a receive session queue the listing behind the `OK`.
///
/// `fixed_root` stands in for home when a test set one.
fn begin_accepted(
    ctx: &mut FtCtx<'_>,
    session: &mut Session,
    fixed_root: Option<&DestinationRoot>,
    limits: ListingLimits,
    hold: BudgetHold,
) {
    session.accept(fixed_root);
    ctx.reply(
        session.key,
        session.quiet,
        status_reply(&session.id, FtStatus::Ok),
    );
    if let Some(job) = session.take_listing_job(resolve_root(fixed_root), limits, hold) {
        ctx.queue_listing(session.key, job);
    }
}

/// How many paths a `receive` command announces, or the error that refuses it.
fn announced_specs(size: Option<i64>) -> Result<usize, FtError> {
    match size {
        Some(n) if n > 0 => match usize::try_from(n) {
            Ok(n) if n <= MAX_FT_RECEIVE_SPECS => Ok(n),
            _ => Err(FtError::TooManyFileSpecs),
        },
        _ => Err(FtError::NoFiles),
    }
}

/// The live file-transfer sessions of one terminal.
///
/// Terminal-scoped and not reset: a transfer is not screen state, so RIS and
/// DECSTR leave it running.
#[derive(Debug)]
pub struct FileTransfers {
    /// At most [`MAX_FT_SESSIONS_PER_DIRECTION`] per direction.
    sessions: Vec<Session>,
    /// The key the next session gets. Keys are never reused.
    next_key: u64,
    /// A directory standing in for home, set only by tests; `None` otherwise.
    fixed_root: Option<DestinationRoot>,
    /// The caps a receive listing is held to; the defaults except in tests.
    listing_limits: ListingLimits,
    /// The bytes of path text and entry records all the receive listings of this terminal hold
    /// together: [`fs_read::MAX_FT_LISTING_MEMORY_BYTES`] except in tests.
    listing_budget: ByteBudget,
    /// The bytes of rsync signature all the receive sessions of this terminal
    /// hold together: [`rsync::MAX_FT_RSYNC_STREAM_BYTES`] except in tests.
    signature_budget: ByteBudget,
    /// The wrong passwords seen and the ids that already skipped the prompt.
    bypass: BypassLedger,
    /// Closed when the program has ended.
    intake: FileTransferIntake,
    /// The work every job of every session has done, for tests and fuzzing.
    #[cfg(any(test, feature = "test-utils"))]
    work: WorkMeter,
}

impl Default for FileTransfers {
    fn default() -> Self {
        Self {
            bypass: BypassLedger::default(),
            intake: FileTransferIntake::default(),
            sessions: Vec::new(),
            next_key: 0,
            fixed_root: None,
            listing_limits: ListingLimits::default(),
            listing_budget: ByteBudget::new(MAX_FT_LISTING_MEMORY_BYTES),
            signature_budget: ByteBudget::new(MAX_FT_RSYNC_STREAM_BYTES),
            #[cfg(any(test, feature = "test-utils"))]
            work: WorkMeter::default(),
        }
    }
}

impl FileTransfers {
    /// A fresh key, or `None` once the space is used up (it takes 2^64
    /// sessions, so this cannot happen in practice).
    fn allocate_key(&mut self) -> Option<SessionKey> {
        let after = self.next_key.checked_add(1)?;
        let key = SessionKey::new(self.next_key);
        self.next_key = after;
        Some(key)
    }

    fn position_by_id(&self, id: &SafeString) -> Option<usize> {
        self.sessions.iter().position(|session| &session.id == id)
    }

    fn position_by_key(&self, key: SessionKey) -> Option<usize> {
        self.sessions.iter().position(|session| session.key == key)
    }

    /// Whether no session is live.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    fn count(&self, direction: FtDirection) -> usize {
        self.sessions
            .iter()
            .filter(|session| session.direction == direction)
            .count()
    }

    /// Apply one command from the program.
    fn handle_command(&mut self, ctx: &mut FtCtx<'_>, env: CommandEnv<'_>, command: &FtCommand) {
        self.expire(ctx, env.now);
        // Without an id the command names no session and cannot be answered.
        let Some(id) = command.id.as_ref() else {
            tracing::debug!("OSC 5113 command without an id; ignored");
            return;
        };
        tracing::debug!(
            "OSC 5113 command: action {}, id {} bytes",
            command.action.wire(),
            id.len()
        );
        match command.action {
            FtAction::Send => self.start(ctx, env, FtDirection::Send, id, command),
            FtAction::Receive => self.start(ctx, env, FtDirection::Receive, id, command),
            _ => {
                if let Some(pos) = self.position_by_id(id) {
                    if let Some(session) = self.sessions.get_mut(pos) {
                        session.touch(env.now);
                    }
                    self.continue_session(ctx, pos, command);
                } else {
                    tracing::debug!("OSC 5113 command for an unknown session; ignored");
                }
            }
        }
    }

    /// A `send` or `receive` command: start a session, if policy and the caps
    /// allow.
    fn start(
        &mut self,
        ctx: &mut FtCtx<'_>,
        env: CommandEnv<'_>,
        direction: FtDirection,
        id: &SafeString,
        command: &FtCommand,
    ) {
        if matches!(env.policy, FileTransferPolicy::Refused) {
            ctx.refuse_new(id, command.quiet, FtError::Disabled);
            return;
        }
        // A second start for an id that is in use aborts that session and
        // starts nothing, so a client that lost track cannot be left holding
        // two.
        if let Some(pos) = self.position_by_id(id) {
            let session = self.sessions.remove(pos);
            ctx.end_session(&session);
            tracing::debug!("OSC 5113 start for a session already in use; it was dropped");
            return;
        }
        if self.count(direction) >= MAX_FT_SESSIONS_PER_DIRECTION {
            tracing::debug!("OSC 5113 start over the session cap; ignored");
            return;
        }
        let expected = match direction {
            FtDirection::Send => 0,
            FtDirection::Receive => match announced_specs(command.size) {
                Ok(expected) => expected,
                Err(error) => {
                    ctx.refuse_new(id, command.quiet, error);
                    return;
                }
            },
        };
        // A wrong hash is refused without asking, as if the user had said no.
        let prompt = match self.bypass.judge(command.bypass.as_ref(), id, env.password) {
            BypassOutcome::Mismatched => {
                ctx.refuse_new(id, command.quiet, FtError::RefusedByUser);
                return;
            }
            BypassOutcome::Matched => PromptRule::Bypassed,
            BypassOutcome::NotAttempted => PromptRule::AskUser,
        };
        let Some(key) = self.allocate_key() else {
            tracing::debug!("OSC 5113 session keys exhausted; start ignored");
            return;
        };
        let replies = SessionReplies::with_signature_budget(&self.signature_budget);
        #[cfg(any(test, feature = "test-utils"))]
        let replies = replies.with_work_meter(self.work.clone());
        let started = ctx
            .paced
            .start(ProtocolOwner::FileTransfer(key), Box::new(replies));
        if !matches!(started, PacedStart::Started) {
            tracing::debug!("OSC 5113 reply stream unavailable; start ignored");
            return;
        }
        let state = match (direction, prompt) {
            (FtDirection::Send, PromptRule::AskUser) => {
                let Some(consent) =
                    ctx.ask_user(key, command.quiet, id, ConsentProtocol::file_send())
                else {
                    return;
                };
                SessionState::AwaitingConsent {
                    consent,
                    specs: Vec::new(),
                }
            }
            (FtDirection::Send, PromptRule::Bypassed) => {
                ctx.reply(key, command.quiet, status_reply(id, FtStatus::Ok));
                let transfer = send::SendTransfer::new(resolve_root(self.fixed_root.as_ref()));
                #[cfg(any(test, feature = "test-utils"))]
                let transfer = transfer.with_work_meter(self.work.clone());
                SessionState::Sending(Box::new(transfer))
            }
            (FtDirection::Receive, _) => SessionState::CollectingSpecs {
                expected,
                specs: Vec::new(),
            },
        };
        let session = Session::new(
            key,
            id.clone(),
            direction,
            command.quiet,
            state,
            prompt,
            env.now,
        );
        #[cfg(any(test, feature = "test-utils"))]
        let session = session.with_work_meter(self.work.clone());
        self.sessions.push(session);
    }

    /// Drop every session that has been idle for longer than
    /// [`FT_IDLE_EXPIRY`] as of `now`, without a reply: neither side has done
    /// anything for it, the client has stopped listening, and kitty does the
    /// same.
    fn expire(&mut self, ctx: &mut FtCtx<'_>, now: Instant) {
        if !self
            .sessions
            .iter()
            .any(|session| session.is_idle_past_expiry(now))
        {
            return;
        }
        let (expired, live): (Vec<Session>, Vec<Session>) = std::mem::take(&mut self.sessions)
            .into_iter()
            .partition(|session| session.is_idle_past_expiry(now));
        self.sessions = live;
        for session in &expired {
            tracing::debug!("OSC 5113 session expired after being idle; dropped");
            ctx.end_session(session);
        }
    }

    /// End every session whose reply queue overflowed, as an idle one is
    /// ended: no reply, its prompt withdrawn, and its staged files, signatures
    /// and listings dropped. What it had queued still goes out.
    fn end_overflowed(&mut self, ctx: &mut FtCtx<'_>) {
        for key in std::mem::take(&mut ctx.overflowed) {
            if let Some(pos) = self.sessions.iter().position(|s| s.key == key) {
                let session = self.sessions.remove(pos);
                tracing::debug!("OSC 5113 session ended with too many replies queued");
                ctx.end_session(&session);
            }
        }
    }

    /// The policy was turned off: tell every client and drop every session.
    fn end_all_disabled(&mut self, ctx: &mut FtCtx<'_>) {
        for session in std::mem::take(&mut self.sessions) {
            ctx.reply(
                session.key,
                session.quiet,
                status_reply(&session.id, FtStatus::Error(FtError::Disabled)),
            );
            ctx.end_session(&session);
        }
    }

    /// The program has ended: drop every session without a reply (the
    /// terminal has no one to tell) and stop acting on commands.
    ///
    /// Each session goes through [`FtCtx::end_session`], so a prompt is
    /// withdrawn and a staged file, a partly applied delta and a signature
    /// not yet sent are dropped with it.
    fn end_all_exited(&mut self, ctx: &mut FtCtx<'_>) {
        self.intake = FileTransferIntake::Closed;
        for session in std::mem::take(&mut self.sessions) {
            ctx.end_session(&session);
        }
    }

    /// A command for the session at `pos` that does not start one.
    fn continue_session(&mut self, ctx: &mut FtCtx<'_>, pos: usize, command: &FtCommand) {
        match command.action {
            // A status from the client carries nothing the terminal acts on.
            FtAction::Status => {
                tracing::debug!("OSC 5113 status from the client; ignored");
            }
            // A cancel ends the session in any state, and the client waits for
            // the acknowledgement.
            FtAction::Cancel => {
                let session = self.sessions.remove(pos);
                ctx.reply(
                    session.key,
                    session.quiet,
                    status_reply(&session.id, FtStatus::Canceled),
                );
                ctx.end_session(&session);
            }
            _ => self.step_session(ctx, pos, command),
        }
    }

    /// Run `command` through the session's state machine and carry out what it
    /// asks for.
    fn step_session(&mut self, ctx: &mut FtCtx<'_>, pos: usize, command: &FtCommand) {
        let Some(session) = self.sessions.get_mut(pos) else {
            return;
        };
        match session.on_command(command) {
            SessionStep::Stay => {}
            SessionStep::SpecsComplete => session.begin_resolving(),
            SessionStep::SendCommand => self.apply_send(ctx, pos, command),
            SessionStep::DataRequest => {
                ctx.request_data(session.key, &session.id, session.quiet, command);
            }
            SessionStep::SignaturePacket => ctx.signature_packet(session.key, command),
            SessionStep::Violation => {
                let session = self.sessions.remove(pos);
                ctx.reply(
                    session.key,
                    session.quiet,
                    status_reply(&session.id, FtStatus::Error(FtError::ProtocolViolation)),
                );
                ctx.end_session(&session);
            }
            SessionStep::Abandon => {
                let session = self.sessions.remove(pos);
                ctx.end_session(&session);
            }
        }
    }

    /// Apply a `file`, `data`, `end_data` or `finish` command to the files a
    /// send session is receiving, and end the session if it was a `finish`.
    fn apply_send(&mut self, ctx: &mut FtCtx<'_>, pos: usize, command: &FtCommand) {
        let Some(session) = self.sessions.get_mut(pos) else {
            return;
        };
        let SessionState::Sending(transfer) = &mut session.state else {
            return;
        };
        let mut replies = Vec::new();
        let mut jobs = Vec::new();
        let step = transfer.apply(&session.id, command, session.quiet, &mut replies, &mut jobs);
        for reply in replies {
            ctx.reply(session.key, session.quiet, reply);
        }
        for job in jobs {
            ctx.queue_signature(session.key, job);
        }
        if step == SendStep::End {
            let session = self.sessions.remove(pos);
            ctx.end_session(&session);
        }
    }

    /// Whether any session has a delta packet partly applied.
    fn hold(&self) -> InputHold {
        let held = self.sessions.iter().any(|session| match &session.state {
            SessionState::Sending(transfer) => transfer.hold() == InputHold::Held,
            _ => false,
        });
        if held {
            InputHold::Held
        } else {
            InputHold::Flowing
        }
    }

    /// Note, as of `now`, that the terminal is working for each session whose
    /// reply source made progress, so a session that streams to the client
    /// never goes idle. Owners that are not live sessions are ignored.
    fn refresh(&mut self, owners: &[ProtocolOwner], now: Instant) {
        for owner in owners {
            let ProtocolOwner::FileTransfer(key) = owner else {
                continue;
            };
            if let Some(session) = self.sessions.iter_mut().find(|s| s.key == *key) {
                session.touch(now);
            }
        }
    }

    /// Apply one more bounded step of every partly applied packet, and say
    /// whether any is still left. A step is the terminal working for the
    /// session, so it counts as activity at `now`.
    fn advance_holds(&mut self, ctx: &mut FtCtx<'_>, now: Instant) -> InputHold {
        let mut hold = InputHold::Flowing;
        for session in &mut self.sessions {
            let SessionState::Sending(transfer) = &mut session.state else {
                continue;
            };
            if transfer.hold() == InputHold::Flowing {
                continue;
            }
            let mut replies = Vec::new();
            if transfer.resume(&session.id, &mut replies) == InputHold::Held {
                hold = InputHold::Held;
            }
            session.touch(now);
            for reply in replies {
                ctx.reply(session.key, session.quiet, reply);
            }
        }
        hold
    }

    /// A packet of an open file was lost: every send session fails the files
    /// it is still receiving with `error`.
    fn fail_open_files(&mut self, ctx: &mut FtCtx<'_>, error: FtError) {
        for session in &mut self.sessions {
            let SessionState::Sending(transfer) = &mut session.state else {
                continue;
            };
            let mut replies = Vec::new();
            transfer.fail_open(&session.id, error, &mut replies);
            for reply in replies {
                ctx.reply(session.key, session.quiet, reply);
            }
        }
    }

    /// Whether any receive session is still looking at the paths it asked for.
    fn resolution_work(&self) -> ResolveWork {
        if self.sessions.iter().any(Session::is_resolving) {
            ResolveWork::Pending
        } else {
            ResolveWork::Idle
        }
    }

    /// Look at the next batch of paths of every resolving session, and ask the
    /// user (or, for a bypassed session, begin) for each that has none left.
    ///
    /// Looking at the paths as the listing will is what lets the prompt show
    /// what will be read and the listing tell when a path has become something
    /// else since. It is done a batch per pump, and counts as the terminal
    /// working for the session, so a long request neither stalls the pane nor
    /// expires.
    fn advance_resolutions(&mut self, ctx: &mut FtCtx<'_>, now: Instant) {
        let root = resolve_root(self.fixed_root.as_ref());
        let mut resolved = Vec::new();
        for session in &mut self.sessions {
            if !session.is_resolving() {
                continue;
            }
            if session.resolve_batch(root.as_ref()) == ResolveWork::Idle {
                resolved.push(session.key);
            }
            session.touch(now);
        }
        for key in resolved {
            if let Some(pos) = self.position_by_key(key) {
                self.ask_for_receive(ctx, pos);
            }
        }
    }

    /// A receive session has looked at every path it announced: ask the user.
    fn ask_for_receive(&mut self, ctx: &mut FtCtx<'_>, pos: usize) {
        let Some(session) = self.sessions.get_mut(pos) else {
            return;
        };
        if session.prompt == PromptRule::Bypassed {
            begin_accepted(
                ctx,
                session,
                self.fixed_root.as_ref(),
                self.listing_limits,
                self.listing_budget.hold(),
            );
            return;
        }
        let specs = session.take_specs();
        let protocol = ConsentProtocol::file_receive_requested(
            specs
                .iter()
                .filter_map(|spec| spec.resolved.as_ref())
                .map(|resolved| {
                    let requested = RequestedPath::new(&resolved.shown, resolved.kind);
                    match resolved.parent.through() {
                        Some(canonical) => requested.reached_through_link(canonical),
                        None => requested,
                    }
                }),
        );
        match ctx.ask_user(session.key, session.quiet, &session.id, protocol) {
            Some(consent) => session.state = SessionState::AwaitingConsent { consent, specs },
            None => {
                self.sessions.remove(pos);
            }
        }
    }

    /// The answer to a session's consent request arrived.
    fn settle(&mut self, ctx: &mut FtCtx<'_>, key: SessionKey, outcome: ConsentOutcome) {
        let Some(pos) = self.position_by_key(key) else {
            tracing::debug!("OSC 5113 consent answer for a session that is gone; ignored");
            return;
        };
        let Some(session) = self.sessions.get_mut(pos) else {
            return;
        };
        if !session.is_awaiting_consent() {
            tracing::debug!("OSC 5113 consent answer for a session not waiting on one; ignored");
            return;
        }
        match outcome {
            ConsentOutcome::Allowed => {
                begin_accepted(
                    ctx,
                    session,
                    self.fixed_root.as_ref(),
                    self.listing_limits,
                    self.listing_budget.hold(),
                );
            }
            ConsentOutcome::Refused | ConsentOutcome::NotAsked => {
                let error = match outcome {
                    ConsentOutcome::NotAsked => FtError::NotAsked,
                    ConsentOutcome::Allowed | ConsentOutcome::Refused => FtError::RefusedByUser,
                };
                let session = self.sessions.remove(pos);
                ctx.reply(
                    session.key,
                    session.quiet,
                    status_reply(&session.id, FtStatus::Error(error)),
                );
                // The answer already settled the prompt, so there is nothing
                // to withdraw.
                ctx.close_replies(session.key);
            }
        }
    }
}

impl TerminalHandler {
    /// Apply one OSC 5113 command from the program.
    ///
    /// A reply a command produced is pumped before this returns, so it
    /// precedes the reply to a query that follows in the same read.
    pub(super) fn handle_file_transfer(&mut self, command: &FtCommand) {
        self.handle_file_transfer_at(command, Instant::now());
    }

    /// [`Self::handle_file_transfer`] as of `now`.
    fn handle_file_transfer_at(&mut self, command: &FtCommand, now: Instant) {
        if self.file_transfers.intake == FileTransferIntake::Closed {
            tracing::debug!("OSC 5113 command after the program ended; ignored");
            return;
        }
        let env = CommandEnv {
            policy: self.host_capabilities.file_transfer,
            password: self.file_transfer_password.as_ref(),
            now,
        };
        let mut ctx = FtCtx::new(
            &mut self.consent_requests,
            &mut self.window_commands,
            &mut self.paced_replies,
        );
        self.file_transfers.handle_command(&mut ctx, env, command);
        self.file_transfers.end_overflowed(&mut ctx);
        self.require_batch_attention();
        self.pump_paced_replies(PumpTrigger::Activity);
    }

    /// An OSC 5113 packet was dropped before it reached a session (it was over
    /// the size cap, or cut short by CAN or SUB). Whose it was is unknown, so
    /// every send session fails the files it is still receiving with `error`:
    /// what is left of them would otherwise complete short.
    pub(super) fn fail_open_file_transfers(&mut self, error: FtError) {
        if self.file_transfers.is_empty() {
            return;
        }
        let mut ctx = FtCtx::new(
            &mut self.consent_requests,
            &mut self.window_commands,
            &mut self.paced_replies,
        );
        self.file_transfers.fail_open_files(&mut ctx, error);
        self.file_transfers.end_overflowed(&mut ctx);
        self.pump_paced_replies(PumpTrigger::Activity);
    }

    /// Make `home` stand in for the user's home directory in file-transfer
    /// sessions accepted from now on. For tests: the environment's home is
    /// never touched, and `set_var` is not available to change it.
    ///
    /// `home` must be an absolute path to an existing directory; otherwise the
    /// environment's home is used as before.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_file_transfer_home(&mut self, home: &std::path::Path) {
        self.file_transfers.fixed_root = DestinationRoot::new(home);
    }

    /// Hold receive listings from now on to at most `max_entries` entries each
    /// and `max_bytes` bytes of path text and entry records in all, instead of
    /// the real caps (see [`Self::file_transfer_listing_entry_cost`]). For tests: a tree large enough to reach the real caps is not
    /// practical. Listings that already exist keep the budget they drew from.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_file_transfer_listing_limits(&mut self, max_entries: usize, max_bytes: usize) {
        self.file_transfers.listing_limits = ListingLimits { max_entries };
        self.file_transfers.listing_budget =
            ByteBudget::new(u64::try_from(max_bytes).unwrap_or(u64::MAX));
    }

    /// What a listed entry costs the listing budget besides its path bytes.
    /// For tests that size the budget exactly.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn file_transfer_listing_entry_cost() -> u64 {
        fs_read::entry_record_bytes()
    }

    /// Hold the rsync signatures of all receive sessions started from now on
    /// to `cap` bytes together, instead of the real cap. For tests: sending a
    /// signature as large as the real cap is slow. Sessions that already
    /// exist keep the budget they drew from.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_file_transfer_signature_cap(&mut self, cap: u64) {
        self.file_transfers.signature_budget = ByteBudget::new(cap);
    }

    /// How many file-transfer sessions are live. For tests.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub const fn file_transfer_session_count(&self) -> usize {
        self.file_transfers.sessions.len()
    }

    /// How many live file-transfer sessions are send sessions (the program
    /// sends files to this computer). For tests that check the per-direction
    /// cap.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn file_transfer_send_session_count(&self) -> usize {
        self.file_transfers.count(FtDirection::Send)
    }

    /// How many live file-transfer sessions are receive sessions (the program
    /// reads files from this computer). For tests that check the per-direction
    /// cap.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn file_transfer_receive_session_count(&self) -> usize {
        self.file_transfers.count(FtDirection::Receive)
    }

    /// How much work the terminal's file-transfer jobs have done since it was
    /// created, in bytes, for tests that check the pacing of a pump. The total
    /// only grows, and keeps what a session did after the session has ended.
    ///
    /// Each job adds what its own pacing already measures:
    ///
    /// - a delta being made for a receive session: the generator's work, the
    ///   source bytes it read plus the bytes it strong-hashed;
    /// - a file being sent plainly or compressed: the bytes read from the file;
    /// - a signature being streamed: the bytes read from the old file;
    /// - a delta being applied for a send session: the bytes the applier wrote,
    ///   copied from the old file plus literal.
    ///
    /// Listing is counted apart, in filesystem calls (see
    /// [`Self::file_transfer_listing_steps`]). The cheap per-command work (the
    /// parse of a signature packet, the write of a plain packet) is not
    /// counted: it is bounded by the size of the command, not paced.
    ///
    /// # What a pump can add
    ///
    /// A pump ends at the first source that yields, and a source yields once
    /// its own work since its last yield reaches the limit below, so the total
    /// grows by at most the sum over live sessions of what one session's
    /// source can do in the pump:
    ///
    /// - a delta: `DELTA_WORK_PER_YIELD` (1 MiB) plus one generator step, which
    ///   reads one block and hashes one block, so at most
    ///   `2 * MAX_RSYNC_BLOCK_SIZE + 1` (2 MiB and a byte) with the largest
    ///   block size: 3 MiB and a byte in all;
    /// - a file read for the client: `DATA_INPUT_PER_YIELD` (1 MiB) plus one
    ///   chunk, and for a plain file, which never yields, at most the pump's
    ///   own output bound (`MAX_PACED_CHUNKS_PER_PUMP` chunks of
    ///   `MAX_FT_DATA_BYTES`, 1 MiB) plus the chunk read ahead;
    /// - a signature: `SIGNATURE_INPUT_PER_YIELD` (1 MiB) plus one block, so at
    ///   most 2 MiB.
    ///
    /// The delta is the largest, so a pump adds at most 3 MiB and a byte per
    /// live receive session, and a session count is capped by
    /// `MAX_FT_SESSIONS_PER_DIRECTION`. A data job that ends without a reply
    /// does not end the call: one call runs up to `MAX_SILENT_STEPS_PER_PUMP`
    /// such jobs, each within its own bound, but a job can end silently
    /// part-way through a file only when reading it fails.
    ///
    /// The send direction applies a delta packet in bounded steps too: each
    /// step copies at most `MAX_COPY_PER_FEED` (1 MiB) plus one block (at most
    /// `MAX_RSYNC_BLOCK_SIZE`, 1 MiB) from the old file, and writes the
    /// literals of the packet it holds, whose inflated size is at most about
    /// 4 MiB (see `send_rsync`). A pump runs one step per session that holds a
    /// packet, and a command that carries a packet runs the first.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn file_transfer_work_done(&self) -> u64 {
        self.file_transfers.work.bytes()
    }

    /// How many filesystem calls the terminal's receive listings have made
    /// since it was created, for tests that check the pacing of a pump. The
    /// total only grows.
    ///
    /// A listing makes at most `FT_LISTING_STEPS_PER_PUMP` (512) calls each
    /// time its session's source is asked for a chunk, and it yields, ending
    /// the pump, whenever it has not finished, so a pump adds at most that many
    /// per live receive session. The batches of paths a session looks at
    /// before its user is asked (`MAX_FT_RESOLVED_PER_PUMP`) are not counted.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn file_transfer_listing_steps(&self) -> u64 {
        self.file_transfers.work.listing_steps()
    }

    /// Whether a delta packet is partly applied, so that the program's output
    /// must wait: see [`InputHold`]. A length check when no session is live.
    #[must_use]
    pub fn file_transfer_hold(&self) -> InputHold {
        if self.file_transfers.is_empty() {
            return InputHold::Flowing;
        }
        self.file_transfers.hold()
    }

    /// The program has ended: end every file-transfer session (no new replies
    /// are sent; ones already queued drain to the closed PTY), delete what they
    /// staged, and ignore OSC 5113 from now on, so no file transfer can hold
    /// the output still waiting. An image request can still hold it; that is
    /// ended separately, by [`Self::end_image_consent_exited`].
    pub(crate) fn end_file_transfers_exited(&mut self) {
        let mut ctx = FtCtx::new(
            &mut self.consent_requests,
            &mut self.window_commands,
            &mut self.paced_replies,
        );
        self.file_transfers.end_all_exited(&mut ctx);
    }

    /// Apply one more bounded step of each partly applied delta packet and
    /// look at the next batch of paths of each resolving receive session, as
    /// of `now`, without pumping the replies they queued.
    pub(super) fn advance_file_transfer_holds_at(&mut self, now: Instant) {
        if self.file_transfers.is_empty() {
            return;
        }
        let mut ctx = FtCtx::new(
            &mut self.consent_requests,
            &mut self.window_commands,
            &mut self.paced_replies,
        );
        self.file_transfers.advance_holds(&mut ctx, now);
        self.file_transfers.advance_resolutions(&mut ctx, now);
        self.file_transfers.end_overflowed(&mut ctx);
    }

    /// Whether a receive session still has paths to look at, so the next batch
    /// is due at once.
    pub(super) fn file_transfer_resolving(&self) -> ResolveWork {
        if self.file_transfers.is_empty() {
            return ResolveWork::Idle;
        }
        self.file_transfers.resolution_work()
    }

    /// Note, as of `now`, the sessions whose reply source made progress in the
    /// last pump.
    pub(super) fn refresh_file_transfers(&mut self, owners: &[ProtocolOwner], now: Instant) {
        self.file_transfers.refresh(owners, now);
    }

    /// Whether any file-transfer session is live. A length check, so the idle
    /// pump can ask it on every pass.
    pub(super) const fn has_file_transfers(&self) -> bool {
        !self.file_transfers.is_empty()
    }

    /// Drop the sessions whose client has been silent for too long as of
    /// `now`.
    pub(super) fn expire_file_transfers_at(&mut self, now: Instant) {
        let mut ctx = FtCtx::new(
            &mut self.consent_requests,
            &mut self.window_commands,
            &mut self.paced_replies,
        );
        self.file_transfers.expire(&mut ctx, now);
    }

    /// File transfer was turned off: end every session, replying as the
    /// policy-off refusal does, and pump so the replies are not held back.
    pub(super) fn end_file_transfers_disabled(&mut self) {
        if self.file_transfers.is_empty() {
            return;
        }
        let mut ctx = FtCtx::new(
            &mut self.consent_requests,
            &mut self.window_commands,
            &mut self.paced_replies,
        );
        self.file_transfers.end_all_disabled(&mut ctx);
        self.pump_paced_replies(PumpTrigger::Activity);
    }

    /// Hand a consent receipt that belongs to a file-transfer session to that
    /// session. Receipts for other owners, and ignored ones, do nothing here.
    pub(super) fn route_file_transfer_consent(&mut self, receipt: &ConsentReceipt) {
        let (key, outcome) = match *receipt {
            ConsentReceipt::Delivered {
                owner: ProtocolOwner::FileTransfer(key),
                decision,
            } => (
                key,
                match decision {
                    ConsentDecision::Allowed | ConsentDecision::AllowedForSession => {
                        ConsentOutcome::Allowed
                    }
                    ConsentDecision::Denied => ConsentOutcome::Refused,
                },
            ),
            ConsentReceipt::NotAsked {
                owner: ProtocolOwner::FileTransfer(key),
                ..
            } => (key, ConsentOutcome::NotAsked),
            ConsentReceipt::Delivered { .. }
            | ConsentReceipt::NotAsked { .. }
            | ConsentReceipt::Ignored => return,
        };
        let mut ctx = FtCtx::new(
            &mut self.consent_requests,
            &mut self.window_commands,
            &mut self.paced_replies,
        );
        self.file_transfers.settle(&mut ctx, key, outcome);
        self.file_transfers.end_overflowed(&mut ctx);
    }
}
