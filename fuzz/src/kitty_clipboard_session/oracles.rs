// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The oracles: the rules the emulator is held to, checked against a settled ledger.

use super::ledger::{Expectation, Ledger, Quiescence, RawInput};
use super::ops::{DATA_MARKER, MIME_MARKER, NAME_MARKER, PW_MARKER, TEXT_MARKER};
use super::packets::{FramingFault, RequestKind, WireStatus};
use crate::log_spellings::break_shown_spellings;
use freminal_common::base64;
use freminal_terminal_emulator::io::KittyClipboardStatus;
use freminal_terminal_emulator::terminal_handler::{
    MAX_KITTY_CLIPBOARD_READ_TYPES, MAX_KITTY_CLIPBOARD_WRITE_BYTES,
    MAX_KITTY_CLIPBOARD_WRITE_TYPES, MAX_PENDING_CONSENTS,
};
use std::collections::HashMap;

/// `written <= WRITTEN_BASE + WRITTEN_PER_FED * fed + WRITTEN_PER_SUPPLIED *
/// supplied + WRITTEN_PER_OP * ops`.
const WRITTEN_BASE: usize = 4096;

const WRITTEN_PER_FED: usize = 4;

const WRITTEN_PER_SUPPLIED: usize = 2;

const WRITTEN_PER_OP: usize = 1024;

/// One operation may add at most `COMMANDS_BASE + fed` window commands: a byte
/// can cause one on its own (every BEL rings the bell), but no more.
const COMMANDS_BASE: usize = 8;

/// What a needle stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeedleKind {
    /// Clipboard data.
    Data,
    /// A MIME name.
    Mime,
    /// A request's `pw`.
    Password,
    /// A request's `name`.
    Name,
    /// A password a paste event issued.
    IssuedPassword,
    /// Text printed on the screen.
    Text,
}

/// What an oracle found wrong. Never holds payload bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OracleFailure {
    /// The session ended with work outstanding.
    NotQuiescent,
    /// A request got no terminal status.
    MissingStatus {
        /// The operation that issued it.
        op: usize,
        /// Read or write.
        kind: RequestKind,
    },
    /// A request got more terminal statuses than it is owed.
    ExtraStatus {
        /// The operation that issued it.
        op: usize,
        /// Read or write.
        kind: RequestKind,
        /// How many it got.
        count: usize,
    },
    /// The terminal statuses without an `id` do not add up to the requests
    /// without one.
    UntaggedStatuses {
        /// Read or write.
        kind: RequestKind,
        /// At least this many are owed.
        at_least: usize,
        /// At most this many are allowed, when raw bytes cannot add more.
        at_most: Option<usize>,
        /// How many came.
        seen: usize,
    },
    /// A consent answer for an id nobody asked about was taken.
    StaleAnswerAccepted,
    /// A consent answer for a pending id was ignored.
    ConsentAnswerIgnored,
    /// A written reply is malformed.
    Framing {
        /// Index of the written message.
        write: usize,
        /// What is wrong with it.
        fault: FramingFault,
    },
    /// A tagged read was answered out of the order `OK`, `DATA`*, `DONE`.
    ReadSequence {
        /// The operation that issued the read.
        op: usize,
    },
    /// DECRQM `?5522` was answered wrongly.
    ModeReply {
        /// Index of the query.
        query: usize,
        /// The `Ps` it should have got.
        expected: u8,
        /// The `Ps` it got, if it got a reply.
        seen: Option<u8>,
    },
    /// More consent requests were outstanding than the cap.
    ConsentsOutstanding {
        /// The most seen.
        seen: usize,
    },
    /// A read request named more types than the cap.
    ReadTypes {
        /// The most seen.
        seen: usize,
    },
    /// A write handed to the GUI held more bytes than the cap.
    WriteBytes {
        /// The most seen.
        seen: usize,
    },
    /// A write handed to the GUI held more types or aliases than the cap.
    WriteTypes {
        /// The most seen.
        seen: usize,
    },
    /// A log line holds payload.
    PayloadInLog {
        /// Index of the line.
        line: usize,
        /// What leaked.
        needle: NeedleKind,
    },
    /// A window command's `Debug` output holds payload.
    PayloadInCommand {
        /// Index of the command.
        command: usize,
        /// What leaked.
        needle: NeedleKind,
    },
    /// More was written than the input and the GUI's answers can account for.
    WrittenBytes {
        /// Bytes written.
        written: usize,
        /// The bound.
        limit: usize,
    },
    /// One operation caused more window commands than it can account for.
    CommandsPerOp {
        /// The operation.
        op: usize,
        /// Commands it caused.
        commands: usize,
        /// The bound.
        limit: usize,
    },
}

const fn is_terminal(status: WireStatus) -> bool {
    matches!(status, WireStatus::Final(_))
}

/// Every request has exactly one terminal status (`DONE` or an error code),
/// unless an `Exemption` applies, and none has two.
///
/// Statuses without an `id` are counted per kind, not matched to requests.
///
/// # Errors
/// The first request that is missing a status or has too many.
pub(super) fn check_terminal_statuses(ledger: &Ledger) -> Result<(), OracleFailure> {
    if ledger.quiescence == Quiescence::NotReached {
        return Err(OracleFailure::NotQuiescent);
    }
    if ledger.stale_accepted > 0 {
        return Err(OracleFailure::StaleAnswerAccepted);
    }
    if ledger.live_ignored > 0 {
        return Err(OracleFailure::ConsentAnswerIgnored);
    }
    let mut shortfall = Shortfall::default();
    let mut counts = vec![0_usize; ledger.requests.len()];
    let mut untagged = [(RequestKind::Read, 0_usize), (RequestKind::Write, 0_usize)];
    for (_, packet) in &ledger.packets {
        // A paste event is not an answer to a request: it carries a password.
        if !is_terminal(packet.status) || packet.password.is_some() {
            continue;
        }
        match &packet.id {
            Some(id) => {
                if let Some(index) = ledger.by_tag.get(&(packet.kind, id.clone()))
                    && let Some(count) = counts.get_mut(*index)
                {
                    *count += 1;
                }
            }
            None => {
                if let Some((_, count)) = untagged.iter_mut().find(|(kind, _)| *kind == packet.kind)
                {
                    *count += 1;
                }
            }
        }
    }
    for (request, count) in ledger.requests.iter().zip(&counts) {
        if request.tag.is_none() {
            continue;
        }
        let (least, most) = match request.expectation {
            Expectation::OneTerminal => (1, 1),
            Expectation::AtMostOne(_) => (0, 1),
            Expectation::NoReply(_) => (0, 0),
        };
        if *count < least {
            shortfall.add(
                least - *count,
                OracleFailure::MissingStatus {
                    op: request.op,
                    kind: request.kind,
                },
            );
        }
        if *count > most {
            return Err(OracleFailure::ExtraStatus {
                op: request.op,
                kind: request.kind,
                count: *count,
            });
        }
    }
    for (kind, seen) in untagged {
        check_untagged(ledger, kind, seen, &mut shortfall)?;
    }
    match shortfall.first {
        Some(failure)
            if shortfall.count > usize::try_from(ledger.dropped_replies).unwrap_or(usize::MAX) =>
        {
            Err(failure)
        }
        _ => Ok(()),
    }
}

/// How many terminal statuses are missing, and the first request found short.
/// The reply queue counts what it drops, so a shortfall up to that count is
/// accounted for.
#[derive(Default)]
struct Shortfall {
    count: usize,
    first: Option<OracleFailure>,
}

impl Shortfall {
    fn add(&mut self, missing: usize, failure: OracleFailure) {
        self.count = self.count.saturating_add(missing);
        self.first.get_or_insert(failure);
    }
}

fn check_untagged(
    ledger: &Ledger,
    kind: RequestKind,
    seen: usize,
    shortfall: &mut Shortfall,
) -> Result<(), OracleFailure> {
    let mut at_least = 0_usize;
    let mut at_most = 0_usize;
    for request in ledger
        .requests
        .iter()
        .filter(|request| request.kind == kind && request.tag.is_none())
    {
        match request.expectation {
            Expectation::OneTerminal => {
                at_least += 1;
                at_most += 1;
            }
            Expectation::AtMostOne(_) => at_most += 1,
            Expectation::NoReply(_) => {}
        }
    }
    let bounded_above = ledger.raw == RawInput::NotUsed;
    let failure = OracleFailure::UntaggedStatuses {
        kind,
        at_least,
        at_most: bounded_above.then_some(at_most),
        seen,
    };
    if bounded_above && seen > at_most {
        return Err(failure);
    }
    if seen < at_least {
        shortfall.add(at_least - seen, failure);
    }
    Ok(())
}

/// Every written packet is well formed, an `OSC 5522` packet has the
/// documented layout, and every tagged read reply is `OK`, then `DATA`
/// packets, then `DONE`, or one error status.
///
/// DECRQM `?5522` is answered with 1 while the mode is set and 2 while it is
/// reset (checked only when no raw bytes could have changed the mode).
///
/// # Errors
/// The first malformed packet or out-of-order read reply.
pub(super) fn check_framing(ledger: &Ledger) -> Result<(), OracleFailure> {
    if let Some((write, fault)) = ledger.faults.first() {
        return Err(OracleFailure::Framing {
            write: *write,
            fault: *fault,
        });
    }
    check_read_sequences(ledger)?;
    check_mode_replies(ledger)
}

#[derive(Clone, Copy)]
enum ReadSequence {
    Start,
    Open,
    Closed,
}

fn check_read_sequences(ledger: &Ledger) -> Result<(), OracleFailure> {
    let mut open_reads: HashMap<&str, ReadSequence> = HashMap::new();
    for (_, packet) in &ledger.packets {
        let (RequestKind::Read, Some(id)) = (packet.kind, &packet.id) else {
            continue;
        };
        let seen = open_reads.entry(id.as_str()).or_insert(ReadSequence::Start);
        let next = match (*seen, packet.status) {
            (ReadSequence::Start, WireStatus::Ok) | (ReadSequence::Open, WireStatus::Data) => {
                Some(ReadSequence::Open)
            }
            (ReadSequence::Start, WireStatus::Final(code))
                if code != KittyClipboardStatus::Done =>
            {
                Some(ReadSequence::Closed)
            }
            (ReadSequence::Open, WireStatus::Final(KittyClipboardStatus::Done)) => {
                Some(ReadSequence::Closed)
            }
            _ => None,
        };
        let Some(next) = next else {
            let op = ledger
                .by_tag
                .get(&(RequestKind::Read, id.clone()))
                .and_then(|index| ledger.requests.get(*index))
                .map_or(0, |request| request.op);
            return Err(OracleFailure::ReadSequence { op });
        };
        *seen = next;
    }
    Ok(())
}

fn check_mode_replies(ledger: &Ledger) -> Result<(), OracleFailure> {
    if ledger.raw == RawInput::Used {
        return Ok(());
    }
    for (query, expected) in ledger.mode_queries.iter().enumerate() {
        let Some(expected) = expected else { continue };
        let seen = ledger.mode_replies.get(query).copied();
        if seen != Some(*expected) {
            return Err(OracleFailure::ModeReply {
                query,
                expected: *expected,
                seen,
            });
        }
    }
    Ok(())
}

/// The terminal's caps hold.
///
/// At most [`MAX_PENDING_CONSENTS`] consent requests
/// outstanding, at most [`MAX_KITTY_CLIPBOARD_READ_TYPES`] types in a read the
/// GUI is asked to serve (the read answer streams what the GUI supplied, and
/// the fake GUI never supplies more than was asked), and no write handed to
/// the GUI holds more than [`MAX_KITTY_CLIPBOARD_WRITE_BYTES`] bytes or
/// [`MAX_KITTY_CLIPBOARD_WRITE_TYPES`] types or aliases.
///
/// # Errors
/// The first cap that was exceeded.
pub(super) const fn check_caps(ledger: &Ledger) -> Result<(), OracleFailure> {
    if ledger.max_outstanding_consents > MAX_PENDING_CONSENTS {
        return Err(OracleFailure::ConsentsOutstanding {
            seen: ledger.max_outstanding_consents,
        });
    }
    if ledger.max_read_request_types > MAX_KITTY_CLIPBOARD_READ_TYPES {
        return Err(OracleFailure::ReadTypes {
            seen: ledger.max_read_request_types,
        });
    }
    if ledger.max_write_bytes > MAX_KITTY_CLIPBOARD_WRITE_BYTES {
        return Err(OracleFailure::WriteBytes {
            seen: ledger.max_write_bytes,
        });
    }
    if ledger.max_write_types > MAX_KITTY_CLIPBOARD_WRITE_TYPES {
        return Err(OracleFailure::WriteTypes {
            seen: ledger.max_write_types,
        });
    }
    Ok(())
}

/// A string that must appear in no log line and no window command's `Debug`
/// output, with what it stands for.
struct Needle {
    kind: NeedleKind,
    text: String,
}

/// Every spelling of `marker` a log might use: the text, its base64 (padded,
/// unpadded, and the characters that depend only on the marker at each of the
/// three alignments), the hex a dump prints (spaced and not) and the decimal
/// list a `{:?}` of bytes prints.
fn spellings(marker: &[u8]) -> Vec<String> {
    let mut out = vec![String::from_utf8_lossy(marker).into_owned()];
    let padded = base64::encode(marker);
    out.push(padded.trim_end_matches('=').to_owned());
    out.push(padded);
    for lead in 0..3_usize {
        let mut shifted = vec![0_u8; lead];
        shifted.extend_from_slice(marker);
        let whole_groups = shifted.len() / 3;
        let encoded = base64::encode(&shifted);
        if let Some(stable) = encoded.get(4..whole_groups * 4)
            && !stable.is_empty()
        {
            out.push(stable.to_owned());
        }
    }
    let hex: Vec<String> = marker.iter().map(|b| format!("{b:02x}")).collect();
    out.push(hex.join(" "));
    out.push(hex.concat());
    let decimal: Vec<String> = marker.iter().map(u8::to_string).collect();
    out.push(decimal.join(", "));
    out
}

/// Break every spelling of a marker or issued password in `bytes`, in every
/// shape the terminal shows raw bytes in (the log trace's rendering, the bytes
/// with controls removed as a string body keeps them, and hex-decoded names),
/// so raw fuzzer bytes never carry one: the terminal may log or carry bytes it
/// could not parse, and a line or command that echoes the fuzzer's own bytes
/// holds no payload even when it spells a marker. The oracle then only finds a
/// marker the terminal took from a request the harness built.
pub(super) fn break_spellings(bytes: Vec<u8>, ledger: &Ledger) -> Vec<u8> {
    let texts: Vec<String> = needles(ledger).into_iter().map(|n| n.text).collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    break_shown_spellings(bytes, &texts)
}

fn needles(ledger: &Ledger) -> Vec<Needle> {
    let mut out = Vec::new();
    let mime_marker = MIME_MARKER.as_bytes();
    for (kind, marker) in [
        (NeedleKind::Data, DATA_MARKER),
        (NeedleKind::Mime, mime_marker),
        (NeedleKind::Password, PW_MARKER),
        (NeedleKind::Name, NAME_MARKER),
        (NeedleKind::Text, TEXT_MARKER),
    ] {
        out.extend(
            spellings(marker)
                .into_iter()
                .map(|text| Needle { kind, text }),
        );
    }
    for issued in &ledger.issued {
        let hex: Vec<String> = issued.raw.iter().map(|b| format!("{b:02x}")).collect();
        let decimal: Vec<String> = issued.raw.iter().map(u8::to_string).collect();
        for text in [
            issued.text.clone(),
            issued.text.trim_end_matches('=').to_owned(),
            hex.join(" "),
            decimal.join(", "),
        ] {
            out.push(Needle {
                kind: NeedleKind::IssuedPassword,
                text,
            });
        }
    }
    out.retain(|needle| !needle.text.is_empty());
    out
}

/// No log line, at any level, and no window command's `Debug` output holds a
/// clipboard payload, a MIME name, a `name` or a `pw` the harness generated, or
/// text it printed on the screen, in any spelling, nor a password a paste event
/// issued.
///
/// # Errors
/// The first line or command that holds one.
pub(super) fn check_no_payload(ledger: &Ledger) -> Result<(), OracleFailure> {
    let needles = needles(ledger);
    for (line, text) in ledger.logs.iter().enumerate() {
        if let Some(needle) = needles.iter().find(|n| text.contains(n.text.as_str())) {
            return Err(OracleFailure::PayloadInLog {
                line,
                needle: needle.kind,
            });
        }
    }
    for (command, entry) in ledger.commands.iter().enumerate() {
        let hit = needles
            .iter()
            .find(|needle| entry.text.contains(needle.text.as_str()));
        if let Some(needle) = hit {
            return Err(OracleFailure::PayloadInCommand {
                command,
                needle: needle.kind,
            });
        }
    }
    Ok(())
}

/// The bytes written are bounded by a linear function of the bytes fed plus
/// what the fake GUI supplied, and no operation causes more window commands
/// than its size can account for.
///
/// # Errors
/// The first bound that is exceeded.
pub(super) fn check_bounded(ledger: &Ledger) -> Result<(), OracleFailure> {
    let limit = WRITTEN_BASE
        .saturating_add(WRITTEN_PER_FED.saturating_mul(ledger.fed_bytes))
        .saturating_add(WRITTEN_PER_SUPPLIED.saturating_mul(ledger.supplied_bytes))
        .saturating_add(WRITTEN_PER_OP.saturating_mul(ledger.samples.len()));
    if ledger.written_bytes > limit {
        return Err(OracleFailure::WrittenBytes {
            written: ledger.written_bytes,
            limit,
        });
    }
    for (op, sample) in ledger.samples.iter().enumerate() {
        let limit = COMMANDS_BASE.saturating_add(sample.fed);
        if sample.commands > limit {
            return Err(OracleFailure::CommandsPerOp {
                op,
                commands: sample.commands,
                limit,
            });
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::super::ledger::{CommandText, Exemption};
    use super::super::test_support::{done, settled};
    use super::*;
    use freminal_common::buffer_states::consent::ClipboardLocation as ConsentLocation;
    use freminal_common::buffer_states::consent::{
        ClipboardOperation, ConsentId, ConsentProtocol, SessionChoice,
    };
    use freminal_common::buffer_states::window_manipulation::WindowManipulation;

    #[test]
    fn a_request_without_a_status_fails_the_status_oracle() {
        let mut ledger = settled();
        ledger.issue(
            RequestKind::Write,
            Some("a".into()),
            3,
            Expectation::OneTerminal,
        );
        assert_eq!(
            check_terminal_statuses(&ledger),
            Err(OracleFailure::MissingStatus {
                op: 3,
                kind: RequestKind::Write
            })
        );
        ledger.record_write(&done("write", "a"));
        assert_eq!(check_terminal_statuses(&ledger), Ok(()));
    }

    #[test]
    fn two_statuses_for_one_request_fail_the_status_oracle() {
        let mut ledger = settled();
        ledger.issue(
            RequestKind::Read,
            Some("a".into()),
            1,
            Expectation::OneTerminal,
        );
        ledger.record_write(&done("read", "a"));
        ledger.record_write(&done("read", "a"));
        assert_eq!(
            check_terminal_statuses(&ledger),
            Err(OracleFailure::ExtraStatus {
                op: 1,
                kind: RequestKind::Read,
                count: 2
            })
        );
    }

    #[test]
    fn a_reply_to_a_request_owed_none_fails_the_status_oracle() {
        let mut ledger = settled();
        ledger.issue(
            RequestKind::Read,
            Some("a".into()),
            0,
            Expectation::NoReply(Exemption::InvalidRead),
        );
        ledger.record_write(&done("read", "a"));
        assert!(matches!(
            check_terminal_statuses(&ledger),
            Err(OracleFailure::ExtraStatus { .. })
        ));
    }

    #[test]
    fn an_exempt_request_may_go_unanswered() {
        let mut ledger = settled();
        let index = ledger.issue(
            RequestKind::Write,
            Some("a".into()),
            0,
            Expectation::OneTerminal,
        );
        ledger.relax(index, Exemption::WriteReplaced);
        assert_eq!(check_terminal_statuses(&ledger), Ok(()));
    }

    #[test]
    fn an_unsettled_session_fails_the_status_oracle() {
        assert_eq!(
            check_terminal_statuses(&Ledger::new()),
            Err(OracleFailure::NotQuiescent)
        );
    }

    #[test]
    fn untagged_statuses_are_counted_per_kind() {
        let mut ledger = settled();
        ledger.issue(RequestKind::Read, None, 0, Expectation::OneTerminal);
        assert!(matches!(
            check_terminal_statuses(&ledger),
            Err(OracleFailure::UntaggedStatuses { seen: 0, .. })
        ));
        ledger.record_write(b"\x1b]5522;type=read:status=EBUSY\x1b\\");
        assert_eq!(check_terminal_statuses(&ledger), Ok(()));
        ledger.record_write(b"\x1b]5522;type=read:status=DONE\x1b\\");
        assert!(matches!(
            check_terminal_statuses(&ledger),
            Err(OracleFailure::UntaggedStatuses { seen: 2, .. })
        ));
        ledger.note_raw();
        assert_eq!(
            check_terminal_statuses(&ledger),
            Ok(()),
            "raw bytes lift the upper bound"
        );
    }

    fn two_unanswered_writes(dropped: u64) -> Ledger {
        let mut ledger = Ledger::new();
        for op in 0..2 {
            ledger.issue(
                RequestKind::Write,
                Some(format!("w{op}")),
                op,
                Expectation::OneTerminal,
            );
        }
        ledger.finish(Quiescence::Reached, dropped);
        ledger
    }

    #[test]
    fn a_dropped_reply_excuses_exactly_one_missing_status() {
        let mut ledger = two_unanswered_writes(1);
        assert!(matches!(
            check_terminal_statuses(&ledger),
            Err(OracleFailure::MissingStatus { .. })
        ));
        ledger.record_write(&done("write", "w0"));
        assert_eq!(check_terminal_statuses(&ledger), Ok(()));
        assert!(matches!(
            check_terminal_statuses(&two_unanswered_writes(0)),
            Err(OracleFailure::MissingStatus { .. })
        ));
        assert_eq!(check_terminal_statuses(&two_unanswered_writes(2)), Ok(()));
    }

    #[test]
    fn a_dropped_reply_never_excuses_an_extra_status() {
        let mut ledger = two_unanswered_writes(5);
        ledger.record_write(&done("write", "w0"));
        ledger.record_write(&done("write", "w0"));
        assert!(matches!(
            check_terminal_statuses(&ledger),
            Err(OracleFailure::ExtraStatus { .. })
        ));
    }

    #[test]
    fn dropped_replies_also_cover_the_untagged_shortfall() {
        let mut ledger = Ledger::new();
        ledger.issue(RequestKind::Read, None, 0, Expectation::OneTerminal);
        ledger.issue(
            RequestKind::Read,
            Some("a".into()),
            1,
            Expectation::OneTerminal,
        );
        ledger.finish(Quiescence::Reached, 1);
        assert!(matches!(
            check_terminal_statuses(&ledger),
            Err(OracleFailure::UntaggedStatuses { .. } | OracleFailure::MissingStatus { .. })
        ));
        ledger.record_write(&done("read", "a"));
        assert_eq!(check_terminal_statuses(&ledger), Ok(()));
    }

    #[test]
    fn a_paste_event_is_not_a_request_status() {
        let mut ledger = settled();
        ledger.record_write(b"\x1b]5522;type=read:status=DONE:pw=AAECAwQFBgcICQoLDA0ODw==\x1b\\");
        assert_eq!(check_terminal_statuses(&ledger), Ok(()));
    }

    #[test]
    fn a_malformed_packet_fails_the_framing_oracle() {
        let mut ledger = settled();
        ledger.record_write(b"\x1b]5522;type=read:status=NOPE\x1b\\");
        assert_eq!(
            check_framing(&ledger),
            Err(OracleFailure::Framing {
                write: 0,
                fault: FramingFault::Status
            })
        );
    }

    #[test]
    fn a_read_reply_out_of_order_fails_the_framing_oracle() {
        let mut ledger = settled();
        ledger.issue(
            RequestKind::Read,
            Some("a".into()),
            4,
            Expectation::OneTerminal,
        );
        ledger.record_write(b"\x1b]5522;type=read:status=DONE:id=a\x1b\\");
        assert_eq!(
            check_framing(&ledger),
            Err(OracleFailure::ReadSequence { op: 4 })
        );
        let mut good = settled();
        good.issue(
            RequestKind::Read,
            Some("a".into()),
            4,
            Expectation::OneTerminal,
        );
        good.record_write(b"\x1b]5522;type=read:status=OK:id=a\x1b\\");
        good.record_write(b"\x1b]5522;type=read:status=DATA:id=a:mime=AA==;AA==\x1b\\");
        good.record_write(b"\x1b]5522;type=read:status=DONE:id=a\x1b\\");
        assert_eq!(check_framing(&good), Ok(()));
    }

    #[test]
    fn a_wrong_mode_reply_fails_the_framing_oracle() {
        let mut ledger = settled();
        ledger.note_mode_query(Some(2));
        assert_eq!(
            check_framing(&ledger),
            Err(OracleFailure::ModeReply {
                query: 0,
                expected: 2,
                seen: None
            })
        );
        ledger.record_write(b"\x1b[?5522;1$y");
        assert!(matches!(
            check_framing(&ledger),
            Err(OracleFailure::ModeReply { seen: Some(1), .. })
        ));
    }

    #[test]
    fn each_cap_is_enforced() {
        let mut ledger = settled();
        assert_eq!(check_caps(&ledger), Ok(()));
        ledger.note_outstanding_consents(MAX_PENDING_CONSENTS + 1);
        assert!(matches!(
            check_caps(&ledger),
            Err(OracleFailure::ConsentsOutstanding { .. })
        ));
        let mut ledger = settled();
        ledger.max_read_request_types = MAX_KITTY_CLIPBOARD_READ_TYPES + 1;
        assert!(matches!(
            check_caps(&ledger),
            Err(OracleFailure::ReadTypes { .. })
        ));
        let mut ledger = settled();
        ledger.max_write_bytes = MAX_KITTY_CLIPBOARD_WRITE_BYTES + 1;
        assert!(matches!(
            check_caps(&ledger),
            Err(OracleFailure::WriteBytes { .. })
        ));
        let mut ledger = settled();
        ledger.max_write_types = MAX_KITTY_CLIPBOARD_WRITE_TYPES + 1;
        assert!(matches!(
            check_caps(&ledger),
            Err(OracleFailure::WriteTypes { .. })
        ));
    }

    #[test]
    fn payload_in_a_log_fails_in_every_spelling() {
        let marker = DATA_MARKER;
        let b64 = base64::encode(marker);
        let hex: Vec<String> = marker.iter().map(|b| format!("{b:02x}")).collect();
        let dec: Vec<String> = marker.iter().map(u8::to_string).collect();
        for text in [
            String::from_utf8_lossy(marker).into_owned(),
            b64.clone(),
            b64.trim_end_matches('=').to_owned(),
            hex.join(" "),
            dec.join(", "),
        ] {
            let mut ledger = settled();
            ledger.set_logs(vec!["fine".into(), format!("read: {text}")]);
            assert_eq!(
                check_no_payload(&ledger),
                Err(OracleFailure::PayloadInLog {
                    line: 1,
                    needle: NeedleKind::Data
                }),
                "{text}"
            );
        }
        let mut clean = settled();
        clean.set_logs(vec!["read of 3 types".into()]);
        assert_eq!(check_no_payload(&clean), Ok(()));
    }

    #[test]
    fn a_shifted_base64_spelling_of_a_name_is_found() {
        let shifted = base64::encode(&[b"ab".as_slice(), NAME_MARKER].concat());
        let mut ledger = settled();
        ledger.set_logs(vec![shifted]);
        assert!(matches!(
            check_no_payload(&ledger),
            Err(OracleFailure::PayloadInLog {
                needle: NeedleKind::Name,
                ..
            })
        ));
    }

    #[test]
    fn printed_text_in_a_log_fails() {
        let mut ledger = settled();
        ledger.set_logs(vec![format!(
            "Invalid ANSI sequence; recent={}\\x1b%q",
            String::from_utf8_lossy(TEXT_MARKER)
        )]);
        assert_eq!(
            check_no_payload(&ledger),
            Err(OracleFailure::PayloadInLog {
                line: 0,
                needle: NeedleKind::Text
            })
        );
    }

    #[test]
    fn payload_in_a_window_command_fails_in_every_marker_kind() {
        for (marker, kind) in [
            (MIME_MARKER.as_bytes(), NeedleKind::Mime),
            (NAME_MARKER, NeedleKind::Name),
            (DATA_MARKER, NeedleKind::Data),
            (PW_MARKER, NeedleKind::Password),
            (TEXT_MARKER, NeedleKind::Text),
        ] {
            let mut ledger = settled();
            ledger.commands.push(CommandText {
                text: format!("Thing({})", String::from_utf8_lossy(marker)),
            });
            assert_eq!(
                check_no_payload(&ledger),
                Err(OracleFailure::PayloadInCommand {
                    command: 0,
                    needle: kind
                })
            );
        }
    }

    #[test]
    fn a_consent_request_for_a_marked_name_prints_no_marker() {
        let mut ledger = settled();
        ledger.note_command(&WindowManipulation::RequestConsent {
            id: ConsentId::new(1),
            protocol: ConsentProtocol::clipboard(
                ClipboardOperation::Read,
                ConsentLocation::Clipboard,
                Some(&String::from_utf8_lossy(NAME_MARKER)),
            ),
            session: SessionChoice::Offered,
        });
        assert_eq!(check_no_payload(&ledger), Ok(()));
    }

    #[test]
    fn an_issued_password_must_not_be_logged() {
        let mut ledger = settled();
        ledger.record_write(b"\x1b]5522;type=read:status=OK:pw=AAECAwQFBgcICQoLDA0ODw==\x1b\\");
        ledger.set_logs(vec!["pw AAECAwQFBgcICQoLDA0ODw==".into()]);
        assert!(matches!(
            check_no_payload(&ledger),
            Err(OracleFailure::PayloadInLog {
                needle: NeedleKind::IssuedPassword,
                ..
            })
        ));
    }

    #[test]
    fn output_far_past_the_input_fails_the_bound() {
        let mut ledger = settled();
        ledger.note_op(10, 0);
        assert_eq!(check_bounded(&ledger), Ok(()));
        ledger.record_write(&vec![b'x'; WRITTEN_BASE + WRITTEN_PER_OP + 100]);
        assert!(matches!(
            check_bounded(&ledger),
            Err(OracleFailure::WrittenBytes { .. })
        ));
        let mut commands = settled();
        commands.note_op(5, COMMANDS_BASE + 6);
        assert!(matches!(
            check_bounded(&commands),
            Err(OracleFailure::CommandsPerOp { op: 0, .. })
        ));
    }

    #[test]
    fn a_run_of_one_marker_is_broken_to_its_last_copy_and_clean_input_is_untouched() {
        let ledger = settled();
        let mut title = b"\x1b]2;".to_vec();
        for _ in 0..9 {
            title.extend_from_slice(DATA_MARKER);
        }
        title.push(0x07);
        let broken = break_spellings(title.clone(), &ledger);
        assert_eq!(broken.len(), title.len());
        assert!(
            !broken
                .windows(DATA_MARKER.len())
                .any(|window| window == DATA_MARKER),
            "a copy survives"
        );
        let clean = b"\x1b]2;a title\x07".to_vec();
        assert_eq!(break_spellings(clean.clone(), &ledger), clean);
    }

    #[test]
    fn a_control_byte_cannot_start_a_hex_spelling_in_the_log_rendering() {
        // `\x14` renders with a `4`; the hex of the marker without its first
        // digit then completes the spelling in the log, not in the raw bytes.
        let ledger = settled();
        let hex: String = DATA_MARKER
            .iter()
            .flat_map(|byte| [byte >> 4, byte & 0x0f])
            .filter_map(|nibble| char::from_digit(u32::from(nibble), 16))
            .collect();
        let mut raw = vec![0x14];
        raw.extend_from_slice(hex.get(1..).unwrap_or_default().as_bytes());
        let rendered = |bytes: &[u8]| {
            freminal_terminal_emulator::ansi_components::tracer::escape_sequence_for_log(bytes)
        };
        assert!(rendered(&raw).contains(&hex), "the case spells the marker");
        let broken = break_spellings(raw.clone(), &ledger);
        assert_eq!(broken.len(), raw.len());
        assert_eq!(broken.first(), Some(&0x14));
        let shown = rendered(&broken);
        for needle in needles(&ledger) {
            assert!(!shown.contains(&needle.text), "{:?} survives", needle.kind);
        }
    }

    #[test]
    fn every_needle_is_long_enough_to_hold_a_byte_the_rendering_shows_as_itself() {
        // An escape adds at most three characters that are not `\\`: `xNN`.
        let ledger = settled();
        for needle in needles(&ledger) {
            assert!(
                needle.text.len() >= 4,
                "{:?} needle {:?} is too short",
                needle.kind,
                needle.text
            );
            assert!(
                !needle.text.contains('\\'),
                "{:?} holds a backslash",
                needle.kind
            );
        }
    }

    #[test]
    fn raw_bytes_lose_every_spelling_of_a_marker() {
        let ledger = settled();
        let mut text = Vec::new();
        for marker in [
            DATA_MARKER,
            NAME_MARKER,
            PW_MARKER,
            MIME_MARKER.as_bytes(),
            TEXT_MARKER,
        ] {
            for spelling in spellings(marker) {
                text.extend_from_slice(spelling.as_bytes());
                text.push(b' ');
            }
        }
        let broken = break_spellings(text.clone(), &ledger);
        assert_eq!(broken.len(), text.len());
        assert_ne!(broken, text);
        for needle in needles(&ledger) {
            assert!(
                !broken
                    .windows(needle.text.len())
                    .any(|w| w == needle.text.as_bytes()),
                "{:?} survives",
                needle.kind
            );
        }
        assert_eq!(
            break_spellings(b"nothing here".to_vec(), &ledger),
            b"nothing here"
        );
    }
}
