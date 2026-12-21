// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The ledger: every request issued, every packet written back, and the measurements the oracles read.

use super::packets::{
    FramingFault, RequestKind, WirePacket, osc5522_body, parse_mode_reply, parse_packet,
};
use crate::check_reply_bytes;
use freminal_common::buffer_states::window_manipulation::{
    KittyClipboardReadRequest, WindowManipulation,
};
use std::collections::HashMap;

/// Why a request is allowed fewer than exactly one status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Exemption {
    /// The read's payload decodes to nothing, so it is ignored.
    InvalidRead,
    /// A GUI answer for a read nobody is waiting for: ignored.
    StaleAnswer,
    /// The harness stopped the write before its end packet.
    WriteNeverEnded,
    /// A new `type=write` replaced the write; the old one gets no reply.
    WriteReplaced,
    /// RIS dropped the write in flight.
    WriteDroppedByReset,
    /// Raw bytes may have ended, replaced or aborted the write.
    RawInput,
}

/// How many terminal statuses a request is owed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Expectation {
    /// Exactly one `DONE` or error status.
    OneTerminal,
    /// Zero or one.
    AtMostOne(Exemption),
    /// None.
    NoReply(Exemption),
}

/// One request the harness issued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Request {
    /// Read or write.
    pub kind: RequestKind,
    /// The tag the terminal echoes, `None` when it sanitises to nothing.
    pub tag: Option<String>,
    /// The index of the operation that issued it.
    pub op: usize,
    /// What the protocol owes it.
    pub expectation: Expectation,
}

/// Whether raw bytes were fed in this session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum RawInput {
    /// Only structured operations ran.
    #[default]
    NotUsed,
    /// At least one raw feed ran.
    Used,
}

/// Whether the session reached quiescence at its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Quiescence {
    /// Every consent, read and write was answered, the writer drained and the
    /// pump went idle.
    Reached,
    /// It did not (or the session has not finished).
    #[default]
    NotReached,
}

/// The `Debug` output of one window command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CommandText {
    pub(super) text: String,
}

/// What one operation cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct OpSample {
    pub(super) fed: usize,
    pub(super) commands: usize,
}

/// A password a paste event issued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct IssuedPassword {
    pub(super) text: String,
    pub(super) raw: Vec<u8>,
}

/// Every request the harness issued, every packet the emulator wrote, and the
/// measurements the oracles need.
#[derive(Debug, Default)]
pub(super) struct Ledger {
    pub(super) requests: Vec<Request>,
    pub(super) by_tag: HashMap<(RequestKind, String), usize>,
    pub(super) packets: Vec<(usize, WirePacket)>,
    pub(super) faults: Vec<(usize, FramingFault)>,
    pub(super) mode_queries: Vec<Option<u8>>,
    pub(super) mode_replies: Vec<u8>,
    pub(super) writes_seen: usize,
    pub(super) written_bytes: usize,
    pub(super) fed_bytes: usize,
    pub(super) supplied_bytes: usize,
    pub(super) samples: Vec<OpSample>,
    pub(super) commands: Vec<CommandText>,
    pub(super) logs: Vec<String>,
    pub(super) issued: Vec<IssuedPassword>,
    pub(super) max_outstanding_consents: usize,
    pub(super) max_read_request_types: usize,
    pub(super) max_write_bytes: usize,
    pub(super) max_write_types: usize,
    pub(super) stale_accepted: usize,
    pub(super) live_ignored: usize,
    pub(super) dropped_replies: u64,
    pub(super) raw: RawInput,
    pub(super) quiescence: Quiescence,
}

impl Ledger {
    /// An empty ledger.
    #[must_use]
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Record a request and return its index.
    pub(super) fn issue(
        &mut self,
        kind: RequestKind,
        tag: Option<String>,
        op: usize,
        expectation: Expectation,
    ) -> usize {
        let index = self.requests.len();
        if let Some(tag) = &tag {
            self.by_tag.insert((kind, tag.clone()), index);
        }
        self.requests.push(Request {
            kind,
            tag,
            op,
            expectation,
        });
        index
    }

    /// Allow request `index` fewer than one status for `exemption`. A request
    /// that is owed no reply stays so.
    pub(super) fn relax(&mut self, index: usize, exemption: Exemption) {
        if let Some(request) = self.requests.get_mut(index)
            && !matches!(request.expectation, Expectation::NoReply(_))
        {
            request.expectation = Expectation::AtMostOne(exemption);
        }
    }

    /// Note that raw bytes were fed.
    pub(super) const fn note_raw(&mut self) {
        self.raw = RawInput::Used;
    }

    /// Record one message the emulator wrote to the PTY.
    pub(super) fn record_write(&mut self, bytes: &[u8]) {
        let index = self.writes_seen;
        self.writes_seen = self.writes_seen.saturating_add(1);
        self.written_bytes = self.written_bytes.saturating_add(bytes.len());
        if osc5522_body(bytes).is_some() {
            match parse_packet(bytes) {
                Ok(packet) => {
                    self.note_password(&packet);
                    self.packets.push((index, packet));
                }
                Err(fault) => self.faults.push((index, fault)),
            }
        } else if let Err(violation) = check_reply_bytes(bytes) {
            self.faults.push((index, FramingFault::Reply(violation)));
        } else if let Some(ps) = parse_mode_reply(bytes) {
            self.mode_replies.push(ps);
        }
    }

    fn note_password(&mut self, packet: &WirePacket) {
        let (Some(raw), Some(text)) = (&packet.password, &packet.password_text) else {
            return;
        };
        if self.issued.last().is_none_or(|last| &last.text != text) {
            self.issued.push(IssuedPassword {
                text: text.clone(),
                raw: raw.clone(),
            });
        }
    }

    /// Record the `Debug` output of a window command and what it asks for.
    pub(super) fn note_command(&mut self, command: &WindowManipulation) {
        self.commands.push(CommandText {
            text: format!("{command:?}"),
        });
        match command {
            WindowManipulation::ReadClipboardContent {
                request: KittyClipboardReadRequest::Types(types),
                ..
            } => {
                self.max_read_request_types = self.max_read_request_types.max(types.len());
            }
            WindowManipulation::SetClipboardContent { data, .. } => {
                self.max_write_bytes = self.max_write_bytes.max(data.total_bytes());
                self.max_write_types = self
                    .max_write_types
                    .max(data.entries().len().max(data.aliases().len()));
            }
            _ => {}
        }
    }

    /// Record how many consent requests are outstanding.
    pub(super) fn note_outstanding_consents(&mut self, outstanding: usize) {
        self.max_outstanding_consents = self.max_outstanding_consents.max(outstanding);
    }

    /// Record what one operation fed and how many window commands it caused.
    pub(super) fn note_op(&mut self, fed: usize, commands: usize) {
        self.fed_bytes = self.fed_bytes.saturating_add(fed);
        self.samples.push(OpSample { fed, commands });
    }

    /// Record bytes of data and names the fake GUI supplied.
    pub(super) const fn note_supplied(&mut self, bytes: usize) {
        self.supplied_bytes = self.supplied_bytes.saturating_add(bytes);
    }

    /// Record a mode query and the `Ps` it should be answered with.
    pub(super) fn note_mode_query(&mut self, expected: Option<u8>) {
        self.mode_queries.push(expected);
    }

    /// Record the captured log lines.
    pub(super) fn set_logs(&mut self, logs: Vec<String>) {
        self.logs = logs;
    }

    /// Record the end of the session.
    pub(super) const fn finish(&mut self, quiescence: Quiescence, dropped_replies: u64) {
        self.quiescence = quiescence;
        self.dropped_replies = dropped_replies;
    }

    /// The password issued by the latest paste event, as base64 text and bytes.
    #[must_use]
    pub(super) fn latest_password(&self) -> Option<(&str, &[u8])> {
        self.issued
            .last()
            .map(|issued| (issued.text.as_str(), issued.raw.as_slice()))
    }
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::super::test_support::settled;
    use super::*;

    #[test]
    fn a_mode_reply_is_recorded_only_when_it_is_well_framed() {
        let mut ledger = settled();
        ledger.record_write(b"\x1b[?5522;2$y");
        assert_eq!(ledger.mode_replies, [2]);
        assert_eq!(ledger.faults.len(), 0);

        // A `+` is an intermediate byte, and a digit may not follow one: the
        // reply is malformed, so it is a fault and no mode answer.
        ledger.record_write(b"\x1b[?5522;+2$y");
        assert_eq!(ledger.mode_replies, [2], "the malformed reply records none");
        assert_eq!(ledger.faults.len(), 1);
        assert!(matches!(ledger.faults[0].1, FramingFault::Reply(_)));
    }
}
