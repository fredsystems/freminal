// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The ledger of what happened, and the oracles that judge it.

use super::fixture::{FIXTURE_PREFIX, Snapshot, differences};
use super::ops::{
    DATA_MARKER, ID_PREFIX, LINK_MARKER, NAME_MARKER, PASSWORD, PROBE_ID, WRONG_PASSWORD,
};
use crate::log_spellings::break_shown_spellings;
use freminal_common::base64;
use freminal_common::buffer_states::file_transfer::MAX_FT_DATA_BYTES;
use freminal_terminal_emulator::terminal_handler::{
    MAX_FT_SESSIONS_PER_DIRECTION, MAX_PACED_BYTES_PER_PUMP,
};
use std::collections::{HashMap, HashSet};

/// One mebibyte.
const MIB: u64 = 1024 * 1024;

/// What one measured window is: a call to the pump, or a command the handler
/// acts on, which also runs the first step of the entry pump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    /// One call to the pump: one step per live session.
    Pump,
    /// One command: up to two steps per live session.
    Command,
}

/// The work one live session's jobs may do in one pump.
///
/// The bound the handler documents at `file_transfer_work_done` is, per live
/// session and per pump:
///
/// - receive, delta: `DELTA_WORK_PER_YIELD` (1 MiB) plus one generator step
///   (`2 * MAX_RSYNC_BLOCK_SIZE` and a byte): 3 MiB and a byte;
/// - receive, data: 1 MiB plus a chunk; a plain file, which never yields, is
///   bounded by the pump's output (`MAX_PACED_BYTES_PER_PUMP`) plus a chunk;
/// - receive, signature: 2 MiB;
/// - send, applying a delta packet: one step copies at most `MAX_COPY_PER_FEED`
///   (1 MiB) plus one block (1 MiB), and writes the held packet's literals, at
///   most about 4 MiB once inflated (the literals are written once, in
///   whichever steps): 6 MiB.
///
/// The send figure is the larger, so it is the bound for any live session (the
/// handler reports one session count, not one per direction), plus 8 KiB of
/// slack for the byte the delta bound adds and one chunk.
pub const WORK_PER_PUMP: u64 = 6 * MIB + 8192;

/// The work one live session's jobs may do in one command: the command runs the
/// first step of the entry pump, so a send session can hold two steps,
/// `2 * 2 MiB + 4 MiB`, and a receive session `2 * 3 MiB`.
pub const WORK_PER_COMMAND: u64 = 8 * MIB + 8192;

/// The filesystem calls one live session's listing may make in one pump: 512
/// per time its source is asked for a chunk (`FT_LISTING_STEPS_PER_PUMP`).
pub const LISTING_STEPS_PER_PUMP: u64 = 512;

/// The same for one command, which also runs the entry pump.
pub const LISTING_STEPS_PER_COMMAND: u64 = 2 * 512;

/// One packet's room beyond the pump's byte bound: a data packet is at most
/// 4096 bytes of data, and a listing entry carries a path of up to 4096 bytes
/// as base64 beside its other keys.
pub const PACKET_ROOM: usize = 16 * 1024;

/// The session-level statuses after which a session is gone, so no second one
/// may follow: the client's cancel, the user's refusal or a policy refusal,
/// and the consent that could not be asked.
const ENDS_SESSION: [&str; 3] = ["CANCELED", "EPERM", "EBUSY"];

/// Keys a reply may carry: the kitten aborts on any key it does not know.
const REPLY_KEYS: [&str; 12] = [
    "ac", "id", "fid", "st", "sz", "tt", "n", "d", "pr", "mod", "prm", "ft",
];

/// What a needle stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeedleKind {
    /// File data.
    Data,
    /// A file name.
    Name,
    /// A link target.
    Link,
    /// A password.
    Password,
    /// A session id.
    SessionId,
    /// The fixture's own path.
    LocalPath,
}

/// What is wrong with a written packet. Never holds a payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramingFault {
    /// Not `ESC ] 5113 ;` and `ESC \`.
    Frame,
    /// A byte that is not printable ASCII.
    NotPrintable,
    /// An item that is not `key=value`.
    Item,
    /// A key the kitten does not know.
    UnknownKey,
    /// Padding (`=`) in a value.
    Padding,
    /// `ac` is missing, not first, or not a reply action.
    Action,
    /// An `id` that does not start the way the harness's ids do.
    ForeignId,
    /// No `id`: every reply names its session.
    MissingId,
    /// An `id` of the harness's form that names no session it started.
    UnknownId,
    /// A `st` that is not base64 of a status.
    Status,
    /// A status text that holds a path.
    StatusPath,
    /// A `d` that is not base64 or holds more than one packet may.
    Data,
}

/// What an oracle found wrong. Never holds a payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OracleFailure {
    /// Something under `outside/` or at the fixture's top level changed.
    OutsideChanged {
        /// How many entries differ.
        entries: usize,
    },
    /// An entry in `root/` has a setuid or setgid bit.
    SetId {
        /// How many.
        entries: usize,
    },
    /// A staged file was left behind after the program ended.
    StagedLeft {
        /// How many.
        files: usize,
    },
    /// A session was live after the program ended.
    SessionsLeft {
        /// How many.
        sessions: usize,
    },
    /// The settle loop gave up.
    NotQuiescent,
    /// More sessions were live in one direction than it may hold.
    SessionCap {
        /// The direction.
        direction: Direction,
        /// How many were live in it.
        live: usize,
    },
    /// A session got two terminal statuses.
    ExtraStatus {
        /// The operation that started it.
        op: usize,
        /// How many it got.
        count: usize,
    },
    /// A session the harness knows was cancelled got no `CANCELED`.
    MissingCanceled {
        /// The operation that started it.
        op: usize,
    },
    /// A session the user refused got no refusal.
    MissingRefusal {
        /// The operation that started it.
        op: usize,
    },
    /// A written packet is malformed.
    Framing {
        /// Index of the packet.
        write: usize,
        /// What is wrong.
        fault: FramingFault,
    },
    /// A log line holds something it must not.
    LeakInLog {
        /// Index of the line.
        line: usize,
        /// What leaked.
        needle: NeedleKind,
    },
    /// A window command's `Debug` output holds something it must not.
    LeakInCommand {
        /// Index of the command.
        command: usize,
        /// What leaked.
        needle: NeedleKind,
    },
    /// One pump wrote more than its bound.
    PumpBytes {
        /// Bytes written.
        written: usize,
        /// The bound.
        limit: usize,
    },
    /// A window did more work than the live sessions can account for.
    Work {
        /// The operation.
        op: usize,
        /// Bytes of work.
        done: u64,
        /// The bound.
        limit: u64,
    },
    /// A window made more listing calls than the live sessions can account for.
    ListingSteps {
        /// The operation.
        op: usize,
        /// Calls made.
        done: u64,
        /// The bound.
        limit: u64,
    },
}

/// Which way a session moves data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// The program sends files here.
    Send,
    /// The program reads files from here.
    Receive,
}

/// What the harness knows a session must end with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owed {
    /// Nothing in particular.
    Nothing,
    /// A `CANCELED`: the harness cancelled it while it was live, at quiet 0.
    Canceled,
    /// A refusal: the user refused it, at quiet 0.
    Refused,
}

/// One session the harness started.
#[derive(Debug, Clone)]
pub struct SessionRecord {
    /// Its id on the wire.
    pub id: String,
    /// Which way it moves data.
    pub direction: Direction,
    /// Its quiet level.
    pub quiet: u8,
    /// The operation that started it.
    pub op: usize,
    /// What it is owed.
    pub owed: Owed,
    /// Whether the harness reused its id or a file id, so statuses cannot be
    /// attributed to one session or file.
    pub ambiguous: bool,
}

/// A written packet, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// The `ac`.
    pub action: String,
    /// The `id`.
    pub id: Option<String>,
    /// The `fid`.
    pub fid: Option<String>,
    /// The decoded `st`.
    pub status: Option<String>,
}

impl Packet {
    fn is_final_status(&self) -> bool {
        self.action == "status"
            && self.status.as_deref().is_some_and(|status| {
                let code = status.split(':').next().unwrap_or_default();
                !matches!(code, "STARTED" | "PROGRESS")
            })
    }
}

/// Everything the oracles read.
#[derive(Debug, Default)]
pub struct Ledger {
    /// Every session started, in order.
    pub sessions: Vec<SessionRecord>,
    /// Every packet that holds `5113`, parsed.
    pub packets: Vec<Packet>,
    /// Faults found while parsing.
    pub faults: Vec<(usize, FramingFault)>,
    /// Captured log lines.
    pub logs: Vec<String>,
    /// `Debug` output of every window command.
    pub commands: Vec<String>,
    /// Failures noted as they happened (bounds checked per window).
    pub noted: Vec<OracleFailure>,
    /// The largest ratio of work to bound seen, in parts per thousand.
    pub worst_work_permille: u64,
    /// The largest listing steps to bound ratio, in parts per thousand.
    pub worst_listing_permille: u64,
    /// The largest ratio of a pump's bytes to its bound, in parts per thousand.
    pub worst_pump_permille: u64,
    /// Total bytes of work done.
    pub work_total: u64,
    /// Whether the writer was ever stalled.
    pub writer_stalled: bool,
    /// Whether the run ended in quiescence.
    pub quiescent: bool,
    /// Sessions live after the program ended, and staged files left.
    pub left: (usize, usize),
    /// Setuid and setgid entries found.
    pub set_id: usize,
    /// What differs outside `root/`.
    pub outside: Vec<String>,
}

/// The needle texts, and what each stands for.
fn needles() -> Vec<(String, NeedleKind)> {
    let mut list = Vec::new();
    for (text, kind) in [
        (DATA_MARKER, NeedleKind::Data),
        (NAME_MARKER, NeedleKind::Name),
        (LINK_MARKER, NeedleKind::Link),
        (PASSWORD, NeedleKind::Password),
        (WRONG_PASSWORD, NeedleKind::Password),
        (ID_PREFIX, NeedleKind::SessionId),
        (FIXTURE_PREFIX, NeedleKind::LocalPath),
    ] {
        list.push((text.to_owned(), kind));
        list.push((text.to_ascii_lowercase(), kind));
        list.push((base64::encode(text.as_bytes()), kind));
        list.push((base64::encode_unpadded(text.as_bytes()), kind));
        list.push((hex(text.as_bytes()), kind));
    }
    list
}

/// Break every spelling of a needle in `bytes` in every shape the terminal
/// shows raw bytes in: the log trace's rendering (a control byte is logged as an
/// escape whose digits could spell a needle), the bytes with controls removed
/// (a string body), and hex-decoded names. Only printable bytes are replaced.
///
/// Raw fuzzer bytes the terminal could not parse are echoed in its logs, and
/// coverage feedback finds the needles' spellings by itself, so a log line
/// that holds one then holds what the fuzzer typed, not what the terminal took
/// from a request the harness built.
#[must_use]
pub fn break_spellings(bytes: Vec<u8>) -> Vec<u8> {
    let texts: Vec<String> = needles().into_iter().map(|(text, _)| text).collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    break_shown_spellings(bytes, &texts)
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .flat_map(|byte| [byte >> 4, byte & 0x0f])
        .filter_map(|nibble| char::from_digit(u32::from(nibble), 16))
        .collect()
}

fn leak(text: &str, needles: &[(String, NeedleKind)]) -> Option<NeedleKind> {
    needles
        .iter()
        .find(|(needle, _)| !needle.is_empty() && text.contains(needle.as_str()))
        .map(|(_, kind)| *kind)
}

/// Parse one packet that holds `5113`.
///
/// # Errors
/// The first thing wrong with it.
pub fn parse_packet(bytes: &[u8]) -> Result<Packet, FramingFault> {
    let body = bytes
        .strip_prefix(b"\x1b]5113;")
        .and_then(|rest| rest.strip_suffix(b"\x1b\\"))
        .ok_or(FramingFault::Frame)?;
    if !body.iter().all(|byte| (0x20..=0x7e).contains(byte)) {
        return Err(FramingFault::NotPrintable);
    }
    let text = std::str::from_utf8(body).map_err(|_| FramingFault::NotPrintable)?;
    let mut packet = Packet {
        action: String::new(),
        id: None,
        fid: None,
        status: None,
    };
    for (index, item) in text.split(';').enumerate() {
        let (key, value) = item.split_once('=').ok_or(FramingFault::Item)?;
        if !REPLY_KEYS.contains(&key) {
            return Err(FramingFault::UnknownKey);
        }
        if value.contains('=') {
            return Err(FramingFault::Padding);
        }
        if (key == "ac") != (index == 0) {
            return Err(FramingFault::Action);
        }
        match key {
            "ac" => {
                if !matches!(value, "status" | "data" | "end_data" | "file") {
                    return Err(FramingFault::Action);
                }
                value.clone_into(&mut packet.action);
            }
            "id" => {
                if !value.starts_with(ID_PREFIX) {
                    return Err(FramingFault::ForeignId);
                }
                packet.id = Some(value.to_owned());
            }
            "fid" => packet.fid = Some(value.to_owned()),
            "st" => {
                let decoded = base64::decode(value.as_bytes()).map_err(|_| FramingFault::Status)?;
                let status = String::from_utf8(decoded).map_err(|_| FramingFault::Status)?;
                let code = status.split(':').next().unwrap_or_default();
                if code.is_empty() || !code.bytes().all(|byte| byte.is_ascii_uppercase()) {
                    // A listing entry's `st` is a counter, not a status.
                    if packet.action != "file" {
                        return Err(FramingFault::Status);
                    }
                } else if status.contains('/') {
                    return Err(FramingFault::StatusPath);
                }
                if packet.action == "status" {
                    packet.status = Some(status);
                }
            }
            "d" => {
                let decoded = base64::decode(value.as_bytes()).map_err(|_| FramingFault::Data)?;
                if packet.action != "file" && decoded.len() > MAX_FT_DATA_BYTES {
                    return Err(FramingFault::Data);
                }
            }
            _ => {}
        }
    }
    if packet.action.is_empty() {
        return Err(FramingFault::Action);
    }
    Ok(packet)
}

impl Ledger {
    /// A fresh ledger.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a written message.
    pub fn record_write(&mut self, bytes: &[u8]) {
        let holds = bytes.windows(4).any(|window| window == b"5113");
        if !holds {
            return;
        }
        let index = self.packets.len() + self.faults.len();
        match parse_packet(bytes) {
            Ok(packet) => match self.id_fault(&packet) {
                None => self.packets.push(packet),
                Some(fault) => self.faults.push((index, fault)),
            },
            Err(fault) => self.faults.push((index, fault)),
        }
    }

    /// What is wrong with the session a reply names: every reply the handler
    /// writes (a status, a listing entry, data) carries the `id` of a session
    /// the harness started, or of its probe.
    fn id_fault(&self, packet: &Packet) -> Option<FramingFault> {
        let Some(id) = packet.id.as_deref() else {
            return Some(FramingFault::MissingId);
        };
        let known = id == PROBE_ID || self.sessions.iter().any(|record| record.id == id);
        (!known).then_some(FramingFault::UnknownId)
    }

    /// Note the bytes one pump wrote.
    pub fn note_pump_bytes(&mut self, written: usize) {
        let limit = MAX_PACED_BYTES_PER_PUMP + PACKET_ROOM;
        let permille = u64::try_from(written)
            .unwrap_or(u64::MAX)
            .saturating_mul(1000)
            / u64::try_from(limit).unwrap_or(1).max(1);
        self.worst_pump_permille = self.worst_pump_permille.max(permille);
        if written > limit {
            self.noted.push(OracleFailure::PumpBytes { written, limit });
        }
    }

    /// Note the work one window did, with `live` sessions.
    pub fn note_window(
        &mut self,
        op: usize,
        work: u64,
        listing: u64,
        live: usize,
        kind: WindowKind,
    ) {
        let live = u64::try_from(live).unwrap_or(u64::MAX).max(1);
        let (work_each, listing_each) = match kind {
            WindowKind::Pump => (WORK_PER_PUMP, LISTING_STEPS_PER_PUMP),
            WindowKind::Command => (WORK_PER_COMMAND, LISTING_STEPS_PER_COMMAND),
        };
        let work_limit = live.saturating_mul(work_each);
        let listing_limit = live.saturating_mul(listing_each);
        self.work_total = self.work_total.saturating_add(work);
        self.worst_work_permille = self
            .worst_work_permille
            .max(work.saturating_mul(1000) / work_limit.max(1));
        self.worst_listing_permille = self
            .worst_listing_permille
            .max(listing.saturating_mul(1000) / listing_limit.max(1));
        if work > work_limit {
            self.noted.push(OracleFailure::Work {
                op,
                done: work,
                limit: work_limit,
            });
        }
        if listing > listing_limit {
            self.noted.push(OracleFailure::ListingSteps {
                op,
                done: listing,
                limit: listing_limit,
            });
        }
    }

    /// Note how many sessions are live in each direction.
    pub fn note_live(&mut self, sends: usize, receives: usize) {
        for (direction, live) in [(Direction::Send, sends), (Direction::Receive, receives)] {
            if live > MAX_FT_SESSIONS_PER_DIRECTION {
                self.noted
                    .push(OracleFailure::SessionCap { direction, live });
            }
        }
    }

    /// Record what the guarded tree looked like before and after.
    pub fn note_outside(&mut self, before: &Snapshot, after: &Snapshot) {
        self.outside = differences(before, after);
    }

    /// Run every oracle.
    ///
    /// # Errors
    /// The first failure, in the order: tree, framing, leaks, statuses,
    /// bounds, ending.
    pub fn verify(&self) -> Result<(), OracleFailure> {
        if !self.outside.is_empty() {
            return Err(OracleFailure::OutsideChanged {
                entries: self.outside.len(),
            });
        }
        if self.set_id > 0 {
            return Err(OracleFailure::SetId {
                entries: self.set_id,
            });
        }
        if let Some((write, fault)) = self.faults.first() {
            return Err(OracleFailure::Framing {
                write: *write,
                fault: *fault,
            });
        }
        self.check_leaks()?;
        self.check_statuses()?;
        if let Some(failure) = self.noted.first() {
            return Err(failure.clone());
        }
        if !self.quiescent {
            return Err(OracleFailure::NotQuiescent);
        }
        if self.left.1 > 0 {
            return Err(OracleFailure::StagedLeft { files: self.left.1 });
        }
        if self.left.0 > 0 {
            return Err(OracleFailure::SessionsLeft {
                sessions: self.left.0,
            });
        }
        Ok(())
    }

    fn check_leaks(&self) -> Result<(), OracleFailure> {
        let needles = needles();
        for (line, text) in self.logs.iter().enumerate() {
            if let Some(needle) = leak(text, &needles) {
                return Err(OracleFailure::LeakInLog { line, needle });
            }
        }
        for (command, text) in self.commands.iter().enumerate() {
            if let Some(needle) = leak(text, &needles) {
                return Err(OracleFailure::LeakInCommand { command, needle });
            }
        }
        Ok(())
    }

    /// At most one terminal status per session and file, and the statuses a
    /// quiet-0 session is certainly owed.
    ///
    /// A session-level terminal status is `CANCELED`, a refusal or `EBUSY`
    /// (`ENDS_SESSION`): a session that is accepted gets `OK` first. Another
    /// session-level error does not end the session: a receive listing that
    /// hits a cap closes with `EINVAL:Too many files` instead of `OK`, and one
    /// that finds nothing with `ENOENT`, and the session then serves the data
    /// requests for the entries it sent, until the client finishes or cancels
    /// it. A file's terminal status is `OK`, an error or `CANCELED`. A
    /// duplicate id or file id is exempt (`SessionRecord::ambiguous`): its statuses cannot be attributed. Silent
    /// outcomes (a quiet level, an over-cap session, idle expiry, RIS, DECSTR,
    /// the program ending) owe nothing and are not counted.
    fn check_statuses(&self) -> Result<(), OracleFailure> {
        let mut session_final: HashMap<&str, usize> = HashMap::new();
        let mut file_final: HashMap<(&str, &str), usize> = HashMap::new();
        for packet in &self.packets {
            let (Some(id), true) = (packet.id.as_deref(), packet.is_final_status()) else {
                continue;
            };
            if let Some(fid) = packet.fid.as_deref() {
                *file_final.entry((id, fid)).or_default() += 1;
            } else if packet
                .status
                .as_deref()
                .is_some_and(|status| ENDS_SESSION.iter().any(|code| status.starts_with(code)))
            {
                *session_final.entry(id).or_default() += 1;
            }
        }
        let exempt: HashSet<&str> = self
            .sessions
            .iter()
            .filter(|record| record.ambiguous)
            .map(|record| record.id.as_str())
            .collect();
        for record in &self.sessions {
            if exempt.contains(record.id.as_str()) {
                continue;
            }
            let count = session_final.get(record.id.as_str()).copied().unwrap_or(0);
            let worst_file = file_final
                .iter()
                .filter(|((id, _), _)| *id == record.id.as_str())
                .map(|(_, count)| *count)
                .max()
                .unwrap_or(0);
            if count > 1 || worst_file > 1 {
                return Err(OracleFailure::ExtraStatus {
                    op: record.op,
                    count: count.max(worst_file),
                });
            }
            if self.writer_stalled || record.quiet != 0 {
                continue;
            }
            let heard = |wanted: &str| {
                self.packets.iter().any(|packet| {
                    packet.id.as_deref() == Some(record.id.as_str())
                        && packet.fid.is_none()
                        && packet
                            .status
                            .as_deref()
                            .is_some_and(|status| status.starts_with(wanted))
                })
            };
            match record.owed {
                Owed::Canceled if !heard("CANCELED") => {
                    return Err(OracleFailure::MissingCanceled { op: record.op });
                }
                Owed::Refused if !heard("EPERM:User refused") => {
                    return Err(OracleFailure::MissingRefusal { op: record.op });
                }
                Owed::Nothing | Owed::Canceled | Owed::Refused => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(body: &str) -> Vec<u8> {
        format!("\x1b]5113;{body}\x1b\\").into_bytes()
    }

    fn status(id: &str, text: &str) -> Vec<u8> {
        frame(&format!(
            "ac=status;id={id};st={}",
            base64::encode_unpadded(text.as_bytes())
        ))
    }

    fn record(id: &str) -> SessionRecord {
        SessionRecord {
            id: id.to_owned(),
            direction: Direction::Send,
            quiet: 0,
            op: 1,
            owed: Owed::Nothing,
            ambiguous: false,
        }
    }

    #[test]
    fn a_reply_must_name_a_session_the_harness_started_or_its_probe() {
        let mut ledger = Ledger::new();
        ledger.sessions.push(record("Zq7-s1"));
        ledger.record_write(&status("Zq7-s1", "OK"));
        ledger.record_write(&status(PROBE_ID, "CANCELED"));
        assert!(ledger.faults.is_empty(), "{:?}", ledger.faults);
        assert_eq!(ledger.packets.len(), 2);

        // The right prefix and a number no session has.
        ledger.record_write(&status("Zq7-s999", "OK"));
        // No id at all.
        ledger.record_write(&frame(&format!(
            "ac=status;st={}",
            base64::encode_unpadded(b"OK")
        )));
        let faults: Vec<_> = ledger.faults.iter().map(|(_, fault)| *fault).collect();
        assert_eq!(faults, [FramingFault::UnknownId, FramingFault::MissingId]);
        assert_eq!(
            ledger.verify().err(),
            Some(OracleFailure::Framing {
                write: 2,
                fault: FramingFault::UnknownId
            })
        );
    }

    #[test]
    fn a_well_formed_status_and_data_packet_parse() {
        let packet = parse_packet(&status("Zq7-s1", "OK")).expect("parses");
        assert_eq!(packet.status.as_deref(), Some("OK"));
        assert_eq!(packet.id.as_deref(), Some("Zq7-s1"));
        let data = frame("ac=end_data;id=Zq7-s1;fid=f1;d=AQID");
        assert_eq!(parse_packet(&data).expect("parses").action, "end_data");
    }

    #[test]
    fn each_framing_fault_is_found() {
        for (bytes, fault) in [
            (b"\x1b]5113;ac=status".to_vec(), FramingFault::Frame),
            (frame("ac=status\x07"), FramingFault::NotPrintable),
            (frame("ac"), FramingFault::Item),
            (frame("ac=status;zz=1"), FramingFault::UnknownKey),
            (frame("ac=data;d=AQID="), FramingFault::Padding),
            (frame("id=Zq7-s1;ac=status"), FramingFault::Action),
            (frame("ac=bogus"), FramingFault::Action),
            (frame("ac=status;id=other"), FramingFault::ForeignId),
            (frame("ac=status;id=Zq7-s1;st=!!"), FramingFault::Status),
            (
                status("Zq7-s1", "EIO:/home/someone/file"),
                FramingFault::StatusPath,
            ),
            (frame("ac=data;d=!!"), FramingFault::Data),
        ] {
            assert_eq!(parse_packet(&bytes), Err(fault), "{fault:?}");
        }
        let big = base64::encode_unpadded(&[0_u8; 4097]);
        assert_eq!(
            parse_packet(&frame(&format!("ac=data;d={big}"))),
            Err(FramingFault::Data)
        );
    }

    #[test]
    fn a_second_terminal_status_for_one_session_fails() {
        let mut ledger = Ledger::new();
        ledger.sessions.push(SessionRecord {
            id: "Zq7-s1".to_owned(),
            direction: Direction::Send,
            quiet: 0,
            op: 3,
            owed: Owed::Nothing,
            ambiguous: false,
        });
        ledger.quiescent = true;
        ledger.record_write(&status("Zq7-s1", "OK"));
        ledger.record_write(&status("Zq7-s1", "CANCELED"));
        assert_eq!(ledger.verify(), Ok(()));
        ledger.record_write(&status("Zq7-s1", "EPERM:User refused the transfer"));
        assert_eq!(
            ledger.verify(),
            Err(OracleFailure::ExtraStatus { op: 3, count: 2 })
        );
        ledger.sessions[0].ambiguous = true;
        assert_eq!(ledger.verify(), Ok(()));
    }

    #[test]
    fn a_listing_that_closes_with_an_error_does_not_end_the_session() {
        let mut ledger = Ledger::new();
        ledger.quiescent = true;
        ledger.sessions.push(SessionRecord {
            id: "Zq7-s1".to_owned(),
            direction: Direction::Receive,
            quiet: 0,
            op: 1,
            owed: Owed::Canceled,
            ambiguous: false,
        });
        ledger.record_write(&status("Zq7-s1", "OK"));
        ledger.record_write(&status("Zq7-s1", "EINVAL:Too many files"));
        ledger.record_write(&status("Zq7-s1", "CANCELED"));
        assert_eq!(ledger.verify(), Ok(()));
        ledger.record_write(&status("Zq7-s1", "EPERM:User refused the transfer"));
        assert_eq!(
            ledger.verify(),
            Err(OracleFailure::ExtraStatus { op: 1, count: 2 })
        );
    }

    #[test]
    fn a_cancelled_or_refused_quiet_session_is_owed_its_status() {
        for (owed, wanted, failure) in [
            (
                Owed::Canceled,
                "CANCELED",
                OracleFailure::MissingCanceled { op: 1 },
            ),
            (
                Owed::Refused,
                "EPERM:User refused the transfer",
                OracleFailure::MissingRefusal { op: 1 },
            ),
        ] {
            let mut ledger = Ledger::new();
            ledger.quiescent = true;
            ledger.sessions.push(SessionRecord {
                id: "Zq7-s1".to_owned(),
                direction: Direction::Send,
                quiet: 0,
                op: 1,
                owed,
                ambiguous: false,
            });
            assert_eq!(ledger.verify(), Err(failure));
            ledger.record_write(&status("Zq7-s1", wanted));
            assert_eq!(ledger.verify(), Ok(()));
        }
    }

    #[test]
    fn a_stalled_writer_or_a_quiet_level_owes_nothing() {
        let mut ledger = Ledger::new();
        ledger.quiescent = true;
        for quiet in [0_u8, 1] {
            ledger.sessions.push(SessionRecord {
                id: format!("Zq7-s{quiet}"),
                direction: Direction::Send,
                quiet,
                op: 0,
                owed: Owed::Canceled,
                ambiguous: false,
            });
        }
        ledger.writer_stalled = true;
        assert_eq!(ledger.verify(), Ok(()));
    }

    #[test]
    fn leaks_in_logs_and_commands_are_found_in_every_spelling() {
        for text in [
            format!("bad {DATA_MARKER}"),
            format!("bad {}", base64::encode_unpadded(NAME_MARKER.as_bytes())),
            format!("bad {}", hex(LINK_MARKER.as_bytes())),
            format!("bad {PASSWORD}"),
            format!("bad {ID_PREFIX}7"),
            format!("in /tmp/{FIXTURE_PREFIX}-1-2/root"),
        ] {
            let mut ledger = Ledger::new();
            ledger.quiescent = true;
            ledger.logs.push(text.clone());
            assert!(
                matches!(
                    ledger.verify(),
                    Err(OracleFailure::LeakInLog { line: 0, .. })
                ),
                "{text}"
            );
            let mut ledger = Ledger::new();
            ledger.quiescent = true;
            ledger.commands.push(text);
            assert!(matches!(
                ledger.verify(),
                Err(OracleFailure::LeakInCommand { command: 0, .. })
            ));
        }
        let mut clean = Ledger::new();
        clean.quiescent = true;
        clean.logs.push("session ended".to_owned());
        assert_eq!(clean.verify(), Ok(()));
    }

    /// A job that never yields on the large fixture does the whole file in one
    /// window, and a listing that never yields makes a call for every entry:
    /// both are over the bound, in a pump and in a command. This is what the
    /// large fixture is for; with the small one nothing could reach a bound.
    #[test]
    fn a_missing_yield_on_the_large_fixture_is_reported() {
        use super::super::fixture::{HUGE_LEN, MANY_ENTRIES};
        let entries = u64::try_from(MANY_ENTRIES).expect("a count");
        for kind in [WindowKind::Pump, WindowKind::Command] {
            let mut ledger = Ledger::new();
            ledger.quiescent = true;
            ledger.note_window(1, HUGE_LEN, entries, 1, kind);
            assert!(
                ledger
                    .noted
                    .iter()
                    .any(|failure| matches!(failure, OracleFailure::Work { .. })),
                "{kind:?}: the whole huge file in one window"
            );
            assert!(
                ledger
                    .noted
                    .iter()
                    .any(|failure| matches!(failure, OracleFailure::ListingSteps { .. })),
                "{kind:?}: a call for every entry in one window"
            );
        }
        // One session that never yielded would do more than a whole command
        // window may, so the bound does not hide it.
        const { assert!(HUGE_LEN > WORK_PER_COMMAND) };
        assert!(entries > LISTING_STEPS_PER_COMMAND);
    }

    #[test]
    fn work_listing_pump_and_cap_bounds_are_enforced() {
        let mut ledger = Ledger::new();
        ledger.note_window(
            1,
            WORK_PER_COMMAND,
            LISTING_STEPS_PER_COMMAND,
            1,
            WindowKind::Command,
        );
        ledger.note_window(2, 2 * WORK_PER_PUMP, 0, 2, WindowKind::Pump);
        ledger.note_pump_bytes(MAX_PACED_BYTES_PER_PUMP + PACKET_ROOM);
        ledger.note_live(MAX_FT_SESSIONS_PER_DIRECTION, MAX_FT_SESSIONS_PER_DIRECTION);
        ledger.quiescent = true;
        assert_eq!(ledger.verify(), Ok(()));
        assert_eq!(ledger.worst_work_permille, 1000);

        ledger.note_window(3, WORK_PER_COMMAND + 1, 0, 1, WindowKind::Command);
        assert!(matches!(
            ledger.verify(),
            Err(OracleFailure::Work { op: 3, .. })
        ));

        // A pump holds one step, so a figure fine for a command is too much.
        let mut ledger = Ledger::new();
        ledger.quiescent = true;
        ledger.note_window(5, WORK_PER_PUMP + 1, 0, 1, WindowKind::Pump);
        assert!(matches!(
            ledger.verify(),
            Err(OracleFailure::Work { op: 5, .. })
        ));

        let mut ledger = Ledger::new();
        ledger.quiescent = true;
        ledger.note_window(4, 0, LISTING_STEPS_PER_COMMAND + 1, 1, WindowKind::Command);
        assert!(matches!(
            ledger.verify(),
            Err(OracleFailure::ListingSteps { op: 4, .. })
        ));
        let mut ledger = Ledger::new();
        ledger.quiescent = true;
        ledger.note_window(6, 0, LISTING_STEPS_PER_PUMP + 1, 1, WindowKind::Pump);
        assert!(matches!(
            ledger.verify(),
            Err(OracleFailure::ListingSteps { op: 6, .. })
        ));

        let mut ledger = Ledger::new();
        ledger.quiescent = true;
        ledger.note_pump_bytes(MAX_PACED_BYTES_PER_PUMP + PACKET_ROOM + 1);
        assert!(matches!(
            ledger.verify(),
            Err(OracleFailure::PumpBytes { .. })
        ));

        for (sends, receives, direction, live) in [
            (
                MAX_FT_SESSIONS_PER_DIRECTION + 1,
                0,
                Direction::Send,
                MAX_FT_SESSIONS_PER_DIRECTION + 1,
            ),
            (
                0,
                MAX_FT_SESSIONS_PER_DIRECTION + 1,
                Direction::Receive,
                MAX_FT_SESSIONS_PER_DIRECTION + 1,
            ),
        ] {
            let mut ledger = Ledger::new();
            ledger.quiescent = true;
            ledger.note_live(sends, receives);
            assert_eq!(
                ledger.verify(),
                Err(OracleFailure::SessionCap { direction, live })
            );
        }
    }

    #[test]
    fn the_ending_oracles_fire() {
        let mut ledger = Ledger::new();
        assert_eq!(ledger.verify(), Err(OracleFailure::NotQuiescent));
        ledger.quiescent = true;
        ledger.left = (0, 2);
        assert_eq!(ledger.verify(), Err(OracleFailure::StagedLeft { files: 2 }));
        ledger.left = (3, 0);
        assert_eq!(
            ledger.verify(),
            Err(OracleFailure::SessionsLeft { sessions: 3 })
        );
        ledger.left = (0, 0);
        ledger.set_id = 1;
        assert_eq!(ledger.verify(), Err(OracleFailure::SetId { entries: 1 }));
        ledger.set_id = 0;
        ledger.outside = vec!["outside/s.txt".to_owned()];
        assert_eq!(
            ledger.verify(),
            Err(OracleFailure::OutsideChanged { entries: 1 })
        );
        ledger.outside.clear();
        ledger.record_write(b"\x1b]5113;broken");
        assert!(matches!(
            ledger.verify(),
            Err(OracleFailure::Framing { .. })
        ));
    }

    #[test]
    fn raw_bytes_cannot_spell_a_needle_in_any_spelling() {
        let mut raw = Vec::new();
        for (text, _) in needles() {
            raw.extend_from_slice(text.as_bytes());
            raw.push(b' ');
        }
        raw.extend_from_slice(hex(FIXTURE_PREFIX.as_bytes()).as_bytes());
        let broken = break_spellings(raw);
        let text = String::from_utf8_lossy(&broken).into_owned();
        assert_eq!(leak(&text, &needles()), None);
        assert!(broken.iter().all(u8::is_ascii));
    }

    fn rendered(bytes: &[u8]) -> String {
        freminal_terminal_emulator::ansi_components::tracer::escape_sequence_for_log(bytes)
    }

    #[test]
    fn a_needle_the_trace_completes_at_the_start_of_the_rendering_is_broken() {
        // The trace can supply up to five leading characters of a needle (an
        // escape's digits, the `x1bc` of RIS, `5522h`); the raw bytes then hold
        // the rest.
        let spelled = hex(DATA_MARKER.as_bytes());
        for dropped in 1..=5 {
            let raw = spelled.get(dropped..).unwrap_or_default().as_bytes();
            let broken = break_spellings(raw.to_vec());
            assert_ne!(broken, raw, "{dropped} dropped");
            assert_eq!(broken.len(), raw.len());
            let suffix = spelled.get(dropped..).unwrap_or_default();
            assert!(
                !rendered(&broken).starts_with(suffix),
                "{dropped} dropped: the suffix survives"
            );
        }
        // Mid-line it needs the missing characters, which the trace does not
        // supply there.
        let mid = [
            b"x ".as_slice(),
            spelled.get(2..).unwrap_or_default().as_bytes(),
        ]
        .concat();
        assert_eq!(break_spellings(mid.clone()), mid);
    }

    #[test]
    fn every_needle_is_long_enough_to_hold_a_byte_the_rendering_shows_as_itself() {
        // An escape adds at most three characters that are not `\\`: `xNN`.
        for (needle, kind) in needles() {
            assert!(needle.len() >= 4, "{kind:?} needle {needle:?} is too short");
            assert!(!needle.contains('\\'), "{kind:?} needle holds a backslash");
        }
    }

    #[test]
    fn controls_between_the_parts_of_a_needle_do_not_survive_in_a_string_body() {
        let spelled = DATA_MARKER.as_bytes();
        let (head, tail) = spelled.split_at(3);
        let raw = [b"\x1b]2;".as_slice(), head, b"\x01", tail, b"\x07"].concat();
        let broken = break_spellings(raw.clone());
        assert_eq!(broken.len(), raw.len());
        let body: Vec<u8> = broken
            .iter()
            .copied()
            .filter(|b| *b >= 0x20 && *b != 0x7f)
            .collect();
        assert_eq!(leak(&String::from_utf8_lossy(&body), &needles()), None);
        assert_ne!(broken, raw);
    }

    #[test]
    fn a_hex_encoded_needle_in_either_case_does_not_survive() {
        for spelled in [
            hex(DATA_MARKER.as_bytes()),
            hex(DATA_MARKER.as_bytes()).to_ascii_uppercase(),
        ] {
            let raw = [b"\x1bP+q".as_slice(), spelled.as_bytes(), b"\x1b\\"].concat();
            let broken = break_spellings(raw.clone());
            assert_ne!(broken, raw, "{spelled}");
            let text = String::from_utf8_lossy(&broken).to_ascii_lowercase();
            assert!(!text.contains(&hex(DATA_MARKER.as_bytes())), "{spelled}");
        }
    }

    #[test]
    fn a_run_of_more_than_sixteen_copies_of_a_needle_is_broken_to_the_last() {
        let raw = DATA_MARKER.repeat(40).into_bytes();
        let broken = break_spellings(raw.clone());
        assert_eq!(broken.len(), raw.len());
        assert_eq!(leak(&rendered(&broken), &needles()), None);
    }

    #[test]
    fn packets_that_do_not_hold_the_osc_number_are_not_ours() {
        let mut ledger = Ledger::new();
        ledger.quiescent = true;
        ledger.record_write(b"\x1b[?62;c");
        assert!(ledger.packets.is_empty() && ledger.faults.is_empty());
    }
}
