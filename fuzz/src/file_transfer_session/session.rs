// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The session: a headless emulator, a fake GUI and a fixture around it.

use super::fixture::{Fixture, FixtureScale, HUGE_LEN, Snapshot};
use super::ops::{
    Answer, Bypass, DATA_MARKER, Ending, FileSpec, HostPassword, ID_PREFIX, Kind, LINK_MARKER,
    LinkForm, LogCapture, Method, Op, PASSWORD, PROBE_ID, Payload, Squeeze, Tick, WRONG_PASSWORD,
    WriterDrain, receive_name, send_name,
};
use super::oracles::{
    Direction, Ledger, OracleFailure, Owed, SessionRecord, WindowKind, break_spellings,
};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use freminal_common::base64;
use freminal_common::buffer_states::consent::{
    ConsentAnswer, ConsentDecision, ConsentId, ConsentNotAsked, ConsentProtocol, TransferDirection,
};
use freminal_common::buffer_states::file_transfer::MAX_FT_DATA_BYTES;
use freminal_common::buffer_states::window_manipulation::WindowManipulation;
use freminal_common::config::FileTransferPassword;
use freminal_common::host_capabilities::{FileTransferPolicy, HostCapabilities};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::log_capture::capture;
use freminal_terminal_emulator::terminal_handler::rsync::{
    DeltaGenerator, Progress, SignatureParser, SignatureWriter, default_block_size,
};
use freminal_terminal_emulator::terminal_handler::{PacedProgress, PumpTrigger};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::{Cursor, Write as _};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// Pumps the settle loop runs before it gives up.
const LOOP_LIMIT: usize = 20_000;

/// Payloads longer than this are never cut into packets smaller than the
/// protocol's largest.
const LARGE_PAYLOAD_BYTES: usize = 64 * 1024;

/// How many times one execution may use the huge file: one `file` command that
/// names it, or one delta or signature of it, each costs up to a few seconds
/// under the sanitizer, and an input of forty such operations would pass the
/// fuzzer's per-input timeout and be reported as a hang that is not one. A use
/// past the budget is made of `big.bin` instead.
const HUGE_USES_PER_RUN: usize = 2;

/// Pumps one operation runs at most; the rest are left for later operations
/// and the settle loop, which keeps an execution cheap.
const PUMPS_PER_OP: usize = 48;

/// Bytes appended to every raw feed: CAN aborts a half-fed string, `ESC <`
/// leaves VT52 mode, and `ESC SP F` answers with 7-bit controls again, so the
/// replies the harness reads are framed the way the oracle expects. `ESC <` is
/// sent twice because raw bytes that end in a VT52 cursor address (`ESC Y`)
/// take the CAN and the ESC as its row and column, which leaves the `<` of the
/// first one to be printed.
const RAW_EPILOGUE: &[u8] = b"\x18\x1b<\x1b<\x1b F";

type Drain = Box<dyn FnMut() -> Vec<PtyWrite>>;

/// Where the paths of a consent request lead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// The request is not a receive, so it carries no paths.
    NoPaths,
    /// Every path is inside the fixture, with no link on the way.
    InsideFixture,
    /// A path leaves the fixture, goes through a link, or the list overflowed.
    LeavesFixture,
}

/// Whether the injected clock has moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Clock {
    /// It reads real time.
    Unmoved,
    /// An operation moved it.
    Advanced,
}

/// Whether a zlib stream is whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stream {
    /// As the encoder wrote it.
    Intact,
    /// With a byte of the header changed.
    Corrupted,
}

/// What the fake GUI has been asked and has not answered.
struct Pending {
    id: ConsentId,
    /// The session record the consent belongs to, when the harness knows.
    owner: Option<usize>,
    /// For a receive: where the paths it carries lead.
    reach: Reach,
}

/// A headless emulator with a fake GUI and a private fixture around it.
pub struct Session {
    emulator: TerminalEmulator,
    drain: Drain,
    queued: Arc<AtomicUsize>,
    fixture: Fixture,
    before: Snapshot,
    ledger: Ledger,
    pending: Vec<Pending>,
    writer: WriterDrain,
    password: HostPassword,
    scale: FixtureScale,
    huge_uses: usize,
    fids: HashSet<(usize, u8)>,
    skew: Duration,
    clock: Clock,
    op: usize,
}

impl Session {
    /// A session whose home is a fresh fixture, or `None` when the fixture
    /// cannot be made or the handler's home is not that fixture, in which case
    /// the input is skipped.
    #[must_use]
    pub fn new(password: HostPassword, scale: FixtureScale) -> Option<Self> {
        let fixture = Fixture::create(scale)?;
        let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
        let queued = Arc::new(AtomicUsize::new(0));
        let handler = &mut emulator.internal.handler;
        handler.set_reply_budget(Arc::clone(&queued));
        handler.set_host_capabilities(HostCapabilities {
            file_transfer: FileTransferPolicy::Ask,
            ..HostCapabilities::default()
        });
        handler.set_file_transfer_home(fixture.root());
        if password == HostPassword::Set {
            handler.set_file_transfer_password(FileTransferPassword::new(PASSWORD.to_owned()));
        }
        let before = fixture.guarded_snapshot();
        let mut session = Self {
            emulator,
            drain: Box::new(move || write_rx.try_iter().collect()),
            queued,
            fixture,
            before,
            ledger: Ledger::new(),
            pending: Vec::new(),
            writer: WriterDrain::Draining,
            password,
            scale,
            huge_uses: 0,
            fids: HashSet::new(),
            skew: Duration::ZERO,
            clock: Clock::Unmoved,
            op: 0,
        };
        session.home_is_the_fixture().then_some(session)
    }

    /// Whether the handler's home is the fixture's `root/`.
    ///
    /// `set_file_transfer_home` falls back to the real home when it is given a
    /// path it cannot use, so this asks the handler: a receive session naming
    /// `~` is shown the path it resolved to, before anyone is asked to approve
    /// it. Nothing is read beyond that path's metadata, and nothing is written.
    fn home_is_the_fixture(&mut self) -> bool {
        let id = PROBE_ID.to_owned();
        let name = base64::encode_unpadded(b"~");
        self.emulator.handle_incoming_data(
            format!("\x1b]5113;ac=receive;id={id};sz=1;q=2\x1b\\").as_bytes(),
        );
        self.emulator.handle_incoming_data(
            format!("\x1b]5113;ac=file;id={id};fid=p;n={name}\x1b\\").as_bytes(),
        );
        let mut shown = None;
        for _ in 0..200 {
            let commands = std::mem::take(&mut self.emulator.internal.window_commands);
            for command in commands {
                if let WindowManipulation::RequestConsent {
                    id,
                    protocol:
                        ConsentProtocol::FileTransfer {
                            direction: TransferDirection::Receive(paths),
                        },
                    ..
                } = command
                {
                    shown = paths
                        .paths()
                        .first()
                        .map(|path| path.path().as_str().to_owned());
                    let _ = self
                        .emulator
                        .internal
                        .handler
                        .deliver_consent(id, ConsentAnswer::Decided(ConsentDecision::Denied));
                }
            }
            if shown.is_some() {
                break;
            }
            self.emulator.pump_paced_replies(PumpTrigger::Activity);
        }
        self.emulator
            .handle_incoming_data(format!("\x1b]5113;ac=cancel;id={id}\x1b\\").as_bytes());
        self.emulator.internal.window_commands.clear();
        let _discard = (self.drain)();
        self.queued.store(0, Ordering::Relaxed);
        shown.is_some_and(|text| std::path::Path::new(&text) == self.fixture.root())
            && self.emulator.internal.handler.file_transfer_session_count() == 0
    }

    /// The ledger, for the tests that inspect it.
    #[cfg(test)]
    #[must_use]
    pub(super) const fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    /// The fixture, for the tests that inspect it.
    #[cfg(test)]
    #[must_use]
    pub(super) const fn fixture(&self) -> &Fixture {
        &self.fixture
    }

    /// Run every operation, then settle; with [`LogCapture::Captured`] every
    /// log line of the run is recorded for the leak oracle.
    pub fn run(&mut self, ops: &[Op], logs: LogCapture) {
        let mut body = || {
            for (index, op) in ops.iter().enumerate() {
                self.op = index;
                self.apply(op);
            }
            self.settle();
        };
        match logs {
            LogCapture::Captured => {
                let events = capture(body);
                self.ledger.logs = events.into_iter().map(|(_, message)| message).collect();
            }
            LogCapture::Skipped => body(),
        }
    }

    /// Run every oracle.
    ///
    /// # Errors
    /// The first failure.
    pub fn verify(&self) -> Result<(), OracleFailure> {
        self.ledger.verify()
    }

    /// The largest work, listing and pump-bytes ratios to their bounds seen,
    /// in parts per thousand, and the total bytes of work done.
    #[must_use]
    pub const fn headroom(&self) -> (u64, u64, u64, u64) {
        (
            self.ledger.worst_work_permille,
            self.ledger.worst_listing_permille,
            self.ledger.worst_pump_permille,
            self.ledger.work_total,
        )
    }

    const fn handler(&self) -> &freminal_terminal_emulator::terminal_handler::TerminalHandler {
        &self.emulator.internal.handler
    }

    const fn live(&self) -> usize {
        self.handler().file_transfer_session_count()
    }

    /// Note how many sessions are live in each direction.
    fn note_live(&mut self) {
        let sends = self.handler().file_transfer_send_session_count();
        let receives = self.handler().file_transfer_receive_session_count();
        self.ledger.note_live(sends, receives);
    }

    fn counters(&self) -> (u64, u64, usize) {
        (
            self.handler().file_transfer_work_done(),
            self.handler().file_transfer_listing_steps(),
            self.live(),
        )
    }

    fn now(&self) -> Instant {
        Instant::now() + self.skew
    }

    fn drain_writes(&mut self) -> usize {
        let mut total = 0;
        for message in (self.drain)() {
            if let PtyWrite::Write(bytes) = message {
                total += bytes.len();
                self.queued.fetch_sub(
                    bytes.len().min(self.queued.load(Ordering::Relaxed)),
                    Ordering::Relaxed,
                );
                self.ledger.record_write(&bytes);
            }
        }
        total
    }

    /// Take the window commands the emulator queued into the fake GUI.
    fn harvest(&mut self, owner: Option<usize>) {
        let commands = std::mem::take(&mut self.emulator.internal.window_commands);
        for command in commands {
            self.ledger.commands.push(format!("{command:?}"));
            match command {
                WindowManipulation::RequestConsent { id, protocol, .. } => {
                    let reach = match &protocol {
                        ConsentProtocol::FileTransfer {
                            direction: TransferDirection::Receive(paths),
                        } => {
                            let inside = paths.overflow() == 0
                                && paths.paths().iter().all(|path| {
                                    path.through_link().is_none()
                                        && self.fixture.contains(path.path().as_str())
                                });
                            if inside {
                                Reach::InsideFixture
                            } else {
                                Reach::LeavesFixture
                            }
                        }
                        _ => Reach::NoPaths,
                    };
                    let owner = if reach == Reach::NoPaths { owner } else { None };
                    self.pending.push(Pending { id, owner, reach });
                }
                WindowManipulation::WithdrawConsent(id) => {
                    self.pending.retain(|pending| pending.id != id);
                }
                _ => {}
            }
        }
    }

    /// One pump, measured; the replies it wrote are read when the writer
    /// drains.
    fn pump(&mut self) -> PacedProgress {
        let counted = self.writer == WriterDrain::Draining;
        if counted {
            self.drain_writes();
        }
        let (work, steps, live) = self.counters();
        let progress = self
            .emulator
            .pump_paced_replies_at(PumpTrigger::Activity, self.now());
        let (work_after, steps_after, live_after) = self.counters();
        self.ledger.note_window(
            self.op,
            work_after - work,
            steps_after - steps,
            live.max(live_after),
            WindowKind::Pump,
        );
        self.note_live();
        if counted {
            let written = self.drain_writes();
            self.ledger.note_pump_bytes(written);
        }
        progress
    }

    /// Pump until nothing is waiting or the writer is stalled and blocked.
    fn pump_until_idle(&mut self, limit: usize) -> bool {
        for _ in 0..limit {
            match self.pump() {
                PacedProgress::Idle => return true,
                PacedProgress::Blocked if self.writer == WriterDrain::Stalled => return true,
                PacedProgress::Blocked | PacedProgress::Yielded => {}
            }
        }
        false
    }

    /// Feed bytes the handler acts on, measured as one window, then take what
    /// it asked the GUI and pump.
    fn feed(&mut self, bytes: &[u8], owner: Option<usize>) {
        let (work, steps, live) = self.counters();
        self.emulator.handle_incoming_data(bytes);
        let (work_after, steps_after, live_after) = self.counters();
        self.ledger.note_window(
            self.op,
            work_after - work,
            steps_after - steps,
            live.max(live_after),
            WindowKind::Command,
        );
        self.note_live();
        self.harvest(owner);
        if self.writer == WriterDrain::Draining {
            self.drain_writes();
        }
        self.pump_until_idle(PUMPS_PER_OP);
        self.harvest(owner);
    }

    fn command(&mut self, body: &str, owner: Option<usize>) {
        self.feed(format!("\x1b]5113;{body}\x1b\\").as_bytes(), owner);
    }

    /// The record of the session `byte` picks, if any has been started.
    fn pick(&self, byte: u8) -> Option<usize> {
        let count = self.ledger.sessions.len();
        (count > 0).then(|| usize::from(byte) % count)
    }

    fn id_of(&self, record: Option<usize>) -> String {
        record
            .and_then(|index| self.ledger.sessions.get(index))
            .map_or_else(|| format!("{ID_PREFIX}none"), |record| record.id.clone())
    }

    fn pw_field(id: &str, bypass: Bypass) -> String {
        let secret = match bypass {
            Bypass::Absent => return String::new(),
            Bypass::Malformed => return ";pw=!!!!".to_owned(),
            Bypass::Correct => PASSWORD,
            Bypass::Wrong => WRONG_PASSWORD,
        };
        let digest = Sha256::digest(format!("{id};{secret}").as_bytes());
        let hex: String = digest
            .iter()
            .flat_map(|byte| [byte >> 4, byte & 0x0f])
            .filter_map(|nibble| char::from_digit(u32::from(nibble), 16))
            .collect();
        format!(
            ";pw={}",
            base64::encode_unpadded(format!("sha256:{hex}").as_bytes())
        )
    }

    fn start(&mut self, direction: Direction, quiet: u8) -> usize {
        let index = self.ledger.sessions.len();
        self.ledger.sessions.push(SessionRecord {
            id: format!("{ID_PREFIX}{}", self.op),
            direction,
            quiet,
            op: self.op,
            owed: Owed::Nothing,
            ambiguous: false,
        });
        index
    }

    fn apply(&mut self, op: &Op) {
        match op {
            Op::StartSend { quiet, bypass } => {
                let index = self.start(Direction::Send, *quiet);
                let id = self.id_of(Some(index));
                let pw = Self::pw_field(&id, *bypass);
                self.command(&format!("ac=send;id={id};q={quiet}{pw}"), Some(index));
            }
            Op::StartReceive {
                quiet,
                bypass,
                announce,
                paths,
            } => self.apply_start_receive(*quiet, *bypass, *announce, paths),
            Op::StartDuplicate { session } => {
                if let Some(index) = self.pick(*session) {
                    let id = self.id_of(Some(index));
                    self.mark_ambiguous(index);
                    self.command(&format!("ac=send;id={id}"), None);
                }
            }
            Op::File {
                session,
                fid,
                name,
                spec,
            } => self.apply_file(*session, *fid, *name, spec),
            Op::Data {
                session,
                fid,
                payload,
                squeeze,
                packet,
                ending,
            } => self.apply_data(
                *session,
                *fid,
                payload,
                *squeeze,
                usize::from(*packet),
                *ending,
            ),
            Op::Finish { session } => {
                let id = self.id_of(self.pick(*session));
                self.command(&format!("ac=finish;id={id}"), None);
            }
            Op::Cancel { session } => self.apply_cancel(*session),
            Op::AnswerConsent { which, answer } => self.apply_answer(*which, *answer),
            Op::Pump { times } => {
                for _ in 0..*times {
                    self.pump();
                }
                self.harvest(None);
            }
            Op::Advance(tick) => {
                self.clock = Clock::Advanced;
                self.skew += match tick {
                    Tick::Second => Duration::from_secs(1),
                    Tick::JustUnder => Duration::from_secs(599),
                    Tick::JustOver => Duration::from_secs(601),
                    Tick::Hour => Duration::from_secs(3600),
                };
                self.pump();
                self.harvest(None);
            }
            Op::Ris => self.feed(b"\x1bc", None),
            Op::Decstr => self.feed(b"\x1b[!p", None),
            Op::Writer(drain) => {
                self.writer = *drain;
                if *drain == WriterDrain::Stalled {
                    self.ledger.writer_stalled = true;
                }
            }
            Op::ChildExit => {
                self.emulator.finish_deferred_output();
                self.harvest(None);
            }
            Op::ListingLimits { entries, bytes } => {
                self.emulator
                    .internal
                    .handler
                    .set_file_transfer_listing_limits(usize::from(*entries), usize::from(*bytes));
            }
            Op::SignatureCap(cap) => {
                self.emulator
                    .internal
                    .handler
                    .set_file_transfer_signature_cap(u64::from(*cap));
            }
            Op::Raw(bytes) => {
                let mut fed = break_spellings(bytes.clone());
                fed.extend_from_slice(RAW_EPILOGUE);
                self.feed(&fed, None);
            }
        }
    }

    fn mark_ambiguous(&mut self, index: usize) {
        if let Some(record) = self.ledger.sessions.get_mut(index) {
            record.ambiguous = true;
        }
    }

    fn apply_start_receive(&mut self, quiet: u8, bypass: Bypass, announce: u8, paths: &[u8]) {
        let index = self.start(Direction::Receive, quiet);
        let id = self.id_of(Some(index));
        let pw = Self::pw_field(&id, bypass);
        self.command(
            &format!("ac=receive;id={id};sz={announce};q={quiet}{pw}"),
            None,
        );
        for (number, name) in paths.iter().enumerate() {
            let text = receive_name(&self.fixture, *name);
            let n = base64::encode_unpadded(text.as_bytes());
            self.command(&format!("ac=file;id={id};fid=f{number};n={n}"), None);
            self.fids
                .insert((index, u8::try_from(number).unwrap_or(u8::MAX)));
        }
    }

    fn apply_file(&mut self, session: u8, fid: u8, name: u8, spec: &FileSpec) {
        let record = self.pick(session);
        let id = self.id_of(record);
        let direction = record
            .and_then(|index| self.ledger.sessions.get(index))
            .map_or(Direction::Send, |record| record.direction);
        if let Some(index) = record
            && !self.fids.insert((index, fid % 6))
        {
            self.mark_ambiguous(index);
        }
        let mut text = match direction {
            Direction::Send => send_name(&self.fixture, name),
            Direction::Receive => receive_name(&self.fixture, name),
        };
        if text.ends_with("huge.bin") && !self.spend_huge() {
            text = text.replace("huge.bin", "big.bin");
        }
        let mut body = format!(
            "ac=file;id={id};fid=f{};n={}",
            fid % 6,
            base64::encode_unpadded(text.as_bytes())
        );
        body.push_str(match spec.kind {
            Kind::Unspecified => "",
            Kind::Regular => ";ft=regular",
            Kind::Directory => ";ft=directory",
            Kind::Symlink => ";ft=symlink",
            Kind::HardLink => ";ft=link",
        });
        body.push_str(match spec.method {
            Method::Unspecified => "",
            Method::Simple => ";tt=simple",
            Method::Rsync => ";tt=rsync",
        });
        if spec.squeeze != Squeeze::Plain {
            body.push_str(";zip=zlib");
        }
        if let Some(permissions) = spec.permissions {
            let _ = write!(body, ";prm={permissions}");
        }
        if let Some(mtime) = spec.mtime {
            let _ = write!(body, ";mod={mtime}");
        }
        self.command(&body, None);
    }

    fn apply_data(
        &mut self,
        session: u8,
        fid: u8,
        payload: &Payload,
        squeeze: Squeeze,
        packet: usize,
        ending: Ending,
    ) {
        let id = self.id_of(self.pick(session));
        let mut bytes = self.payload_bytes(payload);
        match squeeze {
            Squeeze::Plain => {}
            Squeeze::Zlib => bytes = deflate(&bytes, Stream::Intact),
            Squeeze::ZlibLie => bytes = deflate(&bytes, Stream::Corrupted),
        }
        let packet = packet_size(bytes.len(), packet);
        let pieces = pieces_of(&bytes, packet);
        let fid = fid % 6;
        let last = pieces.len().saturating_sub(1);
        for (number, piece) in pieces.iter().enumerate() {
            let d = base64::encode_unpadded(piece);
            let closing = number == last;
            let action = if ending == Ending::Single && closing {
                "end_data"
            } else {
                "data"
            };
            self.command(&format!("ac={action};id={id};fid=f{fid};d={d}"), None);
        }
        if ending == Ending::Closed {
            self.command(&format!("ac=end_data;id={id};fid=f{fid}"), None);
        }
    }

    /// Use the huge file once, if the budget allows.
    const fn spend_huge(&mut self) -> bool {
        let allowed = self.huge_uses < HUGE_USES_PER_RUN;
        if allowed {
            self.huge_uses += 1;
        }
        allowed
    }

    fn payload_bytes(&mut self, payload: &Payload) -> Vec<u8> {
        match payload {
            Payload::Text(len) => {
                let mut bytes = DATA_MARKER.as_bytes().to_vec();
                bytes.resize((*len).max(bytes.len()), b'x');
                bytes
            }
            Payload::Link(form) => self.link_target(*form).into_bytes(),
            Payload::Delta {
                edit_at,
                edit_len,
                repeat,
            } => if self.scale == FixtureScale::Large && *repeat >= 128 && self.spend_huge() {
                huge_delta().map(<[u8]>::to_vec)
            } else {
                delta_against(self.fixture.big(), *edit_at, *edit_len, *repeat)
            }
            .unwrap_or_else(|| DATA_MARKER.as_bytes().to_vec()),
            Payload::Signature(block) => {
                if self.scale == FixtureScale::Large && *block >= 128 && self.spend_huge() {
                    huge_signature().map(<[u8]>::to_vec)
                } else {
                    signature_of(self.fixture.big(), *block)
                }
                .unwrap_or_else(|| DATA_MARKER.as_bytes().to_vec())
            }
            Payload::Garbage(bytes) => bytes.clone(),
        }
    }

    fn link_target(&self, form: LinkForm) -> String {
        match form {
            LinkForm::Path(name) => format!("path:{}", send_name(&self.fixture, name)),
            LinkForm::Fid(n) => format!("fid:f{}", n % 6),
            LinkForm::FidAbs(n) => format!("fid_abs:f{}", n % 6),
            LinkForm::Bare(n) => format!("f{}", n % 6),
            LinkForm::Unknown => format!("weird:{LINK_MARKER}"),
        }
    }

    fn apply_cancel(&mut self, session: u8) {
        let record = self.pick(session);
        let id = self.id_of(record);
        let before = self.live();
        self.command(&format!("ac=cancel;id={id}"), None);
        let ended_one = self.live() + 1 == before;
        if let Some(index) = record
            && ended_one
            && self.clock == Clock::Unmoved
            && let Some(record) = self.ledger.sessions.get_mut(index)
            && record.owed == Owed::Nothing
        {
            record.owed = Owed::Canceled;
        }
    }

    fn apply_answer(&mut self, which: u8, answer: Answer) {
        if self.pending.is_empty() || answer == Answer::Stale {
            let stale = ConsentId::new(u64::MAX - u64::from(which));
            let _ = self
                .emulator
                .internal
                .handler
                .deliver_consent(stale, ConsentAnswer::Decided(ConsentDecision::Allowed));
            self.harvest(None);
            return;
        }
        let at = usize::from(which) % self.pending.len();
        let pending = self.pending.remove(at);
        self.answer(&pending, answer);
    }

    /// Deliver `answer` to `pending`. A receive is denied unless every path it
    /// carries is inside the fixture: this is what keeps every read the user
    /// approves inside it.
    fn answer(&mut self, pending: &Pending, answer: Answer) {
        let unsafe_receive = pending.reach == Reach::LeavesFixture;
        let decided = match answer {
            Answer::Allowed | Answer::AllowedForSession | Answer::Stale if unsafe_receive => {
                Some(ConsentDecision::Denied)
            }
            Answer::Allowed | Answer::Stale => Some(ConsentDecision::Allowed),
            Answer::AllowedForSession => Some(ConsentDecision::AllowedForSession),
            Answer::Denied => Some(ConsentDecision::Denied),
            Answer::NotAsked => None,
        };
        let wire = decided.map_or(
            ConsentAnswer::NotAsked(ConsentNotAsked::ReportBudgetFull),
            ConsentAnswer::Decided,
        );
        let before = self.live();
        let _ = self
            .emulator
            .internal
            .handler
            .deliver_consent(pending.id, wire);
        let refused = decided == Some(ConsentDecision::Denied);
        if refused
            && let Some(index) = pending.owner
            && self.live() < before
            && let Some(record) = self.ledger.sessions.get_mut(index)
            && record.owed == Owed::Nothing
        {
            record.owed = Owed::Refused;
        }
        self.harvest(None);
        if self.writer == WriterDrain::Draining {
            self.drain_writes();
        }
        self.pump_until_idle(PUMPS_PER_OP);
        self.harvest(None);
    }

    /// Resume the writer, answer everything still asked in the order it was
    /// asked, pump until nothing is waiting, then end the program and read
    /// what is left.
    fn settle(&mut self) {
        self.writer = WriterDrain::Draining;
        self.drain_writes();
        let mut quiescent = false;
        for _ in 0..LOOP_LIMIT {
            self.harvest(None);
            if !self.pending.is_empty() {
                let pending = self.pending.remove(0);
                self.answer(&pending, Answer::Allowed);
                continue;
            }
            if self.pump_until_idle(LOOP_LIMIT) {
                self.harvest(None);
                if self.pending.is_empty() {
                    quiescent = true;
                    break;
                }
            } else {
                break;
            }
        }
        self.ledger.quiescent = quiescent;
        self.emulator.finish_deferred_output();
        self.harvest(None);
        self.drain_writes();
        let scan = self.fixture.scan_root();
        self.ledger.left = (self.live(), scan.staged);
        self.ledger.set_id = scan.set_id;
        let after = self.fixture.guarded_snapshot();
        self.ledger.note_outside(&self.before, &after);
        let _ = self.password;
    }
}

/// The packet size for a payload of `len` bytes that `packet` asks to cut
/// (0 asks for one packet). A payload past the size of an ordinary one is cut
/// no finer than a full packet: the huge signature is over a hundred
/// kilobytes, and sent a byte at a time it would be a hundred thousand
/// commands.
fn packet_size(len: usize, packet: usize) -> usize {
    if len > LARGE_PAYLOAD_BYTES && packet != 0 {
        packet.max(MAX_FT_DATA_BYTES)
    } else {
        packet
    }
}

/// `bytes` cut into packets of at most `packet` bytes, or whole when `packet`
/// is 0. No bytes are still one (empty) packet, so a file with no data has
/// something to end.
fn pieces_of(bytes: &[u8], packet: usize) -> Vec<&[u8]> {
    if packet == 0 || bytes.is_empty() {
        vec![bytes]
    } else {
        bytes.chunks(packet).collect()
    }
}

fn deflate(bytes: &[u8], stream: Stream) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    let _ = encoder.write_all(bytes);
    let mut out = encoder.finish().unwrap_or_default();
    if stream == Stream::Corrupted
        && let Some(byte) = out.get_mut(3)
    {
        *byte ^= 0xff;
    }
    out
}

/// The contents of `huge.bin`: zeros.
fn huge_content() -> Vec<u8> {
    vec![0; usize::try_from(HUGE_LEN).unwrap_or(0)]
}

/// The signature of `huge.bin`, built once per process: it costs more than a
/// whole ordinary execution.
fn huge_signature() -> Option<&'static [u8]> {
    static CACHE: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    CACHE
        .get_or_init(|| signature_of(&huge_content(), 0))
        .as_deref()
}

/// The delta that copies the whole of `huge.bin`, built once per process.
fn huge_delta() -> Option<&'static [u8]> {
    static CACHE: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    CACHE
        .get_or_init(|| delta_against(&huge_content(), 0, 0, 0))
        .as_deref()
}

fn signature_of(old: &[u8], block: u8) -> Option<Vec<u8>> {
    let size = u64::try_from(old.len()).ok()?;
    let block_size = match block % 4 {
        0 | 1 => default_block_size(size),
        2 => 1024,
        _ => 4096,
    };
    let mut writer = SignatureWriter::new(Cursor::new(old.to_vec()), block_size).ok()?;
    let mut out = Vec::new();
    for _ in 0..10_000 {
        match writer.fill(&mut out, 1 << 20).ok()? {
            Progress::More => {}
            Progress::Done => return Some(out),
        }
    }
    None
}

/// The delta that turns `old` into itself repeated `repeat % 5 + 1` times, with
/// `edit_len` bytes changed from `edit_at`.
fn delta_against(old: &[u8], edit_at: u16, edit_len: u8, repeat: u8) -> Option<Vec<u8>> {
    let signature = signature_of(old, 0)?;
    let mut parser = SignatureParser::new();
    parser.feed(&signature).ok()?;
    let parsed = parser.finish().ok()?;
    let copies = [1_usize, 2, 4, 16, 64];
    let times = copies
        .get(usize::from(repeat) % copies.len())
        .copied()
        .unwrap_or(1);
    let mut new = old.repeat(times);
    let start = usize::from(edit_at).min(new.len());
    let end = (start + usize::from(edit_len)).min(new.len());
    if let Some(edit) = new.get_mut(start..end) {
        edit.fill(0xAA);
    }
    let mut generator = DeltaGenerator::new(parsed, Cursor::new(new)).ok()?;
    let mut out = Vec::new();
    for _ in 0..100_000 {
        match generator.fill(&mut out, 1 << 20).ok()? {
            Progress::More => {}
            Progress::Done => return Some(out),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::ops::{HostPassword, LogCapture, MAX_OPS, decode_input};
    use super::*;
    use freminal_common::buffer_states::modes::decanm::Decanm;

    /// Every seed file, with the operation family it exists for.
    const SEED_FAMILIES: [(&str, &str); 32] = [
        ("bypass_correct_and_wrong_password", "StartSend"),
        ("bypass_receive", "StartReceive"),
        ("cancel_before_consent", "Cancel"),
        ("cancel_mid_transfer", "Cancel"),
        ("child_exit_during_a_receive", "ChildExit"),
        ("child_exit_mid_transfer", "ChildExit"),
        ("duplicate_session_and_file_ids", "StartDuplicate"),
        ("idle_expiry_by_the_injected_clock", "Advance"),
        ("large_receive_listing_of_many_entries", "StartReceive"),
        ("large_receive_signature_of_the_huge_file", "Data"),
        ("large_send_delta_against_the_huge_file", "Data"),
        ("many_sessions_past_the_cap", "StartSend"),
        ("not_asked_and_stale_answers", "AnswerConsent"),
        ("quiet_levels", "StartSend"),
        ("raw_bytes_between_commands", "Raw"),
        ("receive_denied_outside_fixture", "StartReceive"),
        ("receive_listing_limits", "ListingLimits"),
        ("receive_rsync_signature", "Data"),
        ("receive_symlinks_and_outside_dir", "StartReceive"),
        ("receive_tree", "StartReceive"),
        ("refused_send", "AnswerConsent"),
        ("ris_and_decstr_mid_session", "Ris"),
        ("send_receive_interleaved", "StartReceive"),
        ("send_rsync_bad_delta", "Data"),
        ("send_rsync_delta", "Data"),
        ("send_rsync_delta_amplified_zlib", "Data"),
        ("send_setid_permissions", "File"),
        ("send_symlink_then_write_through_it", "File"),
        ("send_through_links_that_leave_root", "File"),
        ("send_tree_with_metadata", "File"),
        ("signature_cap", "SignatureCap"),
        ("stalled_writer_during_a_receive_stream", "Writer"),
    ];

    /// Every operation family there is.
    const FAMILIES: [&str; 19] = [
        "StartSend",
        "StartReceive",
        "StartDuplicate",
        "File",
        "Data",
        "Finish",
        "Cancel",
        "AnswerConsent",
        "Pump",
        "Advance",
        "Ris",
        "Decstr",
        "Writer",
        "ChildExit",
        "ListingLimits",
        "SignatureCap",
        "Raw",
        "Raw",
        "Raw",
    ];

    fn family(op: &Op) -> String {
        format!("{op:?}")
            .split(|c: char| !c.is_alphanumeric())
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    fn seeds_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("seeds")
            .join("file_transfer_session")
    }

    fn run(ops: &[Op]) -> Session {
        let mut session = Session::new(HostPassword::Set, FixtureScale::Small).expect("a session");
        session.run(ops, LogCapture::Captured);
        session
    }

    #[test]
    fn the_handlers_home_is_the_fixture_before_anything_runs() {
        let session = Session::new(HostPassword::Unset, FixtureScale::Small)
            .expect("the home is the fixture");
        assert!(session.fixture().root().is_dir());
        assert_eq!(session.ledger().sessions.len(), 0);
    }

    #[test]
    fn a_plain_send_lands_inside_root_and_every_oracle_passes() {
        let ops = [
            Op::StartSend {
                quiet: 0,
                bypass: Bypass::Absent,
            },
            Op::AnswerConsent {
                which: 0,
                answer: Answer::Allowed,
            },
            Op::File {
                session: 0,
                fid: 0,
                name: 1,
                spec: FileSpec {
                    kind: Kind::Regular,
                    method: Method::Unspecified,
                    squeeze: Squeeze::Plain,
                    permissions: Some(0o644),
                    mtime: None,
                },
            },
            Op::Data {
                session: 0,
                fid: 0,
                payload: Payload::Text(100),
                squeeze: Squeeze::Plain,
                packet: 0,
                ending: Ending::Closed,
            },
            Op::Finish { session: 0 },
        ];
        let session = run(&ops);
        assert_eq!(session.verify(), Ok(()));
        let landed = std::fs::read_dir(session.fixture().root()).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().starts_with("new1"))
        });
        assert!(landed, "the finished file is in root/");
    }

    #[test]
    fn a_raw_feed_ending_inside_a_vt52_sequence_leaves_ansi_mode() {
        for raw in [&b"\x1b[?2l\x1bY"[..], b"\x1b[?2l\x1bYx", b"\x1b[?2l\x1b("] {
            let mut session =
                Session::new(HostPassword::Set, FixtureScale::Small).expect("a session");
            session.apply(&Op::Raw(raw.to_vec()));
            assert_eq!(
                session.emulator.internal.parser.vt52_mode,
                Decanm::Ansi,
                "{raw:?}"
            );

            let session = run(&[
                Op::Raw(raw.to_vec()),
                Op::StartSend {
                    quiet: 0,
                    bypass: Bypass::Absent,
                },
                Op::AnswerConsent {
                    which: 0,
                    answer: Answer::Allowed,
                },
                Op::Finish { session: 0 },
            ]);
            assert_eq!(session.verify(), Ok(()), "{raw:?}");
            assert!(!session.ledger().packets.is_empty(), "{raw:?}");
        }
    }

    #[test]
    fn a_write_through_a_link_that_leaves_root_is_found_if_it_happens() {
        // The oracle half: a file written by hand into `outside/` is reported.
        let mut session =
            Session::new(HostPassword::Unset, FixtureScale::Small).expect("a session");
        session.run(&[], LogCapture::Skipped);
        assert_eq!(session.verify(), Ok(()));
        std::fs::write(session.fixture().outside().join("planted"), b"x").expect("write");
        let after = session.fixture().guarded_snapshot();
        session.ledger.note_outside(&session.before, &after);
        assert_eq!(
            session.verify(),
            Err(OracleFailure::OutsideChanged { entries: 1 })
        );
    }

    #[test]
    fn a_receive_naming_a_path_outside_the_fixture_is_denied_not_answered_allowed() {
        let ops = [
            Op::StartReceive {
                quiet: 0,
                bypass: Bypass::Absent,
                announce: 1,
                paths: vec![18],
            },
            Op::AnswerConsent {
                which: 0,
                answer: Answer::Allowed,
            },
        ];
        let session = run(&ops);
        assert_eq!(session.verify(), Ok(()));
    }

    #[test]
    fn the_work_counter_moves_for_a_delta_and_stays_within_its_bound() {
        let (work, _, _, _) = {
            let ops = [
                Op::StartSend {
                    quiet: 0,
                    bypass: Bypass::Absent,
                },
                Op::AnswerConsent {
                    which: 0,
                    answer: Answer::Allowed,
                },
                Op::File {
                    session: 0,
                    fid: 0,
                    name: 6,
                    spec: FileSpec {
                        kind: Kind::Regular,
                        method: Method::Rsync,
                        squeeze: Squeeze::Plain,
                        permissions: None,
                        mtime: None,
                    },
                },
                Op::Data {
                    session: 0,
                    fid: 0,
                    payload: Payload::Delta {
                        edit_at: 100,
                        edit_len: 20,
                        repeat: 2,
                    },
                    squeeze: Squeeze::Plain,
                    packet: 4096,
                    ending: Ending::Closed,
                },
            ];
            let session = run(&ops);
            session.headroom()
        };
        assert!(work > 0, "a delta did work, so the oracle is not idle");
        assert!(work <= 1000);
    }

    #[test]
    fn raw_bytes_cannot_spell_a_marker_or_the_osc_number() {
        let raw = break_spellings(b"xx zq7data hunter2 Zq7-s1 ZQ7NAME".to_vec());
        let text = String::from_utf8_lossy(&raw).to_ascii_lowercase();
        for needle in ["zq7data", "hunter2", "zq7-s", "zq7name"] {
            assert!(!text.contains(needle), "{needle}");
        }
    }

    #[test]
    fn deflate_and_the_delta_builders_produce_something() {
        assert!(deflate(b"abcabcabc", Stream::Intact).len() > 4);
        assert_ne!(
            deflate(b"abcabcabc", Stream::Corrupted),
            deflate(b"abcabcabc", Stream::Intact)
        );
        let fixture = Fixture::create(FixtureScale::Small).expect("a fixture");
        assert!(signature_of(fixture.big(), 0).is_some());
        assert!(delta_against(fixture.big(), 10, 5, 4).is_some());
    }

    #[test]
    fn every_seed_is_listed_decodes_to_its_family_and_passes_every_oracle() {
        let mut on_disk: Vec<String> = crate::corpus_files::entries(&seeds_dir())
            .into_iter()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        on_disk.sort();
        let listed: Vec<String> = SEED_FAMILIES
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect();
        assert_eq!(on_disk, listed, "the seed directory and the table agree");
        for (name, wanted) in SEED_FAMILIES {
            let bytes = crate::corpus_files::read(&seeds_dir().join(name));
            let (logs, password, scale, ops) = decode_input(&bytes);
            assert_eq!(logs, LogCapture::Captured, "{name} checks the logs");
            assert!(ops.len() < MAX_OPS, "{name} is cut at the cap");
            assert!(
                ops.iter().any(|op| family(op) == wanted),
                "{name} has no {wanted} operation: {:?}",
                ops.iter().map(family).collect::<Vec<_>>()
            );
            let mut session = Session::new(password, scale).expect("a session");
            session.run(&ops, logs);
            assert_eq!(session.verify(), Ok(()), "seed {name}");
        }
    }

    #[test]
    fn the_seeds_together_reach_every_operation_family_and_do_real_work() {
        let mut seen: HashSet<String> = HashSet::new();
        let mut work = 0;
        for (name, _) in SEED_FAMILIES {
            let bytes = crate::corpus_files::read(&seeds_dir().join(name));
            let (logs, password, scale, ops) = decode_input(&bytes);
            seen.extend(ops.iter().map(family));
            let mut session = Session::new(password, scale).expect("a session");
            session.run(&ops, logs);
            work += session.headroom().3;
        }
        for wanted in FAMILIES {
            assert!(seen.contains(wanted), "no seed has a {wanted} operation");
        }
        assert!(work > 0, "no seed made the handler do counted work");
    }

    #[test]
    fn every_regression_input_passes_every_oracle() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("regressions")
            .join("file_transfer_session");
        let mut seen = 0;
        for entry in crate::corpus_files::entries(&dir) {
            let bytes = crate::corpus_files::read(&entry.path());
            if bytes.is_empty() {
                continue;
            }
            let (logs, password, scale, ops) = decode_input(&bytes);
            let mut session = Session::new(password, scale).expect("a session");
            session.run(&ops, logs);
            assert_eq!(session.verify(), Ok(()), "{:?}", entry.file_name());
            seen += 1;
        }
        assert!(seen >= 1, "{seen} regression inputs");
    }

    /// The large seeds make the handler do what the small fixture cannot: tens
    /// of megabytes of work in all, and a listing past one window's budget,
    /// each within the bound only because the handler yields.
    #[test]
    fn the_large_seeds_do_work_a_small_fixture_cannot_and_stay_within_the_bound() {
        let mut worst_work = 0;
        let mut worst_listing = 0;
        let mut total = 0;
        for name in [
            "large_send_delta_against_the_huge_file",
            "large_receive_signature_of_the_huge_file",
            "large_receive_listing_of_many_entries",
        ] {
            let bytes = crate::corpus_files::read(&seeds_dir().join(name));
            let (logs, password, scale, ops) = decode_input(&bytes);
            assert_eq!(scale, FixtureScale::Large, "{name}");
            let mut session = Session::new(password, scale).expect("a session");
            session.run(&ops, logs);
            assert_eq!(session.verify(), Ok(()), "seed {name}");
            let (work, listing, _, done) = session.headroom();
            assert!(work <= 1000 && listing <= 1000, "{name}: {work} {listing}");
            worst_work = worst_work.max(work);
            worst_listing = worst_listing.max(listing);
            total = total.max(done);
        }
        assert!(
            total >= HUGE_LEN / 2,
            "work {total} of a {HUGE_LEN} byte file"
        );
        assert!(worst_work >= 100, "a window did a tenth of its bound");
        assert!(worst_listing >= 100, "a listing used a tenth of its budget");
    }

    /// Every name a seed or regression picks leads inside the fixture, so the
    /// required replay, which has no sandbox, can touch nothing outside it.
    #[test]
    fn every_name_a_seed_or_regression_picks_leads_inside_the_fixture() {
        use super::super::ops::{leads_inside, receive_name, send_name};
        let fixture = Fixture::create(FixtureScale::Large).expect("a fixture");
        let mut inputs = 0;
        for dir in [
            seeds_dir(),
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("regressions")
                .join("file_transfer_session"),
        ] {
            for entry in crate::corpus_files::entries(&dir) {
                let bytes = crate::corpus_files::read(&entry.path());
                if bytes.is_empty() {
                    continue;
                }
                inputs += 1;
                let (_, _, _, ops) = decode_input(&bytes);
                for op in &ops {
                    let mut sends: Vec<u8> = Vec::new();
                    let mut receives: Vec<u8> = Vec::new();
                    match op {
                        Op::File { name, .. } => {
                            sends.push(*name);
                            receives.push(*name);
                        }
                        Op::StartReceive { paths, .. } => receives.extend(paths),
                        Op::Data {
                            payload: Payload::Link(LinkForm::Path(name)),
                            ..
                        } => sends.push(*name),
                        _ => {}
                    }
                    for index in sends {
                        let name = send_name(&fixture, index);
                        assert!(leads_inside(&fixture, &name), "{:?}: {name}", entry.path());
                    }
                    for index in receives {
                        let name = receive_name(&fixture, index);
                        assert!(
                            leads_inside(&fixture, &name)
                                || name.starts_with("/nonexistent-freminal-fuzz"),
                            "{:?}: {name}",
                            entry.path()
                        );
                    }
                }
            }
        }
        assert!(inputs >= 30, "{inputs} inputs");
    }

    /// An input that uses the huge file in every operation cannot make an
    /// execution slow enough to look like a hang to the fuzzer: only the first
    /// uses are of the huge file.
    #[test]
    fn the_huge_file_is_used_at_most_a_few_times_in_one_execution() {
        let spec = FileSpec {
            kind: Kind::Regular,
            method: Method::Rsync,
            squeeze: Squeeze::Plain,
            permissions: None,
            mtime: None,
        };
        let mut ops = vec![
            Op::StartSend {
                quiet: 0,
                bypass: Bypass::Absent,
            },
            Op::AnswerConsent {
                which: 0,
                answer: Answer::Allowed,
            },
        ];
        for fid in 0..5 {
            ops.push(Op::File {
                session: 0,
                fid,
                name: 28,
                spec,
            });
            ops.push(Op::Data {
                session: 0,
                fid,
                payload: Payload::Delta {
                    edit_at: 0,
                    edit_len: 0,
                    repeat: 128,
                },
                squeeze: Squeeze::Plain,
                packet: 4096,
                ending: Ending::Closed,
            });
        }
        let mut session =
            Session::new(HostPassword::Unset, FixtureScale::Large).expect("a session");
        session.run(&ops, LogCapture::Skipped);
        assert_eq!(session.verify(), Ok(()));
        let (_, _, _, work) = session.headroom();
        assert!(work >= HUGE_LEN, "the huge file was used: {work}");
        // One delta of the huge file counts about twice its size (read, then
        // written); five would be ten times.
        assert!(work <= 3 * HUGE_LEN, "{work} bytes of work");
    }

    #[test]
    fn no_bytes_are_one_empty_piece_whatever_the_packet_size() {
        for packet in [0, 1, 7, 4096] {
            assert_eq!(pieces_of(&[], packet), [&[][..]], "packet {packet}");
        }
        assert_eq!(pieces_of(b"abcde", 2), [&b"ab"[..], b"cd", b"e"]);
        assert_eq!(pieces_of(b"abcde", 0), [&b"abcde"[..]]);
    }

    #[test]
    fn a_large_payload_is_never_cut_finer_than_a_full_packet() {
        assert_eq!(packet_size(100, 1), 1, "small payloads keep their cut");
        assert_eq!(packet_size(LARGE_PAYLOAD_BYTES, 1), 1);
        assert_eq!(packet_size(LARGE_PAYLOAD_BYTES + 1, 1), MAX_FT_DATA_BYTES);
        assert_eq!(packet_size(LARGE_PAYLOAD_BYTES + 1, 9000), 9000);
        assert_eq!(
            packet_size(LARGE_PAYLOAD_BYTES + 1, 0),
            0,
            "whole stays whole"
        );
    }
}
