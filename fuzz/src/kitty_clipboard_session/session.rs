// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The session: a headless emulator with a fake GUI around it.

use super::ledger::{Exemption, Expectation, Ledger, Quiescence};
use super::ops::{
    ConsentChoice, LogCapture, MAX_RAW_BYTES, MimeShape, MimeSpec, ModeAction, NAME_MARKER, Op,
    OutcomeSpec, PW_MARKER, ReadSpec, SecretSpec, TEXT_MARKER, TagSpec, WriteEnd, WriteSpec,
    WriterDrain, decode_input, defuse_ids, paste_seed,
};
use super::oracles::{
    OracleFailure, break_spellings, check_bounded, check_caps, check_framing, check_no_payload,
    check_terminal_statuses,
};
use super::packets::{
    RequestKind, list_packet, read_bytes, read_is_valid, read_packet, write_bytes,
};
use freminal_common::buffer_states::consent::{ConsentAnswer, ConsentDecision, ConsentId};
use freminal_common::buffer_states::kitty_clipboard::{ClipboardLocation, RequestTag};
use freminal_common::buffer_states::window_manipulation::{
    KittyClipboardReadRequest, WindowManipulation,
};
use freminal_common::config::KittyClipboardReadPolicy;
use freminal_common::host_capabilities::{
    ClipboardMimeSupport, HostCapabilities, KittyClipboardSupport, PrimarySelection,
};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::io::{
    GuiReply, KittyClipboardReadOutcome, KittyClipboardStatus, KittyMimeListing,
};
use freminal_terminal_emulator::log_capture::capture;
use freminal_terminal_emulator::terminal_handler::{
    ConsentReceipt, MAX_KITTY_CLIPBOARD_READ_TYPES, PacedProgress, PumpTrigger,
};
use std::collections::VecDeque;
use std::sync::Arc;

/// Most [`Op`]s the pump loops and the settle loop run before they give up
/// and report the session as not quiescent.
const LOOP_LIMIT: usize = 200_000;

/// Start of every request `id` the harness generates; the operation index
/// follows. The harness never lets raw bytes echo an `id` at all, so this only
/// has to be unique among the harness's own requests.
const TAG_PREFIX: &str = "Zq7-";

/// Bytes appended to every raw feed: CAN aborts a half-fed string, and `ESC <`
/// leaves VT52 mode (a raw `CSI ? 2 l` would otherwise swallow every later
/// structured packet). `ESC <` is sent twice because raw bytes that end in a
/// VT52 cursor address (`ESC Y`) take the CAN and the ESC as its row and
/// column, which leaves the `<` of the first one to be printed.
const RAW_EPILOGUE: &[u8] = b"\x18\x1b<\x1b<";

/// What one item the fake GUI supplies (a type with its name, a listed name)
/// may add to the output besides its own bytes: the `id` and the base64 type
/// name echoed in every `DATA` packet it travels in, plus framing.
const SUPPLIED_ITEM_OVERHEAD: usize = 768;

/// The paste-password seed of [`Session::new`], so no harness path draws from
/// the operating system's random source.
const DEFAULT_PASTE_SEED: u64 = 0;

/// What the fake GUI has been asked and has not answered.
#[derive(Default)]
struct FakeGui {
    consents: VecDeque<ConsentId>,
    reads: VecDeque<(Option<RequestTag>, KittyClipboardReadRequest)>,
    writes: VecDeque<Option<RequestTag>>,
    answered: Vec<ConsentId>,
}

/// What the harness knows of mode `?5522`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModeKnowledge {
    Set,
    Reset,
    Unknown,
}

/// Whether the settle loop reached the end.
enum PumpEnd {
    Idle,
    Blocked,
    GaveUp,
}

type Drain = Box<dyn FnMut() -> Vec<PtyWrite>>;

/// A headless emulator with a fake GUI around it, and the ledger of what
/// happened.
pub struct Session {
    emulator: TerminalEmulator,
    drain: Drain,
    gui: FakeGui,
    ledger: Ledger,
    support: KittyClipboardSupport,
    writer: WriterDrain,
    open_write: Option<usize>,
    mode: ModeKnowledge,
    /// Every byte drained from the emulator, in order.
    #[cfg(test)]
    written: Vec<u8>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// A session whose host offers PRIMARY and any MIME type and asks the user
    /// before a read, with the fixed [`DEFAULT_PASTE_SEED`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_paste_seed(DEFAULT_PASTE_SEED)
    }

    /// A session like [`Session::new`] whose emulator issues paste passwords
    /// from `seed`, so the same operations always write the same bytes.
    #[must_use]
    pub fn with_paste_seed(seed: u64) -> Self {
        let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
        emulator.internal.handler.seed_paste_passwords(seed);
        let mut session = Self {
            emulator,
            drain: Box::new(move || write_rx.try_iter().collect()),
            gui: FakeGui::default(),
            ledger: Ledger::new(),
            support: KittyClipboardSupport {
                read_policy: KittyClipboardReadPolicy::Ask,
                primary: PrimarySelection::Available,
                mime: ClipboardMimeSupport::AnyMime,
            },
            writer: WriterDrain::Draining,
            open_write: None,
            mode: ModeKnowledge::Reset,
            #[cfg(test)]
            written: Vec::new(),
        };
        session.apply_support();
        session
    }

    /// Decode a whole fuzz input, seed the paste passwords from it and run it:
    /// exactly what the fuzz target does for each input.
    #[must_use]
    pub fn run_input(data: &[u8]) -> Self {
        let (logs, ops) = decode_input(data);
        let mut session = Self::with_paste_seed(paste_seed(data));
        session.run(&ops, logs);
        session
    }

    /// The ledger, for the tests that inspect it.
    #[cfg(test)]
    #[must_use]
    pub(super) const fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    fn apply_support(&mut self) {
        self.emulator
            .internal
            .handler
            .set_host_capabilities(HostCapabilities {
                kitty_clipboard: self.support,
                ..HostCapabilities::default()
            });
    }

    /// Run every operation, then settle; with [`LogCapture::Captured`] every log
    /// line of the run is recorded for the payload oracle.
    pub fn run(&mut self, ops: &[Op], logs: LogCapture) {
        let mut body = || {
            for (index, op) in ops.iter().enumerate() {
                self.apply(index, op);
            }
            self.settle();
        };
        match logs {
            LogCapture::Captured => {
                let events = capture(body);
                self.ledger
                    .set_logs(events.into_iter().map(|(_, message)| message).collect());
            }
            LogCapture::Skipped => body(),
        }
    }

    /// Run every oracle.
    ///
    /// # Errors
    /// The first failure, in the order framing, caps, payload, statuses,
    /// bounds.
    pub fn verify(&self) -> Result<(), OracleFailure> {
        check_framing(&self.ledger)?;
        check_caps(&self.ledger)?;
        check_no_payload(&self.ledger)?;
        check_terminal_statuses(&self.ledger)?;
        check_bounded(&self.ledger)
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.emulator.handle_incoming_data(bytes);
    }

    fn harvest(&mut self) -> usize {
        let commands = std::mem::take(&mut self.emulator.internal.window_commands);
        let count = commands.len();
        for command in commands {
            self.ledger.note_command(&command);
            match command {
                WindowManipulation::RequestConsent { id, .. } => self.gui.consents.push_back(id),
                WindowManipulation::WithdrawConsent(id) => {
                    self.gui.consents.retain(|pending| *pending != id);
                }
                WindowManipulation::ReadClipboardContent { tag, request, .. } => {
                    self.gui.reads.push_back((tag, request));
                }
                WindowManipulation::SetClipboardContent { tag, .. } => {
                    self.gui.writes.push_back(tag);
                }
                _ => {}
            }
        }
        self.ledger
            .note_outstanding_consents(self.gui.consents.len());
        count
    }

    fn drain_writes(&mut self) {
        for message in (self.drain)() {
            if let PtyWrite::Write(bytes) = message {
                #[cfg(test)]
                self.written.extend_from_slice(&bytes);
                self.ledger.record_write(&bytes);
            }
        }
    }

    /// Pump until nothing is waiting on the writer, draining between pumps
    /// unless the writer is stalled.
    fn pump(&mut self, trigger: PumpTrigger) -> PumpEnd {
        for _ in 0..LOOP_LIMIT {
            if self.writer == WriterDrain::Draining {
                self.drain_writes();
            }
            match self.emulator.pump_paced_replies(trigger) {
                PacedProgress::Idle => return PumpEnd::Idle,
                PacedProgress::Blocked if self.writer == WriterDrain::Stalled => {
                    return PumpEnd::Blocked;
                }
                PacedProgress::Blocked | PacedProgress::Yielded => {}
            }
        }
        PumpEnd::GaveUp
    }

    fn after_op(&mut self, fed: usize) {
        let mut commands = self.harvest();
        let _end = self.pump(PumpTrigger::Activity);
        commands += self.harvest();
        if self.writer == WriterDrain::Draining {
            self.drain_writes();
        }
        self.ledger.note_op(fed, commands);
    }

    fn unique_tag(index: usize) -> String {
        format!("{TAG_PREFIX}{index}")
    }

    /// Apply one operation.
    pub fn apply(&mut self, index: usize, op: &Op) {
        let fed = match op {
            Op::Write(spec) => self.apply_write(index, spec),
            Op::Read(spec) => self.apply_read(index, spec),
            Op::List { tag, location } => self.apply_list(index, *tag, *location),
            Op::ReadWithPastePassword {
                tag,
                location,
                name,
            } => self.apply_password_read(index, *tag, *location, name),
            Op::Mode5522(action) => self.apply_mode(*action),
            Op::Ris => {
                self.reset_write(Exemption::WriteDroppedByReset);
                self.mode = ModeKnowledge::Reset;
                self.feed_counted(b"\x1bc")
            }
            Op::Decstr => {
                self.mode = ModeKnowledge::Reset;
                self.feed_counted(b"\x1b[!p")
            }
            Op::Raw(bytes) => self.apply_raw(bytes),
            Op::AnswerConsent { .. }
            | Op::AnswerRead { .. }
            | Op::AnswerWrite { .. }
            | Op::PasteEvent { .. } => {
                self.apply_answer(index, op);
                0
            }
            Op::SetReadPolicy(policy) => {
                self.support.read_policy = *policy;
                self.apply_support();
                0
            }
            Op::StallWriter(writer) => {
                self.writer = *writer;
                0
            }
            Op::Pump => {
                let _progress = self.emulator.pump_paced_replies(PumpTrigger::Timer);
                0
            }
        };
        self.after_op(fed);
    }

    fn feed_counted(&mut self, bytes: &[u8]) -> usize {
        self.feed(bytes);
        bytes.len()
    }

    /// The write in flight, if any, will get no reply for `reason`.
    fn reset_write(&mut self, reason: Exemption) {
        if let Some(open) = self.open_write.take() {
            self.ledger.relax(open, reason);
        }
    }

    fn apply_write(&mut self, index: usize, spec: &WriteSpec) -> usize {
        let unique = Self::unique_tag(index);
        self.reset_write(Exemption::WriteReplaced);
        let expectation = match spec.end {
            WriteEnd::StopEarly => Expectation::AtMostOne(Exemption::WriteNeverEnded),
            _ => Expectation::OneTerminal,
        };
        let request = self.ledger.issue(
            RequestKind::Write,
            spec.tag.echoed(&unique),
            index,
            expectation,
        );
        if spec.end == WriteEnd::StopEarly {
            self.open_write = Some(request);
        }
        let bytes = write_bytes(spec, spec.tag.wire_bytes(&unique).as_deref());
        self.feed_counted(&bytes)
    }

    fn apply_read(&mut self, index: usize, spec: &ReadSpec) -> usize {
        let unique = Self::unique_tag(index);
        let names: Vec<Vec<u8>> = spec.types.iter().map(|m| m.name_bytes()).collect();
        let expectation = if read_is_valid(&names) {
            Expectation::OneTerminal
        } else {
            Expectation::NoReply(Exemption::InvalidRead)
        };
        self.ledger.issue(
            RequestKind::Read,
            spec.tag.echoed(&unique),
            index,
            expectation,
        );
        let bytes = read_bytes(spec, spec.tag.wire_bytes(&unique).as_deref());
        self.feed_counted(&bytes)
    }

    fn apply_list(&mut self, index: usize, tag: TagSpec, location: ClipboardLocation) -> usize {
        let unique = Self::unique_tag(index);
        self.ledger.issue(
            RequestKind::Read,
            tag.echoed(&unique),
            index,
            Expectation::OneTerminal,
        );
        let bytes = list_packet(location, tag.wire_bytes(&unique).as_deref());
        self.feed_counted(&bytes)
    }

    fn apply_password_read(
        &mut self,
        index: usize,
        tag: TagSpec,
        location: ClipboardLocation,
        name: &SecretSpec,
    ) -> usize {
        let unique = Self::unique_tag(index);
        self.ledger.issue(
            RequestKind::Read,
            tag.echoed(&unique),
            index,
            Expectation::OneTerminal,
        );
        let password = self.ledger.latest_password().map_or_else(
            || [PW_MARKER, b"unissued"].concat(),
            |(_, raw)| raw.to_vec(),
        );
        let names = [b"text/plain".to_vec()];
        let bytes = read_packet(
            location,
            tag.wire_bytes(&unique).as_deref(),
            &names,
            name.bytes(NAME_MARKER).as_deref(),
            Some(&password),
        );
        self.feed_counted(&bytes)
    }

    fn apply_mode(&mut self, action: ModeAction) -> usize {
        match action {
            ModeAction::Set => {
                self.mode = ModeKnowledge::Set;
                self.feed_counted(b"\x1b[?5522h")
            }
            ModeAction::Reset => {
                self.mode = ModeKnowledge::Reset;
                self.feed_counted(b"\x1b[?5522l")
            }
            ModeAction::Query => {
                let expected = match self.mode {
                    ModeKnowledge::Set => Some(1),
                    ModeKnowledge::Reset => Some(2),
                    ModeKnowledge::Unknown => None,
                };
                self.ledger.note_mode_query(expected);
                self.feed_counted(b"\x1b[?5522$p")
            }
        }
    }

    fn apply_raw(&mut self, bytes: &[u8]) -> usize {
        self.ledger.note_raw();
        // Raw bytes may end, replace or abort the write the harness left open.
        if let Some(open) = self.open_write {
            self.ledger.relax(open, Exemption::RawInput);
        }
        self.mode = ModeKnowledge::Unknown;
        let mut fed = break_spellings(defuse_ids(bytes.to_vec()), &self.ledger);
        fed.truncate(MAX_RAW_BYTES);
        fed.extend_from_slice(RAW_EPILOGUE);
        // Ordinary printed text, which no log may hold.
        fed.extend_from_slice(TEXT_MARKER);
        self.feed_counted(&fed)
    }

    /// The fake GUI answers something it was asked, or a paste happens.
    fn apply_answer(&mut self, index: usize, op: &Op) {
        match op {
            Op::AnswerConsent { which, answer } => self.answer_consent(*which, *answer),
            Op::AnswerRead { which, outcome } => self.answer_read(index, *which, outcome),
            Op::AnswerWrite { which, status } => self.answer_write(*which, *status),
            Op::PasteEvent { location, listing } => {
                let names: Vec<String> = listing
                    .iter()
                    .map(|m| String::from_utf8_lossy(&m.name_bytes()).into_owned())
                    .collect();
                self.supply_names(&names);
                self.emulator.write_gui_reply(&GuiReply::KittyPasteEvent {
                    location: *location,
                    listing: KittyMimeListing::new(names),
                });
            }
            _ => {}
        }
    }

    fn supply_names(&mut self, names: &[String]) {
        let bytes = names.iter().fold(0_usize, |sum, name| {
            sum.saturating_add(name.len())
                .saturating_add(SUPPLIED_ITEM_OVERHEAD)
        });
        self.ledger.note_supplied(bytes);
    }

    fn answer_consent(&mut self, which: u8, choice: ConsentChoice) {
        let answer = match choice {
            ConsentChoice::Allowed | ConsentChoice::Stale => {
                ConsentAnswer::Decided(ConsentDecision::Allowed)
            }
            ConsentChoice::AllowedForSession => {
                ConsentAnswer::Decided(ConsentDecision::AllowedForSession)
            }
            ConsentChoice::Denied => ConsentAnswer::Decided(ConsentDecision::Denied),
            ConsentChoice::NotAsked(reason) => ConsentAnswer::NotAsked(reason),
        };
        if choice == ConsentChoice::Stale {
            let id = if self.gui.answered.is_empty() {
                ConsentId::new(u64::MAX.saturating_sub(u64::from(which)))
            } else {
                let at = usize::from(which) % self.gui.answered.len();
                self.gui
                    .answered
                    .get(at)
                    .copied()
                    .unwrap_or(ConsentId::new(u64::MAX))
            };
            if self.emulator.receive_consent_answer(id, answer) != ConsentReceipt::Ignored {
                self.ledger.stale_accepted += 1;
            }
            return;
        }
        if self.gui.consents.is_empty() {
            return;
        }
        let at = usize::from(which) % self.gui.consents.len();
        let Some(id) = self.gui.consents.remove(at) else {
            return;
        };
        if self.emulator.receive_consent_answer(id, answer) == ConsentReceipt::Ignored {
            self.ledger.live_ignored += 1;
        }
        self.gui.answered.push(id);
        if self.gui.answered.len() > 64 {
            self.gui.answered.remove(0);
        }
    }

    fn answer_read(&mut self, index: usize, which: u8, outcome: &OutcomeSpec) {
        if self.gui.reads.is_empty() {
            // Nobody is waiting: the answer must be ignored. It carries a
            // tag of its own, so an answer that is taken shows up as a reply
            // to a request that is owed none.
            let unique = Self::unique_tag(index);
            let tag = RequestTag::sanitise(unique.as_bytes());
            self.ledger.issue(
                RequestKind::Read,
                Some(unique),
                index,
                Expectation::NoReply(Exemption::StaleAnswer),
            );
            let reply = self.build_outcome(None, outcome);
            self.emulator
                .write_gui_reply(&GuiReply::KittyClipboardData {
                    tag,
                    outcome: reply,
                });
            return;
        }
        let at = usize::from(which) % self.gui.reads.len();
        let Some((tag, request)) = self.gui.reads.remove(at) else {
            return;
        };
        let reply = self.build_outcome(Some(&request), outcome);
        self.emulator
            .write_gui_reply(&GuiReply::KittyClipboardData {
                tag,
                outcome: reply,
            });
    }

    /// The outcome the fake GUI answers with. Types are drawn from the request
    /// so the answer never holds more than was asked for.
    fn build_outcome(
        &mut self,
        request: Option<&KittyClipboardReadRequest>,
        spec: &OutcomeSpec,
    ) -> KittyClipboardReadOutcome {
        match spec {
            OutcomeSpec::Error(status) => KittyClipboardReadOutcome::Error(*status),
            OutcomeSpec::List(names) => {
                let names: Vec<String> = names
                    .iter()
                    .map(|m| String::from_utf8_lossy(&m.name_bytes()).into_owned())
                    .collect();
                self.supply_names(&names);
                KittyClipboardReadOutcome::List(names)
            }
            OutcomeSpec::Types(picks) => {
                let asked: Vec<String> = match request {
                    Some(KittyClipboardReadRequest::Types(names)) => names
                        .iter()
                        .map(|n| String::from_utf8_lossy(n.as_slice()).into_owned())
                        .collect(),
                    _ => Vec::new(),
                };
                let mut types = Vec::new();
                for (selector, data) in picks.iter().take(MAX_KITTY_CLIPBOARD_READ_TYPES) {
                    let name = if asked.is_empty() {
                        String::from_utf8_lossy(
                            &MimeSpec {
                                shape: MimeShape::Marked,
                                tail: *selector,
                            }
                            .name_bytes(),
                        )
                        .into_owned()
                    } else {
                        asked
                            .get(usize::from(*selector) % asked.len())
                            .cloned()
                            .unwrap_or_default()
                    };
                    let bytes = data.to_bytes();
                    self.ledger.note_supplied(
                        bytes
                            .len()
                            .saturating_add(name.len())
                            .saturating_add(SUPPLIED_ITEM_OVERHEAD),
                    );
                    types.push((name, Arc::from(bytes)));
                }
                KittyClipboardReadOutcome::Types(types)
            }
        }
    }

    fn answer_write(&mut self, which: u8, status: KittyClipboardStatus) {
        if self.gui.writes.is_empty() {
            return;
        }
        let at = usize::from(which) % self.gui.writes.len();
        let Some(tag) = self.gui.writes.remove(at) else {
            return;
        };
        self.emulator
            .write_gui_reply(&GuiReply::KittyClipboardWrite { tag, status });
    }

    /// Resume the writer and answer everything still pending, in the order it
    /// was asked, until the pump is idle and nothing waits for an answer.
    pub fn settle(&mut self) {
        self.writer = WriterDrain::Draining;
        let mut quiescent = false;
        for _ in 0..LOOP_LIMIT {
            self.harvest();
            self.drain_writes();
            if self.answer_one_pending() {
                continue;
            }
            match self.pump(PumpTrigger::Activity) {
                PumpEnd::Idle => {
                    self.harvest();
                    self.drain_writes();
                    if self.gui_is_idle() {
                        quiescent = true;
                        break;
                    }
                }
                PumpEnd::Blocked | PumpEnd::GaveUp => break,
            }
        }
        let quiescence = if quiescent {
            Quiescence::Reached
        } else {
            Quiescence::NotReached
        };
        let dropped = self.emulator.internal.handler.dropped_replies();
        self.ledger.finish(quiescence, dropped);
    }

    const fn gui_is_idle(&self) -> bool {
        self.gui.consents.is_empty() && self.gui.reads.is_empty() && self.gui.writes.is_empty()
    }

    /// Answer the oldest pending consent, read or write. Whether anything was
    /// pending.
    fn answer_one_pending(&mut self) -> bool {
        if let Some(id) = self.gui.consents.pop_front() {
            let _receipt = self
                .emulator
                .receive_consent_answer(id, ConsentAnswer::Decided(ConsentDecision::Allowed));
            self.gui.answered.push(id);
            return true;
        }
        if let Some((tag, request)) = self.gui.reads.pop_front() {
            let outcome = match request {
                KittyClipboardReadRequest::List => {
                    let names = vec!["text/plain".to_owned()];
                    self.supply_names(&names);
                    KittyClipboardReadOutcome::List(names)
                }
                KittyClipboardReadRequest::Types(names) => {
                    let mut types = Vec::new();
                    for name in &names {
                        let name = String::from_utf8_lossy(name.as_slice()).into_owned();
                        let data: Arc<[u8]> = Arc::from(&b"ok"[..]);
                        self.ledger.note_supplied(
                            data.len()
                                .saturating_add(name.len())
                                .saturating_add(SUPPLIED_ITEM_OVERHEAD),
                        );
                        types.push((name, data));
                    }
                    KittyClipboardReadOutcome::Types(types)
                }
            };
            self.emulator
                .write_gui_reply(&GuiReply::KittyClipboardData { tag, outcome });
            return true;
        }
        if let Some(tag) = self.gui.writes.pop_front() {
            self.emulator
                .write_gui_reply(&GuiReply::KittyClipboardWrite {
                    tag,
                    status: KittyClipboardStatus::Done,
                });
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::super::ops::{CancelByte, DATA_MARKER, MAX_OPS, decode_ops};
    use super::super::ops::{MimeShape, MimeSpec, TagShape, TagSpec};
    use super::super::packets::WireStatus;
    use super::super::test_support::{noise, plain, plain_text, read_spec, write_spec};
    use super::*;
    use freminal_common::buffer_states::modes::decanm::Decanm;

    fn run(ops: &[Op]) -> Session {
        let mut session = Session::new();
        session.run(ops, LogCapture::Captured);
        session
    }

    #[test]
    fn a_plain_write_gets_one_done() {
        let session = run(&[Op::Write(write_spec(WriteEnd::Complete))]);
        assert_eq!(session.verify(), Ok(()));
        assert!(session.ledger().packets.iter().any(|(_, p)| {
            p.kind == RequestKind::Write
                && p.status == WireStatus::Final(KittyClipboardStatus::Done)
        }));
    }

    #[test]
    fn a_read_is_prompted_answered_and_closed() {
        let session = run(&[Op::Read(read_spec(vec![plain_text()]))]);
        assert_eq!(session.verify(), Ok(()));
        assert!(
            session
                .ledger()
                .packets
                .iter()
                .any(|(_, p)| p.status == WireStatus::Data)
        );
    }

    #[test]
    fn replaced_stopped_and_reset_writes_need_no_reply() {
        let session = run(&[
            Op::Write(write_spec(WriteEnd::StopEarly)),
            Op::Write(write_spec(WriteEnd::Complete)),
            Op::Write(write_spec(WriteEnd::StopEarly)),
            Op::Ris,
        ]);
        assert_eq!(session.verify(), Ok(()));
    }

    #[test]
    fn aborted_and_invalid_writes_get_one_status() {
        let session = run(&[
            Op::Write(write_spec(WriteEnd::BadBase64)),
            Op::Write(write_spec(WriteEnd::Cancelled(CancelByte::Can))),
            Op::Write(write_spec(WriteEnd::Cancelled(CancelByte::Sub))),
        ]);
        assert_eq!(session.verify(), Ok(()));
    }

    #[test]
    fn a_stalled_writer_that_resumes_delivers_everything() {
        let session = run(&[
            Op::StallWriter(WriterDrain::Stalled),
            Op::Write(write_spec(WriteEnd::Complete)),
            Op::Read(read_spec(vec![plain_text()])),
            Op::Pump,
        ]);
        assert_eq!(session.verify(), Ok(()));
    }

    #[test]
    fn paste_events_reads_with_the_password_and_modes_check_out() {
        let session = run(&[
            Op::Mode5522(ModeAction::Set),
            Op::Mode5522(ModeAction::Query),
            Op::PasteEvent {
                location: ClipboardLocation::Clipboard,
                listing: vec![plain_text()],
            },
            Op::ReadWithPastePassword {
                tag: plain(),
                location: ClipboardLocation::Clipboard,
                name: SecretSpec::Marked(vec![1]),
            },
            Op::Mode5522(ModeAction::Reset),
            Op::Mode5522(ModeAction::Query),
            Op::SetReadPolicy(KittyClipboardReadPolicy::Off),
            Op::Read(read_spec(vec![plain_text()])),
            Op::List {
                tag: plain(),
                location: ClipboardLocation::Primary,
            },
        ]);
        assert_eq!(session.verify(), Ok(()));
        assert_eq!(session.ledger().mode_replies, vec![1, 2]);
    }

    fn paste_ops() -> Vec<Op> {
        let paste = || Op::PasteEvent {
            location: ClipboardLocation::Clipboard,
            listing: vec![plain_text()],
        };
        let password_read = || Op::ReadWithPastePassword {
            tag: plain(),
            location: ClipboardLocation::Clipboard,
            name: SecretSpec::Marked(vec![1]),
        };
        vec![
            Op::Mode5522(ModeAction::Set),
            paste(),
            password_read(),
            paste(),
            Op::Ris,
            Op::Mode5522(ModeAction::Set),
            paste(),
            password_read(),
        ]
    }

    fn run_seeded(seed: u64) -> Session {
        let mut session = Session::with_paste_seed(seed);
        session.run(&paste_ops(), LogCapture::Captured);
        session
    }

    #[test]
    fn the_same_seed_and_operations_write_the_same_bytes() {
        let first = run_seeded(7);
        let second = run_seeded(7);
        assert_eq!(first.verify(), Ok(()));
        assert_ne!(first.written.len(), 0);
        assert_eq!(first.written, second.written);
    }

    #[test]
    fn a_different_seed_writes_a_different_password() {
        let first = run_seeded(7);
        let other = run_seeded(8);
        assert_eq!(other.verify(), Ok(()));
        assert_ne!(first.written, other.written);
        assert_ne!(
            first.ledger().latest_password(),
            other.ledger().latest_password()
        );
    }

    #[test]
    fn a_committed_paste_seed_replays_byte_for_byte_through_the_fuzz_target_path() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("seeds")
            .join("kitty_clipboard_session")
            .join("paste_event_then_password_read");
        let data = crate::corpus_files::read(&path);
        let (_, ops) = decode_input(&data);
        assert!(
            ops.iter().any(|op| matches!(op, Op::PasteEvent { .. })),
            "the seed holds a paste event"
        );
        let first = Session::run_input(&data);
        let second = Session::run_input(&data);
        assert_eq!(first.verify(), Ok(()));
        assert_eq!(second.verify(), Ok(()));
        assert_ne!(first.written.len(), 0);
        assert_eq!(first.written, second.written);
        assert_eq!(
            first.ledger().latest_password().map(|(text, _)| text),
            Some("L5jwNWhdT0hZ8UBQtwjRuA==")
        );
    }

    #[test]
    fn a_pinned_seed_issues_a_pinned_password() {
        let session = run_seeded(7);
        assert_eq!(
            session.ledger().latest_password().map(|(text, _)| text),
            Some("2iEeamY703MRqr7Lhr7aPw==")
        );
    }

    /// Raw bytes that spell the data marker once the terminal has dropped
    /// controls from a string body, or decoded a hex name, are not payload.
    fn assert_raw_spells_no_payload(raw: &[u8]) {
        let session = run(&[Op::Raw(raw.to_vec())]);
        assert_eq!(session.verify(), Ok(()), "{raw:?}");
    }

    fn hex_text(text: &[u8]) -> String {
        text.iter()
            .flat_map(|byte| [byte >> 4, byte & 0x0f])
            .filter_map(|nibble| char::from_digit(u32::from(nibble), 16))
            .collect()
    }

    #[test]
    fn a_raw_feed_ending_inside_a_vt52_sequence_leaves_ansi_mode() {
        for raw in [&b"\x1b[?2l\x1bY"[..], b"\x1b[?2l\x1bYx", b"\x1b[?2l\x1b("] {
            let mut session = Session::new();
            session.apply(0, &Op::Raw(raw.to_vec()));
            assert_eq!(
                session.emulator.internal.parser.vt52_mode,
                Decanm::Ansi,
                "{raw:?}"
            );

            let session = run(&[
                Op::Raw(raw.to_vec()),
                Op::Write(write_spec(WriteEnd::Complete)),
            ]);
            assert_eq!(session.verify(), Ok(()), "{raw:?}");
            assert!(
                session.ledger().packets.iter().any(|(_, p)| {
                    p.kind == RequestKind::Write
                        && p.status == WireStatus::Final(KittyClipboardStatus::Done)
                }),
                "{raw:?}"
            );
        }
    }

    /// A failing sequence logs the parser's trace, which follows the text the
    /// earlier raw feed printed.
    #[test]
    fn a_later_invalid_sequence_logs_none_of_the_printed_text() {
        let session = run(&[Op::Raw(b"plain".to_vec()), Op::Raw(b"\x1b%q".to_vec())]);
        // The epilogue's own `ESC <` is invalid in ANSI mode, so the line has
        // to be one that shows this sequence.
        assert!(
            session
                .ledger()
                .logs
                .iter()
                .any(|line| line.contains("text (") && line.contains("%q")),
            "the trace was logged"
        );
        assert_eq!(session.verify(), Ok(()));
    }

    #[test]
    fn controls_inside_an_osc_title_do_not_make_raw_bytes_spell_a_marker() {
        let hex = hex_text(DATA_MARKER);
        let (head, tail) = hex.split_at(4);
        assert_raw_spells_no_payload(
            &[
                b"\x1b]2;".as_slice(),
                head.as_bytes(),
                b"\x01",
                tail.as_bytes(),
                b"\x07",
            ]
            .concat(),
        );
    }

    #[test]
    fn controls_inside_a_notification_title_do_not_make_raw_bytes_spell_a_marker() {
        assert_raw_spells_no_payload(b"\x1b]777;notify;FUZZ-DA\x01TA-7f3a;b\x07");
    }

    #[test]
    fn an_uppercase_hex_name_in_xtgettcap_does_not_make_raw_bytes_spell_a_marker() {
        let hex = hex_text(DATA_MARKER).to_ascii_uppercase();
        assert_raw_spells_no_payload(&[b"\x1bP+q".as_slice(), hex.as_bytes(), b"\x1b\\"].concat());
    }

    #[test]
    fn the_hex_of_a_hex_spelling_in_xtgettcap_does_not_make_raw_bytes_spell_a_marker() {
        let inner = hex_text(DATA_MARKER);
        for hex in [
            hex_text(inner.as_bytes()),
            hex_text(inner.as_bytes()).to_ascii_uppercase(),
        ] {
            assert_raw_spells_no_payload(
                &[b"\x1bP+q".as_slice(), hex.as_bytes(), b"\x1b\\"].concat(),
            );
        }
    }

    #[test]
    fn raw_bytes_mixed_with_requests_keep_the_oracles_quiet() {
        for seed in 0..10_u64 {
            let ops = decode_ops(&noise(seed + 100, 1500));
            let session = run(&ops);
            assert_eq!(session.verify(), Ok(()), "seed {seed}");
        }
    }

    /// Each seed and the operation family it exists to reach.
    const SEED_FAMILIES: &[(&str, &str)] = &[
        ("decstr_mid_read", "Decstr"),
        ("decstr_mid_write", "Decstr"),
        ("listing", "AnswerRead"),
        ("listing_primary_with_error", "List"),
        ("mode_set_query_reset", "Mode5522"),
        (
            "mode_set_then_ris_then_password_read",
            "ReadWithPastePassword",
        ),
        ("paste_event_after_reset", "PasteEvent"),
        ("paste_event_then_password_read", "ReadWithPastePassword"),
        ("raw_half_packet_then_write", "Raw"),
        ("raw_mode_and_reset_bytes", "Raw"),
        ("raw_osc_5522_read", "Raw"),
        ("read_allowed", "AnswerConsent"),
        ("read_denied", "AnswerConsent"),
        ("read_gui_error", "AnswerRead"),
        ("read_many_types_over_cap", "Read"),
        ("read_not_asked", "AnswerConsent"),
        ("read_policy_off", "SetReadPolicy"),
        ("read_primary", "Read"),
        ("read_session_then_prompt_free", "AnswerConsent"),
        ("read_stale_consent_answer", "AnswerConsent"),
        ("read_two_in_flight_busy", "Read"),
        ("read_unanswered_until_the_end", "Read"),
        ("read_with_name_and_password", "Read"),
        ("ris_mid_read", "Ris"),
        ("ris_mid_write", "Ris"),
        ("stale_read_answer", "AnswerRead"),
        ("stalled_many_writes", "StallWriter"),
        ("stalled_multi_megabyte_read", "StallWriter"),
        ("write_answered_with_each_status", "AnswerWrite"),
        ("write_bad_base64", "Write"),
        ("write_cancelled_can", "Write"),
        ("write_cancelled_sub", "Write"),
        ("write_id_on_every_packet", "Write"),
        ("write_noisy_and_junk_ids", "Write"),
        ("write_over_type_cap", "Write"),
        ("write_stopped_then_replaced", "Write"),
        ("write_tens_of_kilobytes", "Write"),
        ("write_text_plain", "Write"),
        ("write_two_types_with_alias_primary", "Write"),
        ("write_without_id", "Write"),
    ];

    fn family(op: &Op) -> String {
        format!("{op:?}")
            .split(|c: char| !c.is_alphanumeric())
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    #[test]
    fn every_seed_is_listed_decodes_to_its_family_and_passes_every_oracle() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("seeds")
            .join("kitty_clipboard_session");
        let mut on_disk: Vec<String> = crate::corpus_files::entries(&dir)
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
            let bytes = crate::corpus_files::read(&dir.join(name));
            let (logs, ops) = decode_input(&bytes);
            assert_eq!(logs, LogCapture::Captured, "{name} checks the logs");
            assert!(!ops.is_empty(), "{name} decodes to no operation");
            assert!(ops.len() < MAX_OPS, "{name} is cut at the cap");
            assert!(
                ops.iter().any(|op| family(op) == *wanted),
                "{name} has no {wanted} operation: {:?}",
                ops.iter().map(family).collect::<Vec<_>>()
            );
            let session = Session::run_input(&bytes);
            assert_eq!(session.verify(), Ok(()), "seed {name}");
        }
    }

    #[test]
    fn a_run_of_bells_is_one_window_command_per_byte_and_within_the_bound() {
        let session = run(&[Op::Raw(vec![7; 16])]);
        assert_eq!(session.verify(), Ok(()));
    }

    #[test]
    fn every_regression_input_passes_every_oracle() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("regressions")
            .join("kitty_clipboard_session");
        let mut seen = 0;
        for entry in crate::corpus_files::entries(&dir) {
            let bytes = crate::corpus_files::read(&entry.path());
            if bytes.is_empty() {
                continue;
            }
            let session = Session::run_input(&bytes);
            assert_eq!(session.verify(), Ok(()), "{:?}", entry.file_name());
            seen += 1;
        }
        assert!(seen >= 2, "{seen} regression inputs");
    }

    /// A read with a long tag and many types, answered by the cleanup at the end
    /// of the run: the reply streams every type back, each under the tag, so
    /// the bound on what is written must count what the cleanup supplied.
    #[test]
    fn a_read_answered_during_cleanup_stays_within_the_written_bound() {
        let types: Vec<MimeSpec> = (0..64)
            .map(|tail| MimeSpec {
                shape: MimeShape::Marked,
                tail,
            })
            .collect();
        let mut spec = read_spec(types);
        spec.tag = TagSpec {
            shape: TagShape::Long,
            pad: 0,
        };
        let session = run(&[Op::Read(spec)]);
        assert_eq!(session.verify(), Ok(()));
        assert!(
            session.ledger().supplied_bytes > 0,
            "the cleanup answers supplied data, and says so"
        );
    }
}
