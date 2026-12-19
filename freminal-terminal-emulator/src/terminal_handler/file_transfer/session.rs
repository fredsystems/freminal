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

use std::{collections::VecDeque, time::Instant};

use freminal_common::buffer_states::{
    consent::ConsentId,
    file_transfer::{FtAction, FtCommand, FtName, FtQuiet, FtReply, SafeString},
};

use super::{
    FT_IDLE_EXPIRY,
    fs_write::DestinationRoot,
    send::{SendTransfer, resolve_root},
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
    Sending(SendTransfer),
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
    /// When the client last sent a command for the session.
    last_activity: Instant,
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
        }
    }

    /// Note that the client sent a command for this session at `now`.
    pub const fn touch(&mut self, now: Instant) {
        self.last_activity = now;
    }

    /// Whether the client has been silent for longer than [`FT_IDLE_EXPIRY`]
    /// as of `now`. Exactly [`FT_IDLE_EXPIRY`] is not yet too long.
    #[must_use]
    pub fn is_idle_past_expiry(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_activity) > FT_IDLE_EXPIRY
    }

    /// Apply a command that is neither a start, a `cancel` nor a `status`.
    ///
    /// Before the user has agreed, a send session drops on any command and a
    /// receive session accepts only the `file` commands it announced; anything
    /// else is a violation. Once a send session is accepted its file commands
    /// go to the handler; for an accepted receive session the data, signature
    /// and listing actions are not handled yet and are logged and ignored.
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
                FtAction::File | FtAction::Data | FtAction::EndData => {
                    tracing::debug!(
                        "OSC 5113 {} for an accepted session; not handled yet",
                        command.action.wire()
                    );
                    SessionStep::Stay
                }
                FtAction::Send | FtAction::Receive | FtAction::Cancel | FtAction::Status => {
                    SessionStep::Stay
                }
            },
            // A client that talks before the terminal has said `OK` is
            // dropped without a word.
            (_, FtDirection::Send) => SessionStep::Abandon,
            (SessionState::AwaitingConsent { .. }, FtDirection::Receive) => SessionStep::Violation,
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
            | SessionState::AwaitingConsent { specs, .. }
            | SessionState::Accepted { specs } => std::mem::take(specs),
            SessionState::Sending(_) => Vec::new(),
        }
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
            FtDirection::Send => SessionState::Sending(SendTransfer::new(resolve_root(fixed_root))),
            FtDirection::Receive => SessionState::Accepted {
                specs: self.take_specs(),
            },
        };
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

/// The replies one session has queued, as a paced source.
///
/// Replies leave in the order they were queued. After [`Self::close`] the
/// source finishes once the queue is empty, so a final `CANCELED` or error is
/// still delivered after the session itself is gone.
#[derive(Debug)]
pub struct SessionReplies {
    queue: VecDeque<FtReply>,
    intake: ReplyIntake,
}

impl SessionReplies {
    /// An empty, open source.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            queue: VecDeque::new(),
            intake: ReplyIntake::Open,
        }
    }

    /// Queue `reply` behind everything already queued.
    pub fn push(&mut self, reply: FtReply) {
        self.queue.push_back(reply);
    }

    /// Accept no more work: the source ends once its queue drains.
    pub const fn close(&mut self) {
        self.intake = ReplyIntake::Closed;
    }
}

impl Default for SessionReplies {
    fn default() -> Self {
        Self::new()
    }
}

impl PacedSource for SessionReplies {
    fn next_chunk(&mut self, out: &mut String) -> PacedStep {
        if let Some(reply) = self.queue.pop_front() {
            reply.serialize_into(out);
            return PacedStep::Emitted;
        }
        match self.intake {
            ReplyIntake::Open => PacedStep::Waiting,
            ReplyIntake::Closed => PacedStep::Done,
        }
    }
}
