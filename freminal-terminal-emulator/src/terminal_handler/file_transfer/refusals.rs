// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Answers to a `send` or `receive` that starts no session.
//!
//! Such a command has no session to carry its reply, and a source of its own
//! for each would let a flood of refused starts fill the pane's paced sources,
//! which other protocols share. All of a pane's refusals therefore queue on
//! one source, [`RefusalReplies`], in the order they were made.

use std::collections::VecDeque;

use freminal_common::buffer_states::file_transfer::FtReply;

use crate::terminal_handler::{PacedSource, PacedStep};

/// The most refusals a pane holds while its reader is not taking replies. A
/// refusal over the bound is dropped, as one was when the pane had no paced
/// source to spare.
pub const MAX_QUEUED_REFUSALS: usize = 1024;

/// The queue is full: the refusal was not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefusalsFull;

/// The refusals a pane has queued, as a paced source.
///
/// The source ends when its queue drains and is started again by the next
/// refusal, so an idle pane holds no source for it.
#[derive(Debug, Default)]
pub struct RefusalReplies {
    queue: VecDeque<FtReply>,
}

impl RefusalReplies {
    /// Queue `reply` behind the refusals already queued, unless
    /// [`MAX_QUEUED_REFUSALS`] are.
    pub fn push(&mut self, reply: FtReply) -> Result<(), RefusalsFull> {
        if self.queue.len() >= MAX_QUEUED_REFUSALS {
            return Err(RefusalsFull);
        }
        self.queue.push_back(reply);
        Ok(())
    }
}

impl PacedSource for RefusalReplies {
    fn next_chunk(&mut self, out: &mut String) -> PacedStep {
        self.queue.pop_front().map_or(PacedStep::Done, |reply| {
            reply.serialize_into(out);
            PacedStep::Emitted
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::Instant;

    use crossbeam_channel::bounded;
    use freminal_common::{
        buffer_states::file_transfer::{FtAction, FtCommand, FtError, FtStatus, SafeString},
        host_capabilities::{FileTransferPolicy, HostCapabilities},
        pty_write::PtyWrite,
    };

    use super::*;
    use crate::terminal_handler::{PumpTrigger, TerminalHandler};

    fn status(id: &str) -> FtReply {
        FtReply::Status {
            id: SafeString::new(id).expect("a valid id"),
            file_id: None,
            status: FtStatus::Error(FtError::Disabled),
            size: None,
            transmission: None,
            name: None,
        }
    }

    /// The id a serialised reply names.
    fn id_of(raw: &[u8]) -> String {
        let text = String::from_utf8_lossy(raw);
        let tail = text.split("id=").nth(1).unwrap_or("");
        tail.chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect()
    }

    #[test]
    fn a_flood_of_refused_starts_holds_one_paced_source_and_loses_none() {
        let queued = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = bounded(1);
        let mut handler = TerminalHandler::new(80, 24);
        handler.set_write_tx(tx);
        handler.set_reply_budget(Arc::clone(&queued));
        handler.set_host_capabilities(HostCapabilities {
            file_transfer: FileTransferPolicy::Refused,
            ..HostCapabilities::default()
        });
        let now = Instant::now();

        for n in 0..100 {
            let mut command = FtCommand::new(FtAction::Send);
            command.id = SafeString::new(&format!("r{n}"));
            handler.handle_file_transfer_at(&command, now);
            handler.pump_paced_replies(PumpTrigger::Activity);
            assert!(handler.paced_replies.len() <= 1, "one source for all");
        }

        let mut heard = Vec::new();
        for _ in 0..1000 {
            while let Ok(PtyWrite::Write(bytes)) = rx.try_recv() {
                queued.fetch_sub(bytes.len(), Ordering::Relaxed);
                heard.push(id_of(&bytes));
            }
            if heard.len() == 100 {
                break;
            }
            handler.pump_paced_replies(PumpTrigger::Timer);
            assert!(handler.paced_replies.len() <= 1, "one source for all");
        }

        let expected: Vec<String> = (0..100).map(|n| format!("r{n}")).collect();
        assert_eq!(heard, expected, "every refusal, in order");
        handler.pump_paced_replies(PumpTrigger::Timer);
        assert!(handler.paced_replies.is_empty(), "the source ends drained");
    }

    #[test]
    fn refusals_over_the_bound_are_dropped_and_the_rest_keep_their_order() {
        let mut replies = RefusalReplies::default();
        for n in 0..MAX_QUEUED_REFUSALS {
            assert_eq!(replies.push(status(&format!("r{n}"))), Ok(()));
        }
        assert_eq!(replies.push(status("over")), Err(RefusalsFull));

        let mut out = String::new();
        assert!(matches!(replies.next_chunk(&mut out), PacedStep::Emitted));
        assert_eq!(id_of(out.as_bytes()), "r0");
        assert_eq!(replies.push(status("later")), Ok(()));
    }

    #[test]
    fn an_empty_refusal_source_is_done() {
        let mut out = String::new();
        assert!(matches!(
            RefusalReplies::default().next_chunk(&mut out),
            PacedStep::Done
        ));
    }
}
