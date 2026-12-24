// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Whole sessions of kitty host-media commands against a fake GUI.
//!
//! The legacy input of [`super::run_input`] runs each command under the
//! `allow` policy and drops every window command. This one runs under any
//! policy, including `ask`, and a fake GUI that answers each consent request
//! the way the fuzz input says: allow once, allow for the pane, deny, "not
//! asked", late (after more output), for a request that is not waiting, never
//! (it lapses), or by a policy change or the program ending.
//!
//! # Input layout
//!
//! Byte 0 has its top bit set (a clear top bit is the legacy input). Byte 1
//! picks the policy (see [`policy_of`]). Byte 2 is the operation count
//! (`1 + byte % MAX_OPS`). Each operation then takes `1 + COMMAND_BYTES` bytes, read as
//! zero past the end: a tag byte and fourteen argument bytes, which a
//! transmission reads as a [`Command`]. Whatever follows is the content of
//! every fixture file and object.
//!
//! Time is never read: a lapse moves the clock the handler is asked about
//! (`expire_image_consent_at`), and the oracles look at state, not at timing.

use super::consent_ledger::{
    Allowed, Asker, DeadlineState, Entry, Failure, Ledger, Licence, MediaOffer, Reads, Refusals,
    Sent,
};
use super::{COMMAND_BYTES, Command, Fixture, MAX_FIXTURE_BYTES, Medium, Reader, Slot};
use freminal_common::base64;
use freminal_common::buffer_states::consent::{
    ConsentAnswer, ConsentDecision, ConsentId, ConsentNotAsked, ConsentProtocol, ImageFileMedium,
};
use freminal_common::buffer_states::window_manipulation::WindowManipulation;
use freminal_common::host_capabilities::{HostCapabilities, KittyFileTransmission};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::terminal_handler::{InputHold, PacedProgress, PumpTrigger};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

/// How many operation tags there are. Tag values 0 to 9 are the original
/// alphabet and keep their meaning, but a raw tag byte of 10 or more now decodes
/// differently than it did when the tag was the byte modulo ten, so a persistent
/// corpus is reinterpreted; that costs nothing, since a corpus entry only has to
/// be a valid input.
const OP_TAGS: u8 = 14;

/// Most operations one input may carry.
pub const MAX_OPS: usize = 24;

/// Pumps one operation runs at most, the way the PTY consumer pumps after each
/// event until nothing is left.
const PUMPS_PER_OP: usize = 16;

/// How far past "now" a lapse that must expire moves the clock; longer than the
/// request's wait.
const LONG_LAPSE: Duration = Duration::from_secs(31);

/// How far past "now" a lapse that must not expire moves the clock.
const SHORT_LAPSE: Duration = Duration::from_secs(1);

/// The action key of a command that names a host medium.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    /// `a=T`: transmit and display.
    Display,
    /// `a=t`: transmit.
    Store,
    /// `a=q`: query.
    Query,
    /// `a=f`: an animation frame.
    Frame,
}

impl Action {
    const fn key(self) -> char {
        match self {
            Self::Display => 'T',
            Self::Store => 't',
            Self::Query => 'q',
            Self::Frame => 'f',
        }
    }

    const fn sent(self) -> Sent {
        match self {
            Self::Display | Self::Store | Self::Frame => Sent::Transmission,
            Self::Query => Sent::Query,
        }
    }
}

/// What the fake GUI answers a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// "Allow", this request only.
    Allow,
    /// "Allow for this pane".
    AllowPane,
    /// "Deny".
    Deny,
    /// The report budget was full, so nobody was asked.
    NotAskedReports,
    /// The prompt queue was full, so nobody was asked.
    NotAskedQueue,
}

impl Outcome {
    const fn of(byte: u8) -> Self {
        match byte % 5 {
            0 => Self::Allow,
            1 => Self::AllowPane,
            2 => Self::Deny,
            3 => Self::NotAskedReports,
            _ => Self::NotAskedQueue,
        }
    }

    const fn answer(self) -> ConsentAnswer {
        match self {
            Self::Allow => ConsentAnswer::Decided(ConsentDecision::Allowed),
            Self::AllowPane => ConsentAnswer::Decided(ConsentDecision::AllowedForSession),
            Self::Deny => ConsentAnswer::Decided(ConsentDecision::Denied),
            Self::NotAskedReports => ConsentAnswer::NotAsked(ConsentNotAsked::ReportBudgetFull),
            Self::NotAskedQueue => ConsentAnswer::NotAsked(ConsentNotAsked::PromptQueueFull),
        }
    }
}

/// Output the program writes that is not a host-media command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Raw {
    /// A letter.
    Text,
    /// A device-attributes query, which has a reply.
    Attributes,
    /// A cursor move.
    CursorMove,
}

impl Raw {
    const fn bytes(self) -> &'static [u8] {
        match self {
            Self::Text => b"Z",
            Self::Attributes => b"\x1b[c",
            Self::CursorMove => b"\x1b[5;7H",
        }
    }
}

/// How far the clock a lapse is judged at moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lapse {
    /// Past the wait: a waiting request is refused.
    Long,
    /// Short of it.
    Short,
}

/// A reset the program sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reset {
    /// RIS.
    Hard,
    /// DECSTR.
    Soft,
}

impl Reset {
    const fn bytes(self) -> &'static [u8] {
        match self {
            Self::Hard => b"\x1bc",
            Self::Soft => b"\x1b[!p",
        }
    }
}

/// One step of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    /// A command that names a host medium.
    Send {
        command: Command,
        action: Action,
        quiet: u8,
    },
    /// Output that is not a host-media command.
    Write(Raw),
    /// The user answers the request that waits (a stale one when none does).
    Answer(Outcome),
    /// The user answers a request that is not waiting.
    Stale(Outcome),
    /// The clock a waiting request is judged at moves.
    Lapse(Lapse),
    /// The host's policy changes.
    Policy(KittyFileTransmission),
    /// The program resets the terminal.
    Reset(Reset),
    /// The program ends.
    Exit,
    /// A transmission whose payload arrives in chunks (`m=1` ... `m=0`).
    Chunked {
        command: Command,
        action: Action,
        quiet: u8,
        parts: u8,
    },
    /// A direct image, then an animation frame (`a=f`) of it that names a
    /// host medium.
    Frame { command: Command, quiet: u8 },
    /// Two transmissions inside one tmux passthrough wrapper.
    Tmux {
        first: Command,
        second: Command,
        quiet: u8,
    },
    /// A feature query (`a=q` with `e=`) that mentions a host medium.
    Feature { medium: Medium, quiet: u8 },
}

/// The policy a byte picks: `ask` for half the values, since only it reaches
/// the consent path, and the other two policies for the rest.
const fn policy_of(byte: u8) -> KittyFileTransmission {
    match byte % 4 {
        0 | 1 => KittyFileTransmission::Ask,
        2 => KittyFileTransmission::Refused,
        _ => KittyFileTransmission::Allowed,
    }
}

/// The policy an operation's byte switches to.
const fn switch_of(byte: u8) -> KittyFileTransmission {
    match byte % 3 {
        0 => KittyFileTransmission::Ask,
        1 => KittyFileTransmission::Refused,
        _ => KittyFileTransmission::Allowed,
    }
}

impl Op {
    fn read(reader: &mut Reader<'_>) -> Self {
        let [tag] = reader.take::<1>();
        let arguments = reader.take::<COMMAND_BYTES>();
        let [first, ..] = arguments;
        let mut again = Reader::new(&arguments);
        let command = Command::read(&mut again);
        let quiet = command.suffix % 3;
        match tag % OP_TAGS {
            0 => Self::Send {
                command,
                action: Action::Display,
                quiet,
            },
            1 => Self::Send {
                command,
                action: Action::Store,
                quiet,
            },
            2 => Self::Send {
                command,
                action: Action::Query,
                quiet,
            },
            3 => Self::Write(match first % 3 {
                0 => Raw::Text,
                1 => Raw::Attributes,
                _ => Raw::CursorMove,
            }),
            4 => Self::Answer(Outcome::of(first)),
            5 => Self::Stale(Outcome::of(first)),
            6 => Self::Lapse(if first % 2 == 0 {
                Lapse::Long
            } else {
                Lapse::Short
            }),
            7 => Self::Policy(switch_of(first)),
            8 => Self::Reset(if first % 2 == 0 {
                Reset::Hard
            } else {
                Reset::Soft
            }),
            9 => Self::Exit,
            10 => Self::Chunked {
                command,
                action: if first % 2 == 0 {
                    Action::Display
                } else {
                    Action::Store
                },
                quiet,
                parts: 2 + command.suffix % 2,
            },
            11 => Self::Frame { command, quiet },
            12 => Self::Tmux {
                first: command,
                second: Command {
                    medium: match command.medium {
                        Medium::File => Medium::TempFile,
                        Medium::TempFile => Medium::SharedMemory,
                        Medium::SharedMemory => Medium::File,
                    },
                    slot: match command.slot {
                        Slot::Existing => Slot::Marked,
                        Slot::Marked => Slot::Existing,
                        other => other,
                    },
                    ..command
                },
                quiet,
            },
            _ => Self::Feature {
                medium: command.medium,
                quiet,
            },
        }
    }
}

/// The control keys of a command that names a host medium.
fn keys(command: &Command, action: Action, id: u32, quiet: u8) -> String {
    let mut out = String::new();
    // Writing to a `String` cannot fail.
    let _ = write!(
        out,
        "a={},f={},s={},v={},t={},S={},O={},i={id},q={quiet}",
        action.key(),
        command.format.key(),
        command.width,
        command.height,
        command.medium.key(),
        command.size,
        command.offset,
    );
    out
}

/// The base64 payload of a command: the path or object name it names.
fn payload(fixture: &Fixture, command: &Command) -> String {
    base64::encode(&fixture.payload(command.medium, command.slot, command.suffix))
}

/// The escape sequence of a command that names a host medium.
fn sequence(fixture: &Fixture, command: &Command, action: Action, id: u32, quiet: u8) -> Vec<u8> {
    format!(
        "\x1b_G{};{}\x1b\\",
        keys(command, action, id, quiet),
        payload(fixture, command)
    )
    .into_bytes()
}

/// The same command with its payload split into `parts` chunks: the first
/// carries the keys and `m=1`, the rest only `m`.
fn chunked_sequence(
    fixture: &Fixture,
    command: &Command,
    action: Action,
    id: u32,
    quiet: u8,
    parts: u8,
) -> Vec<u8> {
    let data = payload(fixture, command);
    // A chunk is a whole number of base64 quanta, so every cut is a multiple
    // of four.
    let step = (data.len() / usize::from(parts.max(1))) / 4 * 4;
    let mut out = String::new();
    let mut rest = data.as_str();
    let mut first = true;
    for _ in 1..parts {
        let (head, tail) = rest.split_at(step.min(rest.len()));
        if first {
            let _ = write!(
                out,
                "\x1b_G{},m=1;{head}\x1b\\",
                keys(command, action, id, quiet)
            );
            first = false;
        } else {
            let _ = write!(out, "\x1b_Gm=1;{head}\x1b\\");
        }
        rest = tail;
    }
    if first {
        let _ = write!(
            out,
            "\x1b_G{},m=0;{rest}\x1b\\",
            keys(command, action, id, quiet)
        );
    } else {
        let _ = write!(out, "\x1b_Gm=0;{rest}\x1b\\");
    }
    out.into_bytes()
}

/// A direct image that frames can be added to, then a frame that names a host
/// medium.
fn frame_sequence(fixture: &Fixture, command: &Command, id: u32, quiet: u8) -> Vec<u8> {
    let base = base64::encode(&[1, 2, 3]);
    format!(
        "\x1b_Ga=t,t=d,f=24,s=1,v=1,i={id},q=2;{base}\x1b\\\x1b_G{};{}\x1b\\",
        keys(command, Action::Frame, id, quiet),
        payload(fixture, command)
    )
    .into_bytes()
}

/// `inner` as tmux wraps it: `ESC P tmux; <ESC-doubled inner> ESC \`.
fn tmux_wrap(inner: &[u8]) -> Vec<u8> {
    let mut out = b"\x1bPtmux;".to_vec();
    for &byte in inner {
        if byte == 0x1b {
            out.push(0x1b);
        }
        out.push(byte);
    }
    out.extend_from_slice(b"\x1b\\");
    out
}

/// What the harness believes the pane's consent state is: enough to tell
/// whether an operation could lawfully read.
#[derive(Debug, Clone, Copy)]
struct Model {
    policy: KittyFileTransmission,
    grant: PaneGrant,
    denial: PaneDenial,
}

/// Whether the user denied host media for the whole pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaneDenial {
    /// "Deny" was answered and still stands: it survives a reset and a
    /// policy set to its current value.
    Denied,
    /// It was not, or the policy changed since.
    NotDenied,
}

/// Whether the user allowed host media for the whole pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaneGrant {
    /// "Allow for this pane" was answered and still stands.
    Granted,
    /// It was not, or the policy changed since.
    NotGranted,
}

impl Model {
    /// Whether the pane refuses a command that names a host medium without
    /// asking, and tells the user.
    fn refuses_commands(self) -> bool {
        match self.policy {
            KittyFileTransmission::Refused => true,
            KittyFileTransmission::Ask => self.denial == PaneDenial::Denied,
            KittyFileTransmission::Allowed => false,
        }
    }

    /// Whether a feature query lists the host media now.
    fn offer(self) -> MediaOffer {
        if self.policy == KittyFileTransmission::Allowed
            || (self.policy == KittyFileTransmission::Ask && self.grant == PaneGrant::Granted)
        {
            MediaOffer::Offered
        } else {
            MediaOffer::Withheld
        }
    }
}

/// What a read leaves visible: the fixture entries that can be consumed and
/// the images stored.
#[derive(Debug, PartialEq, Eq)]
struct Footprint {
    marked: bool,
    shm: [bool; 2],
    stored: Vec<u32>,
}

/// A headless emulator, a fake GUI and a private fixture.
struct Session {
    emulator: TerminalEmulator,
    drain: Box<dyn Fn() -> Vec<u8>>,
    fixture: Fixture,
    ledger: Ledger,
    model: Model,
    next_id: u32,
    ids: Vec<u32>,
}

impl Session {
    fn new(fixture: Fixture, policy: KittyFileTransmission) -> Option<Self> {
        let (mut emulator, replies) = TerminalEmulator::new_headless(None);
        let drain = Box::new(move || {
            let mut out = Vec::new();
            for write in replies.try_iter() {
                if let PtyWrite::Write(bytes) = write {
                    out.extend(bytes);
                }
            }
            out
        });
        emulator.set_win_size(80, 24, 8, 16).ok()?;
        let mut session = Self {
            ledger: Ledger::new(needles(&fixture)),
            emulator,
            drain,
            fixture,
            model: Model {
                policy,
                grant: PaneGrant::NotGranted,
                denial: PaneDenial::NotDenied,
            },
            next_id: 1,
            ids: Vec::new(),
        };
        session.set_policy(policy);
        Some(session)
    }

    fn set_policy(&mut self, policy: KittyFileTransmission) {
        self.emulator
            .internal
            .handler
            .set_host_capabilities(HostCapabilities {
                kitty_file_transmission: policy,
                ..HostCapabilities::default()
            });
    }

    fn footprint(&self) -> Footprint {
        let store = self.emulator.internal.handler.buffer().image_store();
        Footprint {
            marked: self.fixture.marked_file().exists(),
            shm: [Slot::Existing, Slot::Marked].map(|slot| {
                self.fixture
                    .shm_object(slot)
                    .is_some_and(std::path::Path::exists)
            }),
            stored: self
                .ids
                .iter()
                .copied()
                .filter(|id| store.get(u64::from(*id)).is_some())
                .collect(),
        }
    }

    /// The image ids stored and the fixture entries consumed between `before`
    /// and `after`.
    fn effects(before: &Footprint, after: &Footprint) -> (Vec<u32>, Vec<Entry>) {
        let stored = after
            .stored
            .iter()
            .copied()
            .filter(|id| !before.stored.contains(id))
            .collect();
        let consumed = [
            (before.marked && !after.marked).then_some(Entry::MarkedFile),
            (before.shm[0] && !after.shm[0]).then_some(Entry::FirstObject),
            (before.shm[1] && !after.shm[1]).then_some(Entry::SecondObject),
        ]
        .into_iter()
        .flatten()
        .collect();
        (stored, consumed)
    }

    /// Record that `command`, sent as image `id`, may ask the user.
    fn expect_ask(&mut self, id: u32, command: &Command) {
        let (medium, entry) = match (command.medium, command.slot) {
            (Medium::File, _) => (ImageFileMedium::File, None),
            (Medium::TempFile, Slot::Marked) => {
                (ImageFileMedium::TempFile, Some(Entry::MarkedFile))
            }
            (Medium::TempFile, _) => (ImageFileMedium::TempFile, None),
            (Medium::SharedMemory, Slot::Existing) => {
                (ImageFileMedium::SharedMemory, Some(Entry::FirstObject))
            }
            (Medium::SharedMemory, Slot::Marked) => {
                (ImageFileMedium::SharedMemory, Some(Entry::SecondObject))
            }
            (Medium::SharedMemory, _) => (ImageFileMedium::SharedMemory, None),
        };
        let shown = self
            .fixture
            .payload(command.medium, command.slot, command.suffix);
        self.ledger.expect_ask(Asker {
            command: Allowed { image: id, entry },
            protocol: ConsentProtocol::image_file(medium, &String::from_utf8_lossy(&shown)),
        });
    }

    fn reads(before: &Footprint, after: &Footprint) -> Reads {
        let consumed = usize::from(before.marked && !after.marked)
            + before
                .shm
                .iter()
                .zip(&after.shm)
                .filter(|(was, is)| **was && !**is)
                .count();
        let stored = after
            .stored
            .iter()
            .filter(|id| !before.stored.contains(id))
            .count();
        match (consumed, stored) {
            (0, 0) => Reads::None,
            (0 | 1, 0 | 1) => Reads::One,
            _ => Reads::Many,
        }
    }

    /// The pump the PTY consumer runs after an event.
    fn pump(&mut self) {
        for _ in 0..PUMPS_PER_OP {
            if self.emulator.pump_paced_replies(PumpTrigger::Activity) == PacedProgress::Idle {
                break;
            }
        }
    }

    fn take_commands(&mut self) -> Vec<WindowManipulation> {
        let mut commands = std::mem::take(&mut self.emulator.internal.window_commands);
        commands.extend(self.emulator.internal.handler.take_window_commands());
        commands
    }

    fn take_replies(&self) -> Vec<u8> {
        (self.drain)()
    }

    /// Whether `op` is, or may be, licensed to read, given what the pane has
    /// been granted.
    fn licence_for(&self, op: &Op) -> Licence {
        // The pane's grant, or a policy that allows, covers every command the
        // step releases.
        if self.model.policy == KittyFileTransmission::Allowed
            || self.model.grant == PaneGrant::Granted
        {
            return Licence::Open;
        }
        let waiting = self.ledger.is_waiting();
        match op {
            Op::Policy(KittyFileTransmission::Allowed) => Licence::Open,
            Op::Answer(Outcome::AllowPane) if waiting => Licence::Open,
            // One allow covers the request it answers and nothing released
            // behind it.
            Op::Answer(Outcome::Allow) if waiting => Licence::Once(self.ledger.once_for_waiting()),
            _ => Licence::Closed,
        }
    }

    /// What `op` can refuse with a notice, from the pane's state now.
    ///
    /// A waiting request is refused by a denial, by a lapse past the wait, and
    /// by a policy that refuses; an allow, a request nobody was asked about, a
    /// short lapse and the program ending raise no notice. Commands sent to a
    /// pane that refuses them (the policy, or a denial that still stands) are
    /// refused with one, but only when no request waits: otherwise they are
    /// held.
    fn refusals_for(&self, op: &Op) -> Refusals {
        let waiting = self.ledger.is_waiting();
        match op {
            Op::Answer(Outcome::Deny) | Op::Lapse(Lapse::Long) if waiting => {
                Refusals::WaitingRequest
            }
            Op::Policy(KittyFileTransmission::Refused)
                if waiting && self.model.policy != KittyFileTransmission::Refused =>
            {
                Refusals::WaitingRequest
            }
            Op::Send { .. } | Op::Chunked { .. } | Op::Frame { .. } | Op::Tmux { .. }
                if !waiting && self.model.refuses_commands() =>
            {
                Refusals::SentCommands
            }
            _ => Refusals::None,
        }
    }

    /// Run one operation and judge what followed.
    fn step(&mut self, op: Op) -> Result<(), Failure> {
        let licence = self.licence_for(&op);
        let before = self.footprint();
        let opens_before = self.emulator.internal.handler.host_media_opens_attempted();
        let waiting_before = self.ledger.waiting();
        self.ledger.begin_operation(self.refusals_for(&op));
        self.apply(op);
        self.pump();

        let commands = self.take_commands();
        let replies = self.take_replies();
        self.ledger.observe(&commands)?;
        self.ledger.check_replies(&replies, licence)?;
        self.ledger
            .check_feature_replies(&replies, self.model.offer())?;
        let hold = self.emulator.internal.handler.input_hold();
        let deadline = if self.emulator.time_until_image_consent_expires().is_some() {
            DeadlineState::Armed
        } else {
            DeadlineState::Disarmed
        };
        self.ledger.check_hold(hold, deadline)?;
        let after = self.footprint();
        let opens = self
            .emulator
            .internal
            .handler
            .host_media_opens_attempted()
            .saturating_sub(opens_before);
        Ledger::check_opens(licence, opens)?;
        Ledger::check_reads(licence, Self::reads(&before, &after))?;
        let (stored, consumed) = Self::effects(&before, &after);
        self.ledger
            .check_once_effects(licence, &stored, &consumed)?;
        self.ledger.end_operation();
        // The program ending, and a policy that no longer asks, leave nothing
        // waiting. A lapse refuses the request that waited, and the output held
        // behind it may then ask about a later command.
        let must_settle = matches!(
            op,
            Op::Exit | Op::Policy(KittyFileTransmission::Refused | KittyFileTransmission::Allowed)
        );
        if must_settle {
            self.ledger.check_settled()?;
        }
        if op == Op::Lapse(Lapse::Long) {
            self.ledger.check_settled_since(waiting_before)?;
        }
        if matches!(op, Op::Stale(_)) && (!commands.is_empty() || !replies.is_empty()) {
            return Err(Failure::StaleAnswerActed);
        }
        if op == Op::Exit && self.emulator.has_deferred_output() {
            return Err(Failure::DeferredLeft);
        }
        Ok(())
    }

    fn apply(&mut self, op: Op) {
        match op {
            Op::Send {
                command,
                action,
                quiet,
            } => {
                let id = self.next_id;
                self.next_id += 1;
                self.ids.push(id);
                self.ledger.issue(id, quiet, action.sent());
                if action != Action::Query {
                    self.expect_ask(id, &command);
                }
                let bytes = sequence(&self.fixture, &command, action, id, quiet);
                self.emulator.handle_incoming_data(&bytes);
            }
            Op::Chunked {
                command,
                action,
                quiet,
                parts,
            } => {
                let id = self.issue(quiet, action.sent());
                if action != Action::Query {
                    self.expect_ask(id, &command);
                }
                let bytes = chunked_sequence(&self.fixture, &command, action, id, quiet, parts);
                self.emulator.handle_incoming_data(&bytes);
            }
            Op::Frame { command, quiet } => {
                let id = self.next_id;
                self.next_id += 1;
                // The image the frame is added to is direct, so it is not one
                // of the ids whose storing is a read.
                self.ledger.issue(id, quiet, Sent::Transmission);
                self.expect_ask(id, &command);
                let bytes = frame_sequence(&self.fixture, &command, id, quiet);
                self.emulator.handle_incoming_data(&bytes);
            }
            Op::Tmux {
                first,
                second,
                quiet,
            } => {
                let one = self.issue(quiet, Sent::Transmission);
                let two = self.issue(quiet, Sent::Transmission);
                self.expect_ask(one, &first);
                self.expect_ask(two, &second);
                let mut inner = sequence(&self.fixture, &first, Action::Display, one, quiet);
                inner.extend(sequence(
                    &self.fixture,
                    &second,
                    Action::Display,
                    two,
                    quiet,
                ));
                self.emulator.handle_incoming_data(&tmux_wrap(&inner));
            }
            Op::Feature { medium, quiet } => {
                let id = self.next_id;
                self.next_id += 1;
                self.ledger.issue(id, quiet, Sent::FeatureQuery);
                let bytes = format!("\x1b_Ga=q,i={id},e=T,t={},q={quiet};\x1b\\", medium.key());
                self.emulator.handle_incoming_data(bytes.as_bytes());
            }
            Op::Write(raw) => self.emulator.handle_incoming_data(raw.bytes()),
            Op::Reset(reset) => self.emulator.handle_incoming_data(reset.bytes()),
            Op::Answer(outcome) => {
                let Some(id) = self.ledger.waiting() else {
                    self.answer_stale(outcome);
                    return;
                };
                if outcome == Outcome::AllowPane {
                    self.model.grant = PaneGrant::Granted;
                }
                if outcome == Outcome::Deny {
                    self.model.denial = PaneDenial::Denied;
                }
                self.ledger.answered(id);
                let _ = self.emulator.receive_consent_answer(id, outcome.answer());
            }
            Op::Stale(outcome) => self.answer_stale(outcome),
            Op::Lapse(lapse) => {
                let by = match lapse {
                    Lapse::Long => LONG_LAPSE,
                    Lapse::Short => SHORT_LAPSE,
                };
                self.emulator.expire_image_consent_at(Instant::now() + by);
            }
            Op::Policy(policy) => {
                if policy != self.model.policy {
                    self.model.grant = PaneGrant::NotGranted;
                    self.model.denial = PaneDenial::NotDenied;
                }
                self.model.policy = policy;
                self.set_policy(policy);
            }
            Op::Exit => self.emulator.finish_deferred_output(),
        }
    }

    /// Take the next image id for a command that stores an image, and record
    /// it as sent.
    fn issue(&mut self, quiet: u8, sent: Sent) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.ids.push(id);
        self.ledger.issue(id, quiet, sent);
        id
    }

    /// Answer a request that is not waiting: one already settled, or one the
    /// emulator never asked.
    fn answer_stale(&mut self, outcome: Outcome) {
        let id = self
            .ledger
            .settled()
            .unwrap_or_else(|| ConsentId::new(u64::MAX));
        let _ = self.emulator.receive_consent_answer(id, outcome.answer());
    }
}

/// Text no `Debug` string may hold: where the fixture is.
fn needles(fixture: &Fixture) -> Vec<String> {
    vec![
        fixture.root().to_string_lossy().into_owned(),
        fixture.shm_prefix.clone(),
    ]
}

/// Whether `byte0` selects the session layout rather than the legacy one.
#[must_use]
pub const fn selects_session(byte0: u8) -> bool {
    byte0 & 0x80 != 0
}

/// Decode `input` as a session and run it.
///
/// # Errors
///
/// The first oracle that fails.
pub fn run(input: &[u8]) -> Result<(), Failure> {
    let mut reader = Reader::new(input);
    let [_, policy, count] = reader.take::<3>();
    let ops: Vec<Op> = (0..=usize::from(count) % MAX_OPS)
        .map(|_| Op::read(&mut reader))
        .collect();
    let remainder = reader.remainder();
    let contents = remainder.get(..MAX_FIXTURE_BYTES).unwrap_or(remainder);
    let Some(fixture) = Fixture::create(contents) else {
        return Ok(());
    };
    let Some(mut session) = Session::new(fixture, policy_of(policy)) else {
        return Ok(());
    };
    for op in ops {
        session.step(op)?;
    }
    // The program ends: every hold is released and no output is left behind.
    session.step(Op::Exit)?;
    if session.emulator.internal.handler.input_hold() != InputHold::Flowing {
        return Err(Failure::StillWaiting);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus_files;
    use crate::host_media::consent_ledger::OnceFor;
    use crate::host_media::{Medium, PixelFormat};
    use std::path::Path;

    const PIXEL: [u8; 4] = [0xff, 0, 0, 0xff];

    const fn command(medium: Medium, slot: Slot) -> Command {
        Command {
            medium,
            slot,
            format: PixelFormat::Rgba,
            size: 4,
            offset: 0,
            width: 1,
            height: 1,
            suffix: 0,
        }
    }

    const fn send(medium: Medium, slot: Slot) -> Op {
        Op::Send {
            command: command(medium, slot),
            action: Action::Display,
            quiet: 0,
        }
    }

    fn session(policy: KittyFileTransmission) -> Session {
        let fixture = Fixture::create(&PIXEL).expect("fixture directory can be created");
        Session::new(fixture, policy).expect("emulator sets up")
    }

    fn run_ops(session: &mut Session, ops: &[Op]) {
        for op in ops {
            assert_eq!(session.step(*op), Ok(()), "{op:?}");
        }
    }

    #[test]
    fn an_asked_transmission_waits_without_reading_anything() {
        let mut session = session(KittyFileTransmission::Ask);
        run_ops(&mut session, &[send(Medium::TempFile, Slot::Marked)]);

        assert!(session.ledger.is_waiting());
        assert_eq!(
            session.emulator.internal.handler.input_hold(),
            InputHold::Held
        );
        assert!(session.fixture.marked_file().exists());
        assert_eq!(session.footprint().stored, Vec::<u32>::new());
    }

    fn chunked(medium: Medium, slot: Slot) -> Op {
        Op::Chunked {
            command: command(medium, slot),
            action: Action::Display,
            quiet: 0,
            parts: 3,
        }
    }

    #[test]
    fn a_chunked_transmission_asks_at_its_last_chunk_and_reads_only_when_allowed() {
        let mut session = session(KittyFileTransmission::Ask);
        run_ops(&mut session, &[chunked(Medium::TempFile, Slot::Marked)]);
        assert!(session.ledger.is_waiting());
        assert!(session.fixture.marked_file().exists());
        run_ops(&mut session, &[Op::Answer(Outcome::Allow)]);
        assert!(!session.fixture.marked_file().exists());
        assert_eq!(session.footprint().stored, vec![1]);
    }

    #[test]
    fn an_animation_frame_naming_a_host_medium_is_gated() {
        let mut session = session(KittyFileTransmission::Ask);
        run_ops(
            &mut session,
            &[Op::Frame {
                command: command(Medium::TempFile, Slot::Marked),
                quiet: 0,
            }],
        );
        assert!(session.ledger.is_waiting());
        assert!(session.fixture.marked_file().exists());
        run_ops(&mut session, &[Op::Answer(Outcome::Deny)]);
        assert!(session.fixture.marked_file().exists());
    }

    #[test]
    fn two_commands_in_one_tmux_wrapper_are_asked_about_one_at_a_time() {
        let mut session = session(KittyFileTransmission::Ask);
        let tmux = Op::Tmux {
            first: command(Medium::File, Slot::Existing),
            second: command(Medium::TempFile, Slot::Marked),
            quiet: 0,
        };
        run_ops(&mut session, &[tmux, Op::Answer(Outcome::Allow)]);
        assert!(
            session.fixture.marked_file().exists(),
            "the second command did not borrow the first one's allow"
        );
        assert!(session.ledger.is_waiting(), "it asks for itself");
    }

    #[test]
    fn a_feature_query_lists_the_host_media_only_once_they_are_offered() {
        let query = Op::Feature {
            medium: Medium::File,
            quiet: 0,
        };
        let mut session = session(KittyFileTransmission::Ask);
        run_ops(&mut session, &[query]);
        run_ops(
            &mut session,
            &[
                send(Medium::File, Slot::Existing),
                Op::Answer(Outcome::AllowPane),
                query,
            ],
        );
        let mut refused = self::session(KittyFileTransmission::Refused);
        run_ops(&mut refused, &[query]);
        let mut allowed = self::session(KittyFileTransmission::Allowed);
        run_ops(&mut allowed, &[query]);
    }

    #[test]
    fn a_model_that_lets_one_allow_cover_a_second_command_fails() {
        // Two commands share one answer: the licence for the step is `Once`,
        // and a second read in it is a leak.
        assert_eq!(
            Ledger::check_reads(Licence::Once(OnceFor::Unknown), Reads::Many),
            Err(Failure::LicenceLeaked)
        );
        let mut session = session(KittyFileTransmission::Ask);
        run_ops(
            &mut session,
            &[
                send(Medium::File, Slot::Existing),
                send(Medium::File, Slot::Existing),
            ],
        );
        let waiting = session
            .ledger
            .waiting()
            .unwrap_or_else(|| panic!("the first command asked"));
        assert_eq!(
            session.licence_for(&Op::Answer(Outcome::Allow)),
            Licence::Once(OnceFor::Matching(waiting))
        );
        assert_eq!(
            session.licence_for(&Op::Answer(Outcome::AllowPane)),
            Licence::Open
        );
    }

    #[test]
    fn a_grant_for_a_file_that_does_not_decode_counts_an_open_and_passes() {
        // A 1x1 RGBA image needs 4 bytes; reading only 3 (`S=3`) opens the
        // file and then fails to decode, leaving no stored image behind.
        let mut session = session(KittyFileTransmission::Ask);
        let mut undecodable = command(Medium::File, Slot::Existing);
        undecodable.size = 3;
        let ask = Op::Send {
            command: undecodable,
            action: Action::Display,
            quiet: 0,
        };
        run_ops(&mut session, &[ask]);
        let asked = session
            .emulator
            .internal
            .handler
            .host_media_opens_attempted();
        assert_eq!(session.step(Op::Answer(Outcome::Allow)), Ok(()));
        let after = session
            .emulator
            .internal
            .handler
            .host_media_opens_attempted();
        assert_eq!(after - asked, 1, "the granted open is counted");
    }

    #[test]
    fn an_asked_transmission_opens_nothing() {
        let mut session = session(KittyFileTransmission::Ask);
        let before = session
            .emulator
            .internal
            .handler
            .host_media_opens_attempted();
        run_ops(&mut session, &[send(Medium::File, Slot::Existing)]);
        assert_eq!(
            session
                .emulator
                .internal
                .handler
                .host_media_opens_attempted(),
            before
        );
    }

    fn refusals_of(session: &Session, op: Op) -> Refusals {
        session.refusals_for(&op)
    }

    /// A session under `ask` with a request waiting.
    fn waiting_session() -> Session {
        let mut session = session(KittyFileTransmission::Ask);
        run_ops(&mut session, &[send(Medium::File, Slot::Existing)]);
        assert!(session.ledger.is_waiting());
        session
    }

    #[test]
    fn only_a_denial_a_long_lapse_or_a_refusing_policy_refuse_the_waiting_request() {
        let session = waiting_session();
        for op in [
            Op::Answer(Outcome::Deny),
            Op::Lapse(Lapse::Long),
            Op::Policy(KittyFileTransmission::Refused),
        ] {
            assert_eq!(
                refusals_of(&session, op),
                Refusals::WaitingRequest,
                "{op:?}"
            );
        }
        for op in [
            Op::Answer(Outcome::Allow),
            Op::Answer(Outcome::AllowPane),
            Op::Answer(Outcome::NotAskedReports),
            Op::Answer(Outcome::NotAskedQueue),
            Op::Lapse(Lapse::Short),
            Op::Policy(KittyFileTransmission::Allowed),
            Op::Policy(KittyFileTransmission::Ask),
            Op::Exit,
            send(Medium::File, Slot::Existing),
        ] {
            assert_eq!(refusals_of(&session, op), Refusals::None, "{op:?}");
        }
    }

    #[test]
    fn nothing_waiting_means_no_operation_refuses_a_request() {
        let session = session(KittyFileTransmission::Ask);
        for op in [
            Op::Answer(Outcome::Deny),
            Op::Lapse(Lapse::Long),
            Op::Policy(KittyFileTransmission::Refused),
        ] {
            assert_eq!(refusals_of(&session, op), Refusals::None, "{op:?}");
        }
    }

    #[test]
    fn commands_sent_to_a_pane_that_refuses_them_can_raise_the_notice() {
        let refused = session(KittyFileTransmission::Refused);
        assert_eq!(
            refusals_of(&refused, send(Medium::File, Slot::Existing)),
            Refusals::SentCommands
        );
        let allowed = session(KittyFileTransmission::Allowed);
        assert_eq!(
            refusals_of(&allowed, send(Medium::File, Slot::Existing)),
            Refusals::None
        );
        // `ask` with nobody denied: the command asks.
        let asking = session(KittyFileTransmission::Ask);
        assert_eq!(
            refusals_of(&asking, send(Medium::File, Slot::Existing)),
            Refusals::None
        );
    }

    #[test]
    fn a_pane_granted_for_the_session_refuses_nothing() {
        let mut session = waiting_session();
        run_ops(&mut session, &[Op::Answer(Outcome::AllowPane)]);
        assert_eq!(
            refusals_of(&session, send(Medium::File, Slot::Existing)),
            Refusals::None
        );
    }

    #[test]
    fn a_denial_stands_until_the_policy_changes() {
        let mut session = waiting_session();
        run_ops(&mut session, &[Op::Answer(Outcome::Deny)]);
        let again = send(Medium::File, Slot::Existing);
        assert_eq!(refusals_of(&session, again), Refusals::SentCommands);
        // A policy set to its current value, and a reset, change nothing.
        run_ops(&mut session, &[Op::Policy(KittyFileTransmission::Ask)]);
        assert_eq!(refusals_of(&session, again), Refusals::SentCommands);
        run_ops(&mut session, &[Op::Reset(Reset::Soft)]);
        assert_eq!(refusals_of(&session, again), Refusals::SentCommands);
        // A different policy clears it, and going back to `ask` asks again.
        run_ops(
            &mut session,
            &[
                Op::Policy(KittyFileTransmission::Allowed),
                Op::Policy(KittyFileTransmission::Ask),
            ],
        );
        assert_eq!(refusals_of(&session, again), Refusals::None);
    }

    #[test]
    fn the_emulators_notices_are_all_ones_the_oracle_accepts() {
        // A denial, then commands the denied pane refuses, then a policy that
        // refuses: the one notice comes with the denial and the oracle accepts
        // the operations that follow.
        let mut session = waiting_session();
        run_ops(
            &mut session,
            &[
                Op::Answer(Outcome::Deny),
                send(Medium::File, Slot::Existing),
                Op::Policy(KittyFileTransmission::Refused),
                send(Medium::TempFile, Slot::Existing),
            ],
        );
        // A refusing policy refuses the first command with the notice.
        let mut refusing = session_with_policy_refused();
        run_ops(&mut refusing, &[send(Medium::File, Slot::Existing)]);
        // A long lapse refuses the waiting request with it.
        let mut lapsing = waiting_session();
        run_ops(
            &mut lapsing,
            &[Op::Lapse(Lapse::Short), Op::Lapse(Lapse::Long)],
        );
    }

    fn session_with_policy_refused() -> Session {
        session(KittyFileTransmission::Refused)
    }

    #[test]
    fn an_allow_reads_and_a_deny_does_not() {
        let mut allowed = session(KittyFileTransmission::Ask);
        run_ops(
            &mut allowed,
            &[
                send(Medium::TempFile, Slot::Marked),
                Op::Answer(Outcome::Allow),
            ],
        );
        assert!(!allowed.fixture.marked_file().exists());
        assert_eq!(allowed.footprint().stored, vec![1]);

        let mut denied = session(KittyFileTransmission::Ask);
        run_ops(
            &mut denied,
            &[
                send(Medium::TempFile, Slot::Marked),
                Op::Answer(Outcome::Deny),
                send(Medium::TempFile, Slot::Marked),
            ],
        );
        assert!(denied.fixture.marked_file().exists());
        assert_eq!(denied.footprint().stored, Vec::<u32>::new());
        assert!(!denied.ledger.is_waiting(), "a deny is sticky: no prompt");
    }

    #[test]
    fn a_pane_grant_reads_without_asking_until_the_policy_changes() {
        let mut session = session(KittyFileTransmission::Ask);
        run_ops(
            &mut session,
            &[
                send(Medium::File, Slot::Existing),
                Op::Answer(Outcome::AllowPane),
                send(Medium::File, Slot::Existing),
            ],
        );
        assert!(!session.ledger.is_waiting());
        assert_eq!(session.footprint().stored, vec![1, 2]);

        run_ops(
            &mut session,
            &[
                Op::Policy(KittyFileTransmission::Refused),
                Op::Policy(KittyFileTransmission::Ask),
                send(Medium::File, Slot::Existing),
            ],
        );
        assert!(
            session.ledger.is_waiting(),
            "the grant went with the policy"
        );
    }

    #[test]
    fn a_lapse_exit_and_policy_change_each_settle_the_waiting_request() {
        for ending in [
            Op::Exit,
            Op::Policy(KittyFileTransmission::Refused),
            Op::Policy(KittyFileTransmission::Allowed),
        ] {
            let mut session = session(KittyFileTransmission::Ask);
            run_ops(
                &mut session,
                &[
                    send(Medium::File, Slot::Existing),
                    Op::Write(Raw::Attributes),
                    ending,
                ],
            );
            assert!(!session.ledger.is_waiting(), "{ending:?}");
            assert_eq!(
                session.emulator.internal.handler.input_hold(),
                InputHold::Flowing,
                "{ending:?}"
            );
        }
    }

    #[test]
    fn a_lapse_refuses_the_waiting_request_and_the_output_behind_it_may_ask_again() {
        let mut session = session(KittyFileTransmission::Ask);
        run_ops(
            &mut session,
            &[
                send(Medium::File, Slot::Existing),
                send(Medium::File, Slot::Existing),
                Op::Lapse(Lapse::Long),
            ],
        );
        assert!(session.ledger.is_waiting(), "the second command asked");
        assert_eq!(session.footprint().stored, Vec::<u32>::new());
        run_ops(&mut session, &[Op::Lapse(Lapse::Long)]);
        assert!(!session.ledger.is_waiting());
    }

    #[test]
    fn answers_to_requests_that_are_not_waiting_do_nothing() {
        let mut session = session(KittyFileTransmission::Ask);
        run_ops(
            &mut session,
            &[
                Op::Stale(Outcome::Allow),
                send(Medium::File, Slot::Existing),
                Op::Stale(Outcome::AllowPane),
                Op::Answer(Outcome::Deny),
                Op::Stale(Outcome::Allow),
            ],
        );
        assert_eq!(session.footprint().stored, Vec::<u32>::new());
    }

    #[test]
    fn the_read_oracle_sees_a_consumed_entry_or_a_stored_image() {
        let footprint = |marked, shm, stored: &[u32]| Footprint {
            marked,
            shm,
            stored: stored.to_vec(),
        };
        let before = footprint(true, [true, true], &[1]);
        assert_eq!(
            Session::reads(&before, &footprint(true, [true, true], &[1])),
            Reads::None
        );
        assert_eq!(
            Session::reads(&before, &footprint(false, [true, true], &[1])),
            Reads::One
        );
        assert_eq!(
            Session::reads(&before, &footprint(false, [false, true], &[1])),
            Reads::Many
        );
        assert_eq!(
            Session::reads(&before, &footprint(true, [true, true], &[1, 2, 3])),
            Reads::Many
        );
        assert_eq!(
            Session::reads(&before, &footprint(true, [true, false], &[1])),
            Reads::One
        );
        assert_eq!(
            Session::reads(&before, &footprint(true, [true, true], &[1, 2])),
            Reads::One
        );
        assert_eq!(
            Session::reads(&before, &footprint(true, [true, true], &[])),
            Reads::None,
            "a reset that clears the store is not a read"
        );
    }

    #[test]
    fn a_model_that_forgets_a_grant_makes_the_oracle_fire() {
        // The emulator reads under the grant; a model that never recorded it
        // calls the operation unlicensed, and the read oracle fails.
        let mut session = session(KittyFileTransmission::Ask);
        run_ops(
            &mut session,
            &[
                send(Medium::File, Slot::Existing),
                Op::Answer(Outcome::AllowPane),
            ],
        );
        session.model.grant = PaneGrant::NotGranted;
        assert!(session.step(send(Medium::File, Slot::Existing)).is_err());
    }

    #[test]
    fn short_and_saturated_session_inputs_run_clean() {
        assert_eq!(run(&[0x80]), Ok(()));
        assert_eq!(run(&[0xff; 3]), Ok(()));
        assert_eq!(run(&[0xff; 4096]), Ok(()));
        let mut zeros = vec![0u8; 3 + (1 + COMMAND_BYTES) * (MAX_OPS + 1)];
        zeros[0] = 0x80;
        assert_eq!(run(&zeros), Ok(()));
    }

    #[test]
    fn every_committed_session_seed_runs_clean() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds/terminal_state_host_media");
        let mut sessions = 0;
        for entry in corpus_files::entries(&dir) {
            let bytes = corpus_files::read(&entry.path());
            if bytes.first().is_some_and(|byte| selects_session(*byte)) {
                sessions += 1;
                assert_eq!(run(&bytes), Ok(()), "{}", entry.path().display());
            }
        }
        assert!(sessions >= 11, "only {sessions} session seeds");
    }
}
