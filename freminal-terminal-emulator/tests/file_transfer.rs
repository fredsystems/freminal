// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! End-to-end tests for the kitty file-transfer protocol (OSC 5113): the
//! session lifecycle, consent, cancel and the `q` levels.
//!
//! Every test feeds real `OSC 5113` bytes through
//! `TerminalState::handle_incoming_data`, watches the consent requests the
//! handler queues for the GUI, answers them through `deliver_consent`, pumps
//! the paced reply streams the way the PTY consumer does, and reads the exact
//! bytes the writer thread would receive. Parsing of the wire format is
//! covered where the parser lives.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use crossbeam_channel::{Receiver, bounded};
use freminal_common::{
    base64,
    buffer_states::{
        consent::{
            ConsentAnswer, ConsentDecision, ConsentId, ConsentNotAsked, ConsentProtocol,
            RequestedKind, SessionChoice, TransferDirection,
        },
        window_manipulation::WindowManipulation,
    },
    config::FileTransferPassword,
    host_capabilities::{FileTransferPolicy, HostCapabilities},
    pty_write::PtyWrite,
};
use freminal_terminal_emulator::{
    interface::REPLY_QUEUE_CAPACITY,
    log_capture,
    state::internal::TerminalState,
    terminal_handler::{
        ConsentReceipt, MAX_FT_RECEIVE_SPECS, MAX_FT_SESSIONS_PER_DIRECTION, MAX_PENDING_CONSENTS,
        PacedProgress, ProtocolOwner, PumpTrigger, RequestKey,
    },
};
use sha2::{Digest, Sha256};

const RIS: &[u8] = b"\x1bc";
const DECSTR: &[u8] = b"\x1b[!p";
const DA1: &[u8] = b"\x1b[c";
/// `ESC SP G`: answer with 8-bit C1 controls.
const S8C1T_ON: &[u8] = b"\x1b G";

const REFUSED: &str = "EPERM:User refused the transfer";
const DISABLED: &str = "EPERM:File transfer is disabled";
const NOT_ASKED: &str = "EBUSY:Too many pending requests";
const VIOLATION: &str = "EINVAL:Command before OK";
const NO_FILES: &str = "ENOENT:No files found";
const NOT_FOUND: &str = "ENOENT:Does not exist";
const TOO_MANY_SPECS: &str = "EINVAL:Too many file specs";

/// A state wired to a bounded reply channel, with a byte counter standing in
/// for the writer thread.
struct Rig {
    state: TerminalState,
    rx: Receiver<PtyWrite>,
    queued: Arc<AtomicUsize>,
    /// Keeps the directory standing in for the user's home directory alive,
    /// so no test writes to the real one.
    _dir: tempfile::TempDir,
    /// That directory with every link in its own path resolved (on macOS the
    /// temporary directory is under the link `/var`), so the paths a request
    /// names are not also marked as reached through a link.
    home: PathBuf,
}

impl Rig {
    fn with(policy: FileTransferPolicy, capacity: usize) -> Self {
        let (tx, rx) = bounded(capacity);
        let queued = Arc::new(AtomicUsize::new(0));
        let mut state = TerminalState::new(tx, None);
        state.handler.set_reply_budget(Arc::clone(&queued));
        state.handler.set_host_capabilities(HostCapabilities {
            file_transfer: policy,
            ..HostCapabilities::default()
        });
        let home = freminal_common::test_temp::tempdir()
            .unwrap_or_else(|error| panic!("temporary home: {error}"));
        let real_home = std::fs::canonicalize(home.path())
            .unwrap_or_else(|error| panic!("canonical home: {error}"));
        state.handler.set_file_transfer_home(&real_home);
        Self {
            state,
            rx,
            queued,
            _dir: home,
            home: real_home,
        }
    }

    /// The directory standing in for home.
    fn home(&self) -> &Path {
        &self.home
    }

    /// A send session `id` at quiet level `q`, accepted by the user, with its
    /// `OK` already read.
    fn accepted(id: &str, q: u8) -> Self {
        let mut rig = Self::asking();
        rig.accept(id, q);
        rig
    }

    /// Start send session `id` at quiet level `q`, let the user agree, and
    /// read the `OK`.
    fn accept(&mut self, id: &str, q: u8) {
        self.feed(&send(id, q));
        let ids = self.requested_ids();
        self.answer(ids[0], ConsentDecision::Allowed);
        let _ = self.replies();
    }

    /// File transfer on, with the real queue capacity.
    fn asking() -> Self {
        Self::with(FileTransferPolicy::Ask, REPLY_QUEUE_CAPACITY)
    }

    /// File transfer on, with `password` configured as the bypass password.
    fn asking_with_password(password: &str) -> Self {
        let mut rig = Self::asking();
        rig.state
            .handler
            .set_file_transfer_password(FileTransferPassword::new(password.to_owned()));
        rig
    }

    /// The host's file-transfer policy changes to `policy`.
    fn set_policy(&mut self, policy: FileTransferPolicy) {
        self.state.handler.set_host_capabilities(HostCapabilities {
            file_transfer: policy,
            ..HostCapabilities::default()
        });
    }

    fn feed_bytes(&mut self, bytes: &[u8]) {
        self.state.handle_incoming_data(bytes);
    }

    /// Feed one OSC 5113 command: `body` is the `key=value;...` text.
    fn feed(&mut self, body: &str) {
        self.feed_bytes(format!("\x1b]5113;{body}\x1b\\").as_bytes());
    }

    /// The window commands queued for the GUI since the last call.
    fn window_commands(&mut self) -> Vec<WindowManipulation> {
        std::mem::take(&mut self.state.window_commands)
    }

    /// The consent ids requested since the last call, oldest first.
    fn requested_ids(&mut self) -> Vec<ConsentId> {
        self.window_commands()
            .into_iter()
            .filter_map(|command| match command {
                WindowManipulation::RequestConsent { id, .. } => Some(id),
                _ => None,
            })
            .collect()
    }

    /// The user answers request `id`; the receipt is for tests that look at it.
    fn answer_receipt(&mut self, id: ConsentId, decision: ConsentDecision) -> ConsentReceipt {
        self.state
            .handler
            .deliver_consent(id, ConsentAnswer::Decided(decision))
    }

    fn answer(&mut self, id: ConsentId, decision: ConsentDecision) {
        let _ = self.answer_receipt(id, decision);
    }

    /// One pump, then what the handler queued for the GUI is handed on, as the
    /// pane's pump does.
    fn pump_once(&mut self) -> PacedProgress {
        let progress = self.state.pump_paced_replies(PumpTrigger::Activity);
        let queued = self.state.handler.take_window_commands();
        self.state.window_commands.extend(queued);
        progress
    }

    /// Pump until a window command is queued, and say how many pumps it took.
    fn pump_until_asked(&mut self) -> usize {
        let mut pumps = 0;
        while self.state.window_commands.is_empty() && pumps < 500 {
            self.pump_once();
            pumps += 1;
        }
        pumps
    }

    /// Everything on the reply channel, releasing its bytes the way the
    /// writer thread does.
    fn drain(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Ok(PtyWrite::Write(bytes)) = self.rx.try_recv() {
            self.queued.fetch_sub(bytes.len(), Ordering::Relaxed);
            out.push(bytes);
        }
        out
    }

    /// Pump until the writer has everything there is to send, and return it.
    fn replies(&mut self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        loop {
            for _ in 0..64 {
                if !matches!(self.pump_once(), PacedProgress::Yielded) {
                    break;
                }
            }
            let got = self.drain();
            if got.is_empty() {
                return out;
            }
            out.extend(got);
        }
    }

    /// The bytes of work the file-transfer jobs have done so far.
    #[cfg(unix)]
    fn work(&self) -> u64 {
        self.state.handler.file_transfer_work_done()
    }

    /// The filesystem calls the receive listings have made so far.
    #[cfg(unix)]
    fn listing_steps(&self) -> u64 {
        self.state.handler.file_transfer_listing_steps()
    }

    /// The decoded `st` of every reply, oldest first.
    fn statuses(&mut self) -> Vec<String> {
        self.replies().iter().map(|raw| status_text(raw)).collect()
    }
}

/// The decoded `st` value of a 7-bit-framed status reply.
fn status_text(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let body = text
        .strip_prefix("\x1b]5113;")
        .and_then(|rest| rest.strip_suffix("\x1b\\"))
        .unwrap_or_else(|| panic!("not a 7-bit OSC 5113 reply: {text:?}"));
    let st = body
        .split(';')
        .find_map(|item| item.strip_prefix("st="))
        .unwrap_or_else(|| panic!("no st in {body:?}"));
    assert!(!st.contains('='), "padding in {body:?}");
    let Ok(decoded) = base64::decode(st.as_bytes()) else {
        panic!("st is not base64 in {body:?}");
    };
    let Ok(text) = String::from_utf8(decoded) else {
        panic!("st is not UTF-8 in {body:?}");
    };
    text
}

fn b64(text: &str) -> String {
    base64::encode_unpadded(text.as_bytes())
}

/// A `send` command at quiet level `q`.
fn send(id: &str, q: u8) -> String {
    format!("ac=send;id={id};q={q}")
}

/// A `receive` command announcing `size` paths at quiet level `q`.
fn receive(id: &str, size: &str, q: u8) -> String {
    format!("ac=receive;id={id};sz={size};q={q}")
}

fn file(id: &str, fid: &str, path: &str) -> String {
    format!("ac=file;id={id};fid={fid};n={}", b64(path))
}

/// Assert the client hears nothing.
fn assert_silent(rig: &mut Rig, why: &str) {
    assert_eq!(rig.statuses(), Vec::<String>::new(), "{why}");
}

/// Assert the GUI was handed no window command.
fn assert_nothing_queued(rig: &mut Rig, why: &str) {
    assert_eq!(
        rig.window_commands(),
        Vec::<WindowManipulation>::new(),
        "{why}"
    );
}

/// What a reply of each class is, per `q`: the replies the client hears.
fn heard(q: u8, text: &str, is_error: bool) -> Vec<&str> {
    let audible = match q {
        0 => true,
        1 => is_error,
        _ => false,
    };
    if audible { vec![text] } else { Vec::new() }
}

// ── starting a send session ─────────────────────────────────────────────────

#[test]
fn a_send_session_asks_the_user_and_answers_ok_when_allowed_at_every_quiet_level() {
    for q in 0..=2 {
        for decision in [ConsentDecision::Allowed, ConsentDecision::AllowedForSession] {
            let mut rig = Rig::asking();
            rig.feed(&send("s1", q));

            let commands = rig.window_commands();
            assert_eq!(commands.len(), 1, "{commands:?}");
            let WindowManipulation::RequestConsent {
                id,
                protocol,
                session,
            } = &commands[0]
            else {
                panic!("not a consent request: {commands:?}");
            };
            assert_eq!(*protocol, ConsentProtocol::file_send());
            assert_eq!(*session, SessionChoice::NotOffered);
            assert!(
                rig.replies().is_empty(),
                "nothing is said before the answer"
            );

            let receipt = rig.answer_receipt(*id, decision);
            assert!(matches!(
                receipt,
                ConsentReceipt::Delivered {
                    owner: ProtocolOwner::FileTransfer(_),
                    ..
                }
            ));
            assert_eq!(rig.statuses(), heard(q, "OK", false), "q={q} {decision:?}");
        }
    }
}

#[test]
fn a_refusal_replies_eperm_unless_quiet_two() {
    for q in 0..=2 {
        let mut rig = Rig::asking();
        rig.feed(&send("s1", q));
        let ids = rig.requested_ids();
        rig.answer(ids[0], ConsentDecision::Denied);
        assert_eq!(rig.statuses(), heard(q, REFUSED, true), "q={q}");

        // The session is gone: a cancel for it is unknown and ignored.
        rig.feed("ac=cancel;id=s1");
        assert_silent(&mut rig, "");
    }
}

#[test]
fn policy_off_replies_eperm_disabled_and_asks_nobody() {
    for q in 0..=2 {
        let mut rig = Rig::with(FileTransferPolicy::Refused, REPLY_QUEUE_CAPACITY);
        for command in [send("s1", q), receive("s2", "1", q)] {
            rig.feed(&command);
        }
        assert_nothing_queued(&mut rig, "no prompt when refused");
        let expected: Vec<&str> = heard(q, DISABLED, true)
            .into_iter()
            .flat_map(|text| [text, text])
            .collect();
        assert_eq!(rig.statuses(), expected, "q={q}");

        // No session is kept, so there is nothing to cancel.
        rig.feed("ac=cancel;id=s1");
        assert_silent(&mut rig, "");
    }
}

#[test]
fn a_consent_the_registry_will_not_take_is_not_the_users_refusal() {
    let mut rig = Rig::asking();
    // Other owners fill every slot of the registry.
    for n in 0..MAX_PENDING_CONSENTS {
        let owner =
            ProtocolOwner::KittyClipboard(RequestKey::new(u64::try_from(n).expect("small")));
        rig.state
            .handler
            .request_consent(
                ConsentProtocol::file_send(),
                SessionChoice::NotOffered,
                owner,
            )
            .expect("the registry has room");
    }
    drop(rig.state.handler.take_window_commands());

    rig.feed(&send("s1", 0));

    assert_nothing_queued(&mut rig, "nothing was asked");
    assert_eq!(rig.statuses(), [NOT_ASKED]);
}

#[test]
fn a_not_asked_receipt_replies_ebusy_not_the_users_refusal() {
    for q in 0..=2 {
        for reason in [
            ConsentNotAsked::ReportBudgetFull,
            ConsentNotAsked::PromptQueueFull,
        ] {
            let mut rig = Rig::asking();
            rig.feed(&send("s1", q));
            let ids = rig.requested_ids();

            let receipt = rig
                .state
                .handler
                .deliver_consent(ids[0], ConsentAnswer::NotAsked(reason));

            assert!(matches!(receipt, ConsentReceipt::NotAsked { .. }));
            assert_eq!(
                rig.statuses(),
                heard(q, NOT_ASKED, true),
                "q={q} {reason:?}"
            );
        }
    }
}

// ── commands before OK ──────────────────────────────────────────────────────

#[test]
fn any_command_before_ok_drops_a_send_session_silently_and_withdraws_the_prompt() {
    let commands = [
        "ac=file;id=s1;fid=f1;n=Zm9v",
        "ac=data;id=s1;fid=f1;d=AQID",
        "ac=end_data;id=s1;fid=f1",
        "ac=finish;id=s1",
    ];
    for command in commands {
        let mut rig = Rig::asking();
        rig.feed(&send("s1", 0));
        let ids = rig.requested_ids();

        rig.feed(command);

        assert_eq!(
            rig.window_commands(),
            [WindowManipulation::WithdrawConsent(ids[0])],
            "{command}"
        );
        assert_silent(&mut rig, "a dropped send session is silent");
        assert_eq!(
            rig.answer_receipt(ids[0], ConsentDecision::Allowed),
            ConsentReceipt::Ignored,
            "the withdrawn prompt can no longer be answered"
        );
        assert_silent(&mut rig, "");
    }
}

#[test]
fn a_command_before_ok_fails_a_receive_session_and_withdraws_the_prompt() {
    let mut rig = Rig::asking();
    rig.feed(&receive("r1", "1", 0));
    rig.feed(&file("r1", "f1", "/a"));
    let ids = rig.requested_ids();
    assert_eq!(ids.len(), 1);

    rig.feed("ac=data;id=r1;fid=f1;d=AQID");

    assert_eq!(
        rig.window_commands(),
        [WindowManipulation::WithdrawConsent(ids[0])]
    );
    assert_eq!(rig.statuses(), [VIOLATION]);
}

#[test]
fn a_command_other_than_file_while_collecting_fails_the_session_without_asking() {
    let mut rig = Rig::asking();
    rig.feed(&receive("r1", "3", 0));
    rig.feed(&file("r1", "f1", "/a"));

    rig.feed("ac=end_data;id=r1");

    assert_nothing_queued(&mut rig, "nobody was asked");
    assert_eq!(rig.statuses(), [VIOLATION]);
}

#[test]
fn a_violation_is_an_error_so_quiet_one_still_reports_it_and_quiet_two_does_not() {
    for q in 0..=2 {
        let mut rig = Rig::asking();
        rig.feed(&receive("r1", "1", q));
        rig.feed("ac=finish;id=r1");
        assert_eq!(rig.statuses(), heard(q, VIOLATION, true), "q={q}");
    }
}

// ── receive sessions ────────────────────────────────────────────────────────

#[test]
fn a_receive_session_asks_once_all_announced_paths_arrived_naming_the_valid_ones() {
    let mut rig = Rig::asking();
    rig.feed(&receive("r1", "3", 0));
    rig.feed(&file("r1", "f1", "/home/u/a"));
    rig.feed("ac=file;id=r1;fid=f2;n=!!!!");
    assert_nothing_queued(&mut rig, "two of three so far");

    rig.feed(&file("r1", "f3", "/home/u/c"));

    let commands = rig.window_commands();
    assert_eq!(commands.len(), 1, "{commands:?}");
    let WindowManipulation::RequestConsent { protocol, .. } = &commands[0] else {
        panic!("not a consent request: {commands:?}");
    };
    assert_eq!(
        *protocol,
        ConsentProtocol::file_receive_kinds([
            ("/home/u/a", RequestedKind::Skipped),
            ("/home/u/c", RequestedKind::Skipped)
        ]),
        "the invalid name is not shown, and neither path exists"
    );
    assert_silent(&mut rig, "");
}

#[test]
fn a_receive_at_the_path_cap_asks_with_every_path_carried_in_full() {
    let mut rig = Rig::asking();
    rig.feed(&receive("r1", &MAX_FT_RECEIVE_SPECS.to_string(), 0));
    let long = format!("/{}", "a".repeat(200));
    for n in 0..MAX_FT_RECEIVE_SPECS {
        rig.feed(&file("r1", &format!("f{n}"), &format!("{long}{n}")));
    }
    let pumps = rig.pump_until_asked();

    let commands = rig.window_commands();

    assert!(
        (2..500).contains(&pumps),
        "the paths are looked at in several batches, not at once: {pumps}"
    );
    assert_eq!(commands.len(), 1, "one prompt for the whole session");
    let WindowManipulation::RequestConsent {
        protocol:
            ConsentProtocol::FileTransfer {
                direction: TransferDirection::Receive(requested),
            },
        ..
    } = &commands[0]
    else {
        panic!("not a receive request: {commands:?}");
    };
    assert_eq!(requested.paths().len(), MAX_FT_RECEIVE_SPECS);
    assert_eq!(requested.overflow(), 0, "nothing is left out of the prompt");
    assert_eq!(
        requested.paths()[MAX_FT_RECEIVE_SPECS - 1].path().as_str(),
        format!("{long}{}", MAX_FT_RECEIVE_SPECS - 1)
    );
}

#[test]
fn paths_under_the_autofs_mounts_are_shown_as_skipped() {
    let mut rig = Rig::asking();
    rig.feed(&receive("r1", "2", 0));
    rig.feed(&file("r1", "f1", "/net/host/x"));
    rig.feed(&file("r1", "f2", "/misc/y"));
    rig.pump_until_asked();

    let commands = rig.window_commands();

    let WindowManipulation::RequestConsent { protocol, .. } = &commands[0] else {
        panic!("not a consent request: {commands:?}");
    };
    assert_eq!(
        *protocol,
        ConsentProtocol::file_receive_kinds([
            ("/net/host/x", RequestedKind::Skipped),
            ("/misc/y", RequestedKind::Skipped)
        ])
    );
}

#[test]
fn a_receive_is_cancelled_while_its_paths_are_still_being_looked_at() {
    let mut rig = Rig::asking();
    rig.feed(&receive("r1", "100", 0));
    for n in 0..100 {
        rig.feed(&file("r1", &format!("f{n}"), &format!("/home/u/p{n}")));
    }
    assert_nothing_queued(&mut rig, "the user is not asked while paths are looked at");

    rig.feed("ac=cancel;id=r1");

    assert_eq!(rig.statuses(), ["CANCELED"]);
    rig.pump_once();
    assert_nothing_queued(&mut rig, "a cancelled session never asks");
}

#[test]
fn a_bypassed_receive_looks_at_its_paths_in_batches_before_it_begins() {
    let mut rig = Rig::asking_with_password("hunter2");
    rig.feed(&format!(
        "ac=receive;id=r1;sz=100;pw={}",
        pw_for("r1", "hunter2")
    ));
    for n in 0..100 {
        rig.feed(&file("r1", &format!("f{n}"), &format!("~/p{n}")));
    }
    assert!(rig.drain().is_empty(), "nothing is said while resolving");

    let mut pumps = 0;
    while rig.drain().is_empty() && pumps < 500 {
        rig.pump_once();
        pumps += 1;
    }

    assert!(
        (2..500).contains(&pumps),
        "begun in several batches: {pumps}"
    );
    assert_nothing_queued(&mut rig, "a matching password asks nobody");
}

#[test]
fn a_receive_session_replies_ok_when_allowed_and_eperm_when_denied() {
    for q in 0..=2 {
        for (decision, text, is_error) in [
            (ConsentDecision::Allowed, "OK", false),
            (ConsentDecision::Denied, REFUSED, true),
        ] {
            let mut rig = Rig::asking();
            rig.feed(&receive("r1", "1", q));
            rig.feed(&file("r1", "f1", "~/missing"));
            let ids = rig.requested_ids();

            rig.answer(ids[0], decision);

            // An agreed receive is followed by its listing: here the one path
            // does not exist, and the listing still ends with its own `OK`,
            // which `q` never suppresses.
            let mut expected = heard(q, text, is_error);
            if decision == ConsentDecision::Allowed {
                expected.extend(heard(q, NOT_FOUND, true));
                expected.push("OK");
            }
            assert_eq!(rig.statuses(), expected, "q={q} {decision:?}");
        }
    }
}

#[test]
fn a_receive_without_a_usable_size_replies_no_files_and_keeps_no_session() {
    for size in ["", "0", "-1", "-7"] {
        for q in 0..=2 {
            let mut rig = Rig::asking();
            let command = if size.is_empty() {
                format!("ac=receive;id=r1;q={q}")
            } else {
                receive("r1", size, q)
            };
            rig.feed(&command);

            assert_nothing_queued(&mut rig, "");
            assert_eq!(
                rig.statuses(),
                heard(q, NO_FILES, true),
                "sz={size:?} q={q}"
            );
            rig.feed("ac=cancel;id=r1");
            assert_silent(&mut rig, "no session to cancel");
        }
    }
}

#[test]
fn receive_size_is_capped_at_the_limit_and_refused_one_past_it() {
    let mut rig = Rig::asking();
    rig.feed(&receive("at", &MAX_FT_RECEIVE_SPECS.to_string(), 0));
    assert_silent(&mut rig, "at the cap the session collects");
    rig.feed("ac=cancel;id=at");
    assert_eq!(
        rig.statuses(),
        ["CANCELED"],
        "the session at the cap is live"
    );

    rig.feed(&receive("over", &(MAX_FT_RECEIVE_SPECS + 1).to_string(), 0));
    assert_eq!(rig.statuses(), [TOO_MANY_SPECS]);
    rig.feed("ac=cancel;id=over");
    assert_silent(&mut rig, "the refused session was never kept");
}

#[test]
fn a_receive_file_command_without_a_file_id_is_ignored() {
    let mut rig = Rig::asking();
    rig.feed(&receive("r1", "1", 0));

    rig.feed(&format!("ac=file;id=r1;n={}", b64("/a")));
    assert_nothing_queued(&mut rig, "it did not count");
    assert_silent(&mut rig, "and it is not a violation");

    rig.feed(&file("r1", "f1", "/a"));
    assert_eq!(rig.requested_ids().len(), 1);
}

// ── cancel ──────────────────────────────────────────────────────────────────

#[test]
fn cancel_while_the_prompt_is_up_withdraws_it_and_replies_canceled_at_q0_only() {
    for q in 0..=2 {
        let mut rig = Rig::asking();
        rig.feed(&send("s1", q));
        let ids = rig.requested_ids();

        rig.feed("ac=cancel;id=s1");

        assert_eq!(
            rig.window_commands(),
            [WindowManipulation::WithdrawConsent(ids[0])]
        );
        assert_eq!(rig.statuses(), heard(q, "CANCELED", false), "q={q}");
        assert_eq!(
            rig.answer_receipt(ids[0], ConsentDecision::Allowed),
            ConsentReceipt::Ignored
        );
    }
}

#[test]
fn cancel_ends_a_session_in_every_state() {
    // Collecting paths: no prompt to withdraw.
    let mut rig = Rig::asking();
    rig.feed(&receive("r1", "2", 0));
    rig.feed("ac=cancel;id=r1");
    assert_nothing_queued(&mut rig, "");
    assert_eq!(rig.statuses(), ["CANCELED"]);

    // Accepted: the prompt is already settled, so nothing is withdrawn.
    rig.feed(&send("s1", 0));
    let ids = rig.requested_ids();
    rig.answer(ids[0], ConsentDecision::Allowed);
    assert_eq!(rig.statuses(), ["OK"]);
    rig.feed("ac=cancel;id=s1");
    assert_nothing_queued(&mut rig, "");
    assert_eq!(rig.statuses(), ["CANCELED"]);
    rig.feed("ac=cancel;id=s1");
    assert_silent(&mut rig, "the session is gone");
}

#[test]
fn cancel_for_an_unknown_id_and_commands_without_an_id_are_ignored() {
    let mut rig = Rig::asking();
    rig.feed("ac=cancel;id=nobody");
    rig.feed("ac=cancel");
    rig.feed("ac=send");
    rig.feed("ac=receive;sz=1");
    rig.feed("ac=file;fid=f1");
    rig.feed("ac=data;id=nobody;fid=f1;d=AQID");
    rig.feed("ac=finish;id=nobody");

    assert_nothing_queued(&mut rig, "");
    assert_silent(&mut rig, "");
}

// ── accepted sessions ───────────────────────────────────────────────────────

#[test]
fn finish_ends_an_accepted_session_without_a_reply() {
    let mut rig = Rig::asking();
    rig.feed(&send("s1", 0));
    let ids = rig.requested_ids();
    rig.answer(ids[0], ConsentDecision::Allowed);
    assert_eq!(rig.statuses(), ["OK"]);

    rig.feed("ac=finish;id=s1");

    assert_silent(&mut rig, "");
    rig.feed("ac=cancel;id=s1");
    assert_silent(&mut rig, "the session ended");
}

#[test]
fn a_client_status_for_an_accepted_session_is_ignored() {
    let mut rig = Rig::asking();
    rig.feed(&send("s1", 0));
    let ids = rig.requested_ids();
    rig.answer(ids[0], ConsentDecision::Allowed);
    assert_eq!(rig.statuses(), ["OK"]);

    rig.feed(&format!("ac=status;id=s1;st={}", b64("OK")));

    assert_silent(&mut rig, "");
    rig.feed("ac=cancel;id=s1");
    assert_eq!(rig.statuses(), ["CANCELED"], "the session is still live");
}

// ── caps and duplicates ─────────────────────────────────────────────────────

#[test]
fn sessions_are_capped_per_direction_at_ten_and_the_eleventh_is_ignored() {
    assert_eq!(MAX_FT_SESSIONS_PER_DIRECTION, 10);
    let mut rig = Rig::asking();
    for n in 0..MAX_FT_SESSIONS_PER_DIRECTION {
        rig.feed(&send(&format!("s{n}"), 0));
    }
    assert_eq!(rig.requested_ids().len(), MAX_FT_SESSIONS_PER_DIRECTION);

    rig.feed(&send("one-too-many", 0));
    assert_nothing_queued(&mut rig, "no prompt for the eleventh");
    assert_silent(&mut rig, "and no reply");
    rig.feed("ac=cancel;id=one-too-many");
    assert_silent(&mut rig, "it was never a session");

    // The other direction has its own ten.
    for n in 0..MAX_FT_SESSIONS_PER_DIRECTION {
        rig.feed(&receive(&format!("r{n}"), "1", 0));
        rig.feed(&file(&format!("r{n}"), "f1", "/a"));
    }
    assert_eq!(rig.requested_ids().len(), MAX_FT_SESSIONS_PER_DIRECTION);
    rig.feed(&receive("r-extra", "1", 0));
    rig.feed(&file("r-extra", "f1", "/a"));
    assert_nothing_queued(&mut rig, "");
    assert_silent(&mut rig, "");

    // Ending a session frees its place.
    rig.feed("ac=cancel;id=s0");
    assert_eq!(rig.statuses(), ["CANCELED"]);
    rig.window_commands();
    rig.feed(&send("fresh", 0));
    assert_eq!(rig.requested_ids().len(), 1);
}

#[test]
fn a_second_start_for_a_live_id_aborts_it_and_starts_nothing() {
    for second in [send("s1", 0), receive("s1", "1", 0)] {
        let mut rig = Rig::asking();
        rig.feed(&send("s1", 0));
        let ids = rig.requested_ids();

        rig.feed(&second);

        assert_eq!(
            rig.window_commands(),
            [WindowManipulation::WithdrawConsent(ids[0])],
            "the first session's prompt is taken back and nothing new is asked"
        );
        assert_silent(&mut rig, "no reply");
        rig.feed("ac=cancel;id=s1");
        assert_silent(&mut rig, "neither session is live");

        // A later start is a fresh session.
        rig.feed(&send("s1", 0));
        assert_eq!(rig.requested_ids().len(), 1);
    }
}

// ── bytes on the wire ───────────────────────────────────────────────────────

#[test]
fn replies_are_byte_exact_unpadded_and_seven_bit_framed() {
    let mut rig = Rig::asking();
    rig.feed("ac=send;id=test");
    let ids = rig.requested_ids();

    rig.answer(ids[0], ConsentDecision::Allowed);
    // "OK" is `T0s=` padded; unpadded it is `T0s`.
    assert_eq!(
        rig.replies(),
        [b"\x1b]5113;ac=status;id=test;st=T0s\x1b\\".to_vec()]
    );

    rig.feed("ac=send;id=refused");
    let ids = rig.requested_ids();
    rig.answer(ids[0], ConsentDecision::Denied);
    let replies = rig.replies();
    assert_eq!(replies.len(), 1);
    let text = String::from_utf8(replies[0].clone()).expect("UTF-8");
    let encoded = text
        .strip_prefix("\x1b]5113;ac=status;id=refused;st=")
        .and_then(|rest| rest.strip_suffix("\x1b\\"))
        .expect("shape");
    assert_eq!(
        base64::decode(encoded.as_bytes()).expect("base64"),
        b"EPERM:User refused the transfer"
    );
    assert!(!encoded.contains('='), "no padding: {encoded}");
}

#[test]
fn replies_are_eight_bit_framed_under_s8c1t() {
    let mut rig = Rig::asking();
    rig.feed_bytes(S8C1T_ON);
    rig.feed("ac=send;id=test");
    let ids = rig.requested_ids();
    rig.answer(ids[0], ConsentDecision::Allowed);

    assert_eq!(
        rig.replies(),
        [b"\x9d5113;ac=status;id=test;st=T0s\x9c".to_vec()]
    );
}

// ── replies are never dropped ───────────────────────────────────────────────

#[test]
fn every_status_arrives_in_order_when_the_reader_stalls() {
    // Room for one message: the ordinary path would drop the second reply.
    let mut rig = Rig::with(FileTransferPolicy::Ask, 1);
    rig.feed(&send("s1", 0));
    let ids = rig.requested_ids();
    rig.answer(ids[0], ConsentDecision::Allowed);
    rig.feed("ac=cancel;id=s1");

    // The reader has not read: the first reply is on the queue and the second
    // is held back, not dropped.
    assert_eq!(rig.pump_once(), PacedProgress::Blocked);
    assert_eq!(rig.rx.len(), 1);
    assert_eq!(rig.state.handler.dropped_replies(), 0);

    // The reader reads again.
    assert_eq!(rig.statuses(), ["OK", "CANCELED"]);
    assert_eq!(rig.state.handler.dropped_replies(), 0);
}

#[test]
fn a_status_survives_a_full_ordinary_reply_queue() {
    let mut rig = Rig::with(FileTransferPolicy::Ask, 4);
    // A flood of ordinary replies the child does not read fills the queue
    // and drops the rest.
    rig.feed_bytes(&DA1.repeat(10));
    assert!(rig.state.handler.dropped_replies() > 0);
    let dropped_before = rig.state.handler.dropped_replies();

    rig.feed(&send("s1", 0));
    let ids = rig.requested_ids();
    rig.answer(ids[0], ConsentDecision::Denied);
    rig.feed(&send("s2", 0));
    rig.feed("ac=cancel;id=s2");

    // The child reads again; the queued DA1 replies come first, then the
    // statuses, every one of them.
    let statuses: Vec<String> = rig
        .replies()
        .iter()
        .filter(|raw| raw.starts_with(b"\x1b]5113;"))
        .map(|raw| status_text(raw))
        .collect();
    assert_eq!(statuses, [REFUSED, "CANCELED"]);
    assert_eq!(
        rig.state.handler.dropped_replies(),
        dropped_before,
        "no file-transfer reply was dropped"
    );
}

#[test]
fn many_stalled_sessions_all_get_their_canceled_once_the_reader_resumes() {
    let mut rig = Rig::with(FileTransferPolicy::Ask, 2);
    let count = MAX_FT_SESSIONS_PER_DIRECTION;
    for n in 0..count {
        rig.feed(&send(&format!("s{n}"), 0));
    }
    for n in 0..count {
        rig.feed(&format!("ac=cancel;id=s{n}"));
    }
    rig.window_commands();

    let statuses = rig.statuses();

    assert_eq!(statuses, vec!["CANCELED"; count]);
    assert_eq!(rig.state.handler.dropped_replies(), 0);
}

// ── resets ──────────────────────────────────────────────────────────────────

#[test]
fn ris_and_decstr_keep_a_session_and_its_prompt() {
    for reset in [RIS, DECSTR] {
        let mut rig = Rig::asking();
        rig.feed(&send("s1", 0));
        let ids = rig.requested_ids();

        rig.feed_bytes(reset);
        rig.window_commands();

        rig.answer(ids[0], ConsentDecision::Allowed);
        assert_eq!(rig.statuses(), ["OK"], "{reset:?}");
        rig.feed("ac=cancel;id=s1");
        assert_eq!(rig.statuses(), ["CANCELED"], "{reset:?}");
    }
}

// ── logs ────────────────────────────────────────────────────────────────────

#[test]
fn no_log_line_carries_an_id_a_name_or_data() {
    let mut rig = Rig::asking();
    let events = log_capture::capture(|| {
        rig.feed("ac=send;id=IDSECRET;q=0");
        rig.feed("ac=receive;id=IDRECV;sz=1");
        rig.feed(&format!(
            "ac=file;id=IDRECV;fid=FIDSECRET;n={}",
            b64("/NAMESECRET")
        ));
        rig.feed("ac=file;id=IDSECRET;fid=FIDSECRET;n=TkFNRVNFQ1JFVA;d=REFUQVNFQ1JFVA");
        rig.feed("ac=data;id=IDRECV;fid=FIDSECRET;d=REFUQVNFQ1JFVA");
        rig.feed("ac=send;id=IDRECV");
        rig.feed("ac=cancel;id=IDSECRET");
        rig.feed("ac=send;id=IDOTHER;pw=UFdTRUNSRVQ");
        for id in rig.requested_ids() {
            let _ = rig.state.handler.deliver_consent(
                id,
                ConsentAnswer::NotAsked(ConsentNotAsked::PromptQueueFull),
            );
        }
        rig.feed("ac=finish;id=IDOTHER");
    });

    assert!(!events.is_empty(), "the handler logs what it did");
    for (_, text) in &events {
        for secret in [
            "IDSECRET",
            "IDRECV",
            "IDOTHER",
            "FIDSECRET",
            "NAMESECRET",
            "DATASECRET",
            "PWSECRET",
        ] {
            assert!(!text.contains(secret), "{secret} in log line {text:?}");
        }
    }
    assert!(
        log_capture::warnings(&events).is_empty(),
        "nothing here warrants a warning: {events:?}"
    );
}

/// What a program sent: nothing of it may be in the `Debug` form of a
/// handler holding live sessions made of it.
#[test]
#[cfg(unix)]
fn the_debug_form_of_a_handler_holds_no_name_path_link_target_or_data() {
    let mut rig = Rig::accepted("SENDIDMARK", 0);
    // An existing file for the delta basis, at least the size from which the
    // terminal offers a delta, and one the receive will list.
    std::fs::write(rig.home().join("BASISNAMEMARK"), vec![7_u8; 65_536]).expect("basis");
    std::fs::write(rig.home().join("RECVNAMEMARK"), b"RECVDATAMARK").expect("listed file");

    // A file part way through its data: staged, with its temporary file.
    rig.feed(&file("SENDIDMARK", "FIDSTAGEDMARK", "NAMESTAGEDMARK"));
    rig.feed(&data("SENDIDMARK", "FIDSTAGEDMARK", b"DATAMARK"));
    // A delta against an existing file, before its first data: prepared.
    rig.feed(&file_with(
        "SENDIDMARK",
        "FIDDELTAMARK",
        "BASISNAMEMARK",
        "tt=rsync",
    ));
    let announced = rig.replies();
    assert!(
        announced
            .iter()
            .any(|reply| String::from_utf8_lossy(reply).contains("tt=rsync")),
        "the file is offered as a delta, so the delta state is built: {announced:?}"
    );
    // A directory made on the way to a file, and a file waiting below it.
    rig.feed(&file_with(
        "SENDIDMARK",
        "FIDDIRMARK",
        "DIRMADEMARK/INNERMARK",
        "ft=directory",
    ));
    rig.feed(&file(
        "SENDIDMARK",
        "FIDPREPMARK",
        "DIRMADEMARK/NAMEPREPMARK",
    ));
    // A link whose target is still arriving, and one whose target is complete.
    rig.feed(&file_with(
        "SENDIDMARK",
        "FIDLINKMARK",
        "NAMELINKMARK",
        "ft=symlink",
    ));
    rig.feed(&data("SENDIDMARK", "FIDLINKMARK", b"LINKTARGETMARK"));
    rig.feed(&file_with(
        "SENDIDMARK",
        "FIDREADYMARK",
        "NAMEREADYMARK",
        "ft=symlink",
    ));
    rig.feed(&end_data("SENDIDMARK", "FIDREADYMARK", b"READYTARGETMARK"));
    let _ = rig.replies();

    // A receive session whose listing has been resolved.
    rig.feed(&receive("RECVIDMARK", "1", 0));
    rig.feed(&file("RECVIDMARK", "FIDRECVMARK", "~/RECVNAMEMARK"));
    let ids = rig.requested_ids();
    rig.answer(ids[0], ConsentDecision::Allowed);
    for _ in 0..4 {
        let _ = rig.pump_once();
    }
    rig.feed(&format!(
        "ac=file;id=RECVIDMARK;fid=FIDRECVMARK;n={}",
        b64("~/RECVNAMEMARK")
    ));
    rig.feed("ac=data;id=RECVIDMARK;fid=FIDRECVMARK");
    let _ = rig.replies();

    let text = format!("{:?}", rig.state.handler);
    let home = rig.home().to_string_lossy().into_owned();
    for secret in [
        "SENDIDMARK",
        "RECVIDMARK",
        "FIDSTAGEDMARK",
        "FIDDELTAMARK",
        "FIDDIRMARK",
        "FIDPREPMARK",
        "FIDLINKMARK",
        "FIDREADYMARK",
        "FIDRECVMARK",
        "NAMESTAGEDMARK",
        "BASISNAMEMARK",
        "DIRMADEMARK",
        "INNERMARK",
        "NAMEPREPMARK",
        "NAMELINKMARK",
        "NAMEREADYMARK",
        "RECVNAMEMARK",
        "LINKTARGETMARK",
        "READYTARGETMARK",
        "DATAMARK",
        "RECVDATAMARK",
        home.as_str(),
    ] {
        assert!(!text.contains(secret), "{secret} in the Debug form");
    }
    assert!(
        text.contains("Staged") && text.contains("DestinationRoot"),
        "the sessions are live, so the form shows their shape: {text}"
    );
}

// ── password bypass ─────────────────────────────────────────────────────────

/// The `pw` value a client sends: base64 of `sha256:` and the lowercase hex
/// SHA-256 of `id;password`.
fn pw_for(id: &str, password: &str) -> String {
    let digest = Sha256::digest(format!("{id};{password}").as_bytes());
    let hex: String = digest
        .iter()
        .flat_map(|byte| [byte >> 4, byte & 0x0f])
        .filter_map(|nibble| char::from_digit(u32::from(nibble), 16))
        .collect();
    b64(&format!("sha256:{hex}"))
}

/// The `pw` of the specification's worked example: id `mysession`, password
/// `mypassword`.
const SPEC_PW: &str = "c2hhMjU2OjE5MmJkMjE1OTE1ZWVhYThjMmIyYTRjMGY4Zjg1MTgyNjQ5N2QxMmIzMDAzNmQ4YjViMWI0ZmM0NDExY2FmMmM=";

#[test]
fn the_specification_example_skips_the_prompt_and_answers_ok() {
    assert_eq!(
        pw_for("mysession", "mypassword"),
        SPEC_PW.trim_end_matches('='),
        "the helper reproduces the specification's value"
    );
    let mut rig = Rig::asking_with_password("mypassword");

    rig.feed(&format!("ac=send;id=mysession;pw={SPEC_PW}"));

    assert_nothing_queued(&mut rig, "a matching password asks nobody");
    assert_eq!(rig.statuses(), ["OK"]);
    // The session is live: a cancel is acknowledged.
    rig.feed("ac=cancel;id=mysession");
    assert_eq!(rig.statuses(), ["CANCELED"]);
}

#[test]
fn an_uppercase_hash_matches() {
    let mut rig = Rig::asking_with_password("mypassword");
    let upper = base64::decode(SPEC_PW.as_bytes())
        .map(|bytes| String::from_utf8_lossy(&bytes).to_ascii_uppercase())
        .unwrap_or_default()
        .replace("SHA256:", "sha256:");

    rig.feed(&format!("ac=send;id=mysession;pw={}", b64(&upper)));

    assert_nothing_queued(&mut rig, "");
    assert_eq!(rig.statuses(), ["OK"]);
}

#[test]
fn a_matching_password_is_answered_ok_subject_to_the_quiet_level() {
    for q in 0..=2 {
        let mut rig = Rig::asking_with_password("hunter2");
        rig.feed(&format!(
            "ac=send;id=s1;q={q};pw={}",
            pw_for("s1", "hunter2")
        ));
        assert_nothing_queued(&mut rig, "");
        assert_eq!(rig.statuses(), heard(q, "OK", false), "q={q}");
    }
}

#[test]
fn a_wrong_password_is_refused_without_a_prompt_and_keeps_no_session() {
    let mut rig = Rig::asking_with_password("mypassword");

    rig.feed(&format!("ac=send;id=s1;pw={}", pw_for("s1", "guess")));

    assert_nothing_queued(&mut rig, "a wrong password asks nobody");
    assert_eq!(rig.statuses(), [REFUSED]);
    rig.feed("ac=cancel;id=s1");
    assert_silent(&mut rig, "no session was kept");
}

#[test]
fn a_hash_for_another_session_id_is_refused() {
    let mut rig = Rig::asking_with_password("mypassword");

    rig.feed(&format!(
        "ac=send;id=s1;pw={}",
        pw_for("other", "mypassword")
    ));

    assert_nothing_queued(&mut rig, "");
    assert_eq!(rig.statuses(), [REFUSED]);
}

#[test]
fn a_pw_without_a_configured_password_prompts_as_usual() {
    let mut rig = Rig::asking();

    rig.feed(&format!("ac=send;id=mysession;pw={SPEC_PW}"));

    assert_eq!(rig.requested_ids().len(), 1, "the user is asked");
    assert_silent(&mut rig, "nothing is said before the answer");
}

#[test]
fn a_command_without_pw_prompts_even_when_a_password_is_configured() {
    let mut rig = Rig::asking_with_password("mypassword");

    rig.feed("ac=send;id=mysession");

    assert_eq!(rig.requested_ids().len(), 1);
    assert_silent(&mut rig, "");
}

#[test]
fn another_scheme_or_a_bare_password_prompts() {
    for pw in [
        b64("kitty-1:AAAA"),
        b64("mypassword"),
        b64("SHA256:192bd215915eeaa8c2b2a4c0f8f851826497d12b30036d8b5b1b4fc4411caf2c"),
    ] {
        let mut rig = Rig::asking_with_password("mypassword");
        rig.feed(&format!("ac=send;id=mysession;pw={pw}"));
        assert_eq!(rig.requested_ids().len(), 1, "pw {pw} prompts");
        assert_silent(&mut rig, "");
    }
}

#[test]
fn a_configured_password_does_not_override_policy_off() {
    let mut rig = Rig::with(FileTransferPolicy::Refused, REPLY_QUEUE_CAPACITY);
    rig.state
        .handler
        .set_file_transfer_password(FileTransferPassword::new("mypassword".to_owned()));

    rig.feed(&format!("ac=send;id=mysession;pw={SPEC_PW}"));

    assert_nothing_queued(&mut rig, "");
    assert_eq!(rig.statuses(), [DISABLED]);
    rig.feed("ac=cancel;id=mysession");
    assert_silent(&mut rig, "no session was kept");
}

#[test]
fn a_receive_with_a_matching_password_answers_ok_when_its_paths_arrive_without_asking() {
    let mut rig = Rig::asking_with_password("hunter2");

    rig.feed(&format!(
        "ac=receive;id=r1;sz=2;pw={}",
        pw_for("r1", "hunter2")
    ));
    rig.feed(&file("r1", "f1", "~/a"));
    assert_silent(&mut rig, "OK waits for every announced path");

    rig.feed(&file("r1", "f2", "~/b"));

    assert_nothing_queued(&mut rig, "a matching password asks nobody");
    assert_eq!(
        rig.statuses(),
        ["OK", NOT_FOUND, NOT_FOUND, "OK"],
        "OK, then the listing: neither path exists"
    );
    rig.feed("ac=cancel;id=r1");
    assert_eq!(rig.statuses(), ["CANCELED"]);
}

#[test]
fn a_receive_with_a_wrong_password_is_refused_at_once() {
    let mut rig = Rig::asking_with_password("hunter2");

    rig.feed(&format!(
        "ac=receive;id=r1;sz=1;pw={}",
        pw_for("r1", "nope")
    ));

    assert_nothing_queued(&mut rig, "");
    assert_eq!(rig.statuses(), [REFUSED]);
    rig.feed(&file("r1", "f1", "/tmp/a"));
    assert_silent(&mut rig, "no session was kept");
    assert_nothing_queued(&mut rig, "");
}

/// Send three wrong passwords, each refused without a prompt.
fn burn_the_guesses(rig: &mut Rig) {
    for n in 0..3 {
        let id = format!("guess{n}");
        rig.feed(&format!("ac=send;id={id};pw={}", pw_for(&id, "wrong")));
        assert_nothing_queued(rig, "a wrong password asks nobody");
        assert_eq!(rig.statuses(), [REFUSED], "guess {n}");
    }
}

#[test]
fn after_three_wrong_passwords_even_a_correct_one_prompts() {
    let mut rig = Rig::asking_with_password("hunter2");
    burn_the_guesses(&mut rig);

    rig.feed(&format!("ac=send;id=s1;pw={}", pw_for("s1", "hunter2")));

    assert_eq!(rig.requested_ids().len(), 1, "the user is asked");
    assert_silent(&mut rig, "nothing is said before the answer");
    // A wrong one now prompts too, instead of being refused.
    rig.feed(&format!("ac=send;id=s2;pw={}", pw_for("s2", "wrong")));
    assert_eq!(rig.requested_ids().len(), 1);
}

#[test]
fn two_wrong_passwords_leave_a_correct_one_working() {
    let mut rig = Rig::asking_with_password("hunter2");
    for n in 0..2 {
        let id = format!("guess{n}");
        rig.feed(&format!("ac=send;id={id};pw={}", pw_for(&id, "wrong")));
        assert_eq!(rig.statuses(), [REFUSED]);
    }

    rig.feed(&format!("ac=send;id=s1;pw={}", pw_for("s1", "hunter2")));

    assert_nothing_queued(&mut rig, "");
    assert_eq!(rig.statuses(), ["OK"]);
}

#[test]
fn a_session_id_bypasses_the_prompt_only_once() {
    let mut rig = Rig::asking_with_password("hunter2");
    let pw = pw_for("s1", "hunter2");

    rig.feed(&format!("ac=send;id=s1;pw={pw}"));
    assert_nothing_queued(&mut rig, "");
    assert_eq!(rig.statuses(), ["OK"]);
    rig.feed("ac=finish;id=s1");
    let _ = rig.replies();

    rig.feed(&format!("ac=send;id=s1;pw={pw}"));
    assert_eq!(rig.requested_ids().len(), 1, "the same id is asked");
    assert_silent(&mut rig, "");

    rig.feed(&format!("ac=send;id=s2;pw={}", pw_for("s2", "hunter2")));
    assert_eq!(rig.statuses(), ["OK"], "a fresh id still bypasses");
}

#[test]
fn a_wrong_password_with_a_used_id_still_counts_as_a_wrong_one() {
    let mut rig = Rig::asking_with_password("hunter2");
    rig.feed(&format!("ac=send;id=s1;pw={}", pw_for("s1", "hunter2")));
    assert_eq!(rig.statuses(), ["OK"]);
    rig.feed("ac=finish;id=s1");
    let _ = rig.replies();

    rig.feed(&format!("ac=send;id=s1;pw={}", pw_for("s1", "wrong")));
    assert_eq!(rig.statuses(), [REFUSED]);
}

#[test]
fn the_guess_limit_and_the_used_ids_survive_ris_and_decstr() {
    for reset in [RIS, DECSTR] {
        let mut rig = Rig::asking_with_password("hunter2");
        rig.feed(&format!("ac=send;id=used;pw={}", pw_for("used", "hunter2")));
        assert_eq!(rig.statuses(), ["OK"], "{reset:?}");
        rig.feed("ac=finish;id=used");
        let _ = rig.replies();
        burn_the_guesses(&mut rig);

        rig.feed_bytes(reset);
        rig.window_commands();

        rig.feed(&format!(
            "ac=send;id=fresh;pw={}",
            pw_for("fresh", "hunter2")
        ));
        assert_eq!(
            rig.requested_ids().len(),
            1,
            "{reset:?}: the gate is closed"
        );
    }
    // The used-id memory alone, with the gate still open.
    let mut rig = Rig::asking_with_password("hunter2");
    rig.feed(&format!("ac=send;id=used;pw={}", pw_for("used", "hunter2")));
    assert_eq!(rig.statuses(), ["OK"]);
    rig.feed("ac=finish;id=used");
    let _ = rig.replies();
    rig.feed_bytes(RIS);
    rig.window_commands();
    rig.feed(&format!("ac=send;id=used;pw={}", pw_for("used", "hunter2")));
    assert_eq!(rig.requested_ids().len(), 1, "the id is still used");
}

// ── a reply precedes a following DA1 in the same read ───────────────────────

/// Feed `command` and a DA1 in one read and return what the writer receives,
/// with no pump of the test's own in between.
fn feed_then_da1(rig: &mut Rig, command: &str) -> Vec<Vec<u8>> {
    let mut bytes = format!("\x1b]5113;{command}\x1b\\").into_bytes();
    bytes.extend_from_slice(DA1);
    rig.feed_bytes(&bytes);
    rig.drain()
}

fn is_file_transfer_reply(raw: &[u8]) -> bool {
    raw.starts_with(b"\x1b]5113;")
}

fn is_da1_reply(raw: &[u8]) -> bool {
    raw.starts_with(b"\x1b[?") && raw.ends_with(b"c")
}

#[test]
fn a_bypass_ok_precedes_a_da1_in_the_same_read() {
    let mut rig = Rig::asking_with_password("mypassword");

    let writes = feed_then_da1(&mut rig, &format!("ac=send;id=mysession;pw={SPEC_PW}"));

    assert_eq!(writes.len(), 2, "{writes:?}");
    assert!(is_file_transfer_reply(&writes[0]), "{writes:?}");
    assert_eq!(status_text(&writes[0]), "OK");
    assert!(is_da1_reply(&writes[1]), "{writes:?}");
}

#[test]
fn a_policy_off_refusal_precedes_a_da1_in_the_same_read() {
    let mut rig = Rig::with(FileTransferPolicy::Refused, REPLY_QUEUE_CAPACITY);

    let writes = feed_then_da1(&mut rig, "ac=send;id=s1");

    assert_eq!(writes.len(), 2, "{writes:?}");
    assert_eq!(status_text(&writes[0]), DISABLED);
    assert!(is_da1_reply(&writes[1]), "{writes:?}");
}

#[test]
fn a_wrong_password_refusal_precedes_a_da1_in_the_same_read() {
    let mut rig = Rig::asking_with_password("mypassword");

    let writes = feed_then_da1(&mut rig, &format!("ac=send;id=s1;pw={}", pw_for("s1", "x")));

    assert_eq!(writes.len(), 2, "{writes:?}");
    assert_eq!(status_text(&writes[0]), REFUSED);
    assert!(is_da1_reply(&writes[1]), "{writes:?}");
}

// ── turning the policy off ends live sessions ───────────────────────────────

#[test]
fn turning_the_policy_off_ends_an_accepted_session_with_a_disabled_reply() {
    let mut rig = Rig::asking();
    rig.feed(&send("s1", 0));
    let ids = rig.requested_ids();
    rig.answer(ids[0], ConsentDecision::Allowed);
    assert_eq!(rig.statuses(), ["OK"]);

    rig.set_policy(FileTransferPolicy::Refused);

    assert_eq!(
        rig.drain()
            .iter()
            .map(|raw| status_text(raw))
            .collect::<Vec<_>>(),
        [DISABLED]
    );
    // The session is gone: a later command for it is ignored.
    rig.feed("ac=data;id=s1;d=QUJD");
    rig.feed("ac=cancel;id=s1");
    rig.feed("ac=finish;id=s1");
    assert_silent(&mut rig, "the session no longer exists");
    assert_nothing_queued(&mut rig, "");
}

#[test]
fn turning_the_policy_off_withdraws_a_pending_prompt_and_ends_every_session() {
    let mut rig = Rig::asking();
    rig.feed(&send("s1", 0));
    rig.feed(&receive("r1", "1", 0));
    rig.feed(&file("r1", "f1", "/tmp/a"));
    rig.feed(&receive("r2", "2", 0));
    let ids = rig.requested_ids();
    assert_eq!(ids.len(), 2, "s1 and r1 are waiting on the user");

    rig.set_policy(FileTransferPolicy::Refused);

    // The capability change reaches the handler directly, not through
    // `handle_incoming_data`, so the withdrawals are still on the handler.
    let withdrawn: Vec<ConsentId> = rig
        .state
        .handler
        .take_window_commands()
        .into_iter()
        .filter_map(|command| match command {
            WindowManipulation::WithdrawConsent(id) => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(withdrawn.len(), 2, "both prompts are taken back");
    for id in &ids {
        assert!(withdrawn.contains(id), "{id:?} was withdrawn");
    }
    // Three sessions (s1, r1, r2) each hear it.
    assert_eq!(rig.statuses(), [DISABLED, DISABLED, DISABLED]);
    rig.feed(&file("r2", "f1", "/tmp/b"));
    assert_silent(&mut rig, "r2 is gone");
    assert_eq!(
        rig.answer_receipt(ids[0], ConsentDecision::Allowed),
        ConsentReceipt::Ignored,
        "an answer to a withdrawn prompt is ignored"
    );
}

#[test]
fn turning_the_policy_off_honours_the_quiet_level() {
    for q in 0..=2 {
        let mut rig = Rig::asking();
        rig.feed(&send("s1", q));
        let _ = rig.requested_ids();

        rig.set_policy(FileTransferPolicy::Refused);

        assert_eq!(rig.statuses(), heard(q, DISABLED, true), "q={q}");
    }
}

#[test]
fn a_capability_change_that_keeps_file_transfer_on_leaves_sessions_alone() {
    let mut rig = Rig::asking();
    rig.feed(&send("s1", 0));
    let _ = rig.requested_ids();

    rig.set_policy(FileTransferPolicy::Ask);

    assert_silent(&mut rig, "");
    rig.feed("ac=cancel;id=s1");
    assert_eq!(rig.statuses(), ["CANCELED"]);
}

#[test]
fn a_session_started_after_turning_the_policy_back_on_works() {
    let mut rig = Rig::asking();
    rig.feed(&send("s1", 0));
    let _ = rig.requested_ids();
    rig.set_policy(FileTransferPolicy::Refused);
    let _ = rig.statuses();

    rig.set_policy(FileTransferPolicy::Ask);
    rig.feed(&send("s1", 0));

    assert_eq!(rig.requested_ids().len(), 1, "the id is free again");
}

// ── receiving files (the send direction) ────────────────────────────────────

/// The exact bytes of a 7-bit-framed `status` reply.
fn status_bytes(id: &str, fid: Option<&str>, st: &str, sz: Option<u64>) -> Vec<u8> {
    let fid = fid.map(|fid| format!(";fid={fid}")).unwrap_or_default();
    let sz = sz.map(|sz| format!(";sz={sz}")).unwrap_or_default();
    format!("\x1b]5113;ac=status;id={id}{fid};st={}{sz}\x1b\\", b64(st)).into_bytes()
}

/// A `file` command with extra keys.
fn file_with(id: &str, fid: &str, path: &str, extra: &str) -> String {
    format!("{};{extra}", file(id, fid, path))
}

fn data_cmd(action: &str, id: &str, fid: &str, bytes: &[u8]) -> String {
    if bytes.is_empty() {
        format!("ac={action};id={id};fid={fid}")
    } else {
        format!(
            "ac={action};id={id};fid={fid};d={}",
            base64::encode_unpadded(bytes)
        )
    }
}

fn data(id: &str, fid: &str, bytes: &[u8]) -> String {
    data_cmd("data", id, fid, bytes)
}

fn end_data(id: &str, fid: &str, bytes: &[u8]) -> String {
    data_cmd("end_data", id, fid, bytes)
}

/// Send `bytes` as 4096-byte `data` packets and a final `end_data`.
fn stream(rig: &mut Rig, id: &str, fid: &str, bytes: &[u8]) {
    let chunks: Vec<&[u8]> = if bytes.is_empty() {
        vec![bytes]
    } else {
        bytes.chunks(4096).collect()
    };
    for (n, chunk) in chunks.iter().enumerate() {
        if n + 1 == chunks.len() {
            rig.feed(&end_data(id, fid, chunk));
        } else {
            rig.feed(&data(id, fid, chunk));
        }
    }
}

fn entries(dir: &Path) -> Vec<String> {
    let listing = std::fs::read_dir(dir).unwrap_or_else(|error| panic!("read directory: {error}"));
    let mut names: Vec<String> = listing
        .map(|entry| {
            entry
                .unwrap_or_else(|error| panic!("directory entry: {error}"))
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn zlib(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(bytes)
        .unwrap_or_else(|error| panic!("compress: {error}"));
    encoder
        .finish()
        .unwrap_or_else(|error| panic!("finish compression: {error}"))
}

fn staged_names(dir: &Path) -> Vec<String> {
    entries(dir)
        .into_iter()
        .filter(|name| name.starts_with(".freminal-ft-"))
        .collect()
}

#[test]
fn a_regular_file_symlink_and_hard_link_each_reply_started_and_a_link_creates_nothing() {
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file("s1", "f1", "a.txt"));
    rig.feed(&file_with("s1", "f2", "sym", "ft=symlink"));
    rig.feed(&file_with("s1", "f3", "hard", "ft=link"));

    assert_eq!(
        rig.replies(),
        vec![
            status_bytes("s1", Some("f1"), "STARTED", None),
            status_bytes("s1", Some("f2"), "STARTED", None),
            status_bytes("s1", Some("f3"), "STARTED", None),
        ]
    );
    assert_eq!(
        staged_names(rig.home()),
        Vec::<String>::new(),
        "no temporary file exists before data arrives"
    );
    assert!(!rig.home().join("a.txt").exists());
    for name in ["sym", "hard"] {
        assert!(std::fs::symlink_metadata(rig.home().join(name)).is_err());
    }
}

#[test]
fn a_link_collects_its_target_and_replies_ok_with_its_length() {
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file_with("s1", "f1", "sym", "ft=symlink"));
    rig.feed(&end_data("s1", "f1", b"path:target"));

    assert_eq!(
        rig.replies(),
        vec![
            status_bytes("s1", Some("f1"), "STARTED", None),
            status_bytes("s1", Some("f1"), "OK", Some(11)),
        ]
    );
    assert!(
        std::fs::symlink_metadata(rig.home().join("sym")).is_err(),
        "a link is only made at finish"
    );
    rig.feed("ac=finish;id=s1");
    assert_silent(&mut rig, "finish replies nothing when every step worked");
    #[cfg(unix)]
    assert_eq!(
        std::fs::read_link(rig.home().join("sym")).expect("read_link"),
        Path::new("target")
    );
}

#[test]
fn a_directory_replies_ok_and_is_created_with_its_parents() {
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file_with("s1", "d1", "a/b/c", "ft=directory"));
    rig.feed(&file_with("s1", "d2", "a/b/c", "ft=directory"));

    assert_eq!(
        rig.replies(),
        vec![
            status_bytes("s1", Some("d1"), "OK", None),
            status_bytes("s1", Some("d2"), "OK", None),
        ],
        "an existing directory is fine"
    );
    assert!(rig.home().join("a").join("b").join("c").is_dir());
}

#[test]
fn data_before_started_or_for_an_unknown_or_failed_file_is_discarded() {
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&data("s1", "nope", b"abc"));
    rig.feed(&end_data("s1", "nope", b"abc"));
    rig.feed("ac=data;id=s1;d=YWJj");
    assert_silent(&mut rig, "no file was started");

    rig.feed(&file("s1", "bad", "../escape"));
    assert_eq!(
        rig.replies(),
        vec![status_bytes(
            "s1",
            Some("bad"),
            "EPERM:Path not allowed",
            None
        )]
    );
    rig.feed(&data("s1", "bad", b"abc"));
    rig.feed(&end_data("s1", "bad", b"abc"));
    assert_silent(&mut rig, "a failed file ignores the rest");

    rig.feed(&file_with("s1", "dir", "d", "ft=directory"));
    let _ = rig.replies();
    rig.feed(&data("s1", "dir", b"abc"));
    assert_silent(&mut rig, "a directory takes no data");
    assert_eq!(staged_names(rig.home()), Vec::<String>::new());
}

#[test]
fn progress_follows_each_data_packet_and_ok_the_last_with_the_total() {
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file("s1", "f1", "out.txt"));
    rig.feed(&data("s1", "f1", b"abcd"));
    rig.feed(&data("s1", "f1", b""));
    rig.feed(&data("s1", "f1", b"efg"));
    rig.feed(&end_data("s1", "f1", b"hi"));

    assert_eq!(
        rig.replies(),
        vec![
            status_bytes("s1", Some("f1"), "STARTED", None),
            status_bytes("s1", Some("f1"), "PROGRESS", Some(4)),
            status_bytes("s1", Some("f1"), "PROGRESS", Some(4)),
            status_bytes("s1", Some("f1"), "PROGRESS", Some(7)),
            status_bytes("s1", Some("f1"), "OK", Some(9)),
        ]
    );
    assert!(
        !rig.home().join("out.txt").exists(),
        "nothing is in place before finish"
    );

    rig.feed("ac=finish;id=s1");
    assert_silent(&mut rig, "finish replies nothing on success");
    assert_eq!(
        std::fs::read(rig.home().join("out.txt")).expect("read"),
        b"abcdefghi"
    );
    assert_eq!(
        entries(rig.home()),
        ["out.txt"],
        "no temporary file is left"
    );
}

#[test]
fn a_file_with_no_data_is_created_empty() {
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file("s1", "f1", "empty"));
    rig.feed(&end_data("s1", "f1", b""));
    assert_eq!(
        rig.replies(),
        vec![
            status_bytes("s1", Some("f1"), "STARTED", None),
            status_bytes("s1", Some("f1"), "OK", Some(0)),
        ]
    );
    rig.feed("ac=finish;id=s1");
    assert_eq!(std::fs::read(rig.home().join("empty")).expect("read"), b"");
}

#[test]
fn finish_without_end_data_leaves_nothing_behind() {
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file("s1", "f1", "partial"));
    rig.feed(&data("s1", "f1", b"abc"));
    let _ = rig.replies();
    assert_eq!(staged_names(rig.home()).len(), 1);

    rig.feed("ac=finish;id=s1");

    assert_silent(&mut rig, "");
    assert_eq!(entries(rig.home()), Vec::<String>::new());
}

#[test]
fn cancel_policy_off_and_a_restarted_id_delete_staged_files() {
    // Cancel.
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file("s1", "f1", "a"));
    rig.feed(&data("s1", "f1", b"abc"));
    rig.feed(&file("s1", "f2", "b"));
    rig.feed(&end_data("s1", "f2", b"xyz"));
    let _ = rig.replies();
    assert_eq!(staged_names(rig.home()).len(), 2);
    rig.feed("ac=cancel;id=s1");
    assert_eq!(rig.statuses(), ["CANCELED"]);
    assert_eq!(entries(rig.home()), Vec::<String>::new());

    // The policy is turned off.
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file("s1", "f1", "a"));
    rig.feed(&data("s1", "f1", b"abc"));
    let _ = rig.replies();
    assert_eq!(staged_names(rig.home()).len(), 1);
    rig.set_policy(FileTransferPolicy::Refused);
    assert_eq!(rig.statuses(), [DISABLED]);
    assert_eq!(entries(rig.home()), Vec::<String>::new());

    // The id is started again while the session is live.
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file("s1", "f1", "a"));
    rig.feed(&data("s1", "f1", b"abc"));
    let _ = rig.replies();
    assert_eq!(staged_names(rig.home()).len(), 1);
    rig.feed(&send("s1", 0));
    assert_eq!(entries(rig.home()), Vec::<String>::new());
}

#[test]
fn an_invalid_data_packet_fails_the_file_and_ignores_the_rest_of_it() {
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file("s1", "f1", "a"));
    rig.feed("ac=data;id=s1;fid=f1;d=!!!!");
    assert_eq!(
        rig.replies(),
        vec![
            status_bytes("s1", Some("f1"), "STARTED", None),
            status_bytes("s1", Some("f1"), "EINVAL:Invalid data", None),
        ]
    );
    assert_eq!(
        staged_names(rig.home()),
        Vec::<String>::new(),
        "the temporary is gone"
    );
    rig.feed(&data("s1", "f1", b"abc"));
    rig.feed(&end_data("s1", "f1", b"abc"));
    rig.feed("ac=finish;id=s1");
    assert_silent(&mut rig, "");
    assert_eq!(entries(rig.home()), Vec::<String>::new());
}

#[test]
fn a_data_packet_over_four_thousand_ninety_six_bytes_fails_the_file() {
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file("s1", "f1", "a"));
    rig.feed(&data("s1", "f1", &vec![0_u8; 4096]));
    rig.feed(&data("s1", "f1", &vec![0_u8; 4097]));
    assert_eq!(
        rig.replies(),
        vec![
            status_bytes("s1", Some("f1"), "STARTED", None),
            status_bytes("s1", Some("f1"), "PROGRESS", Some(4096)),
            status_bytes("s1", Some("f1"), "EINVAL:Invalid data", None),
        ]
    );
}

#[test]
fn a_zlib_file_is_inflated_and_written() {
    let original: Vec<u8> = b"hello zlib world\n".repeat(2000);
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file_with("s1", "f1", "z.txt", "zip=zlib"));
    stream(&mut rig, "s1", "f1", &zlib(&original));

    let replies = rig.replies();
    assert_eq!(replies[0], status_bytes("s1", Some("f1"), "STARTED", None));
    assert_eq!(
        replies.last().expect("a reply"),
        &status_bytes(
            "s1",
            Some("f1"),
            "OK",
            Some(u64::try_from(original.len()).expect("small"))
        )
    );
    rig.feed("ac=finish;id=s1");
    assert_eq!(
        std::fs::read(rig.home().join("z.txt")).expect("read"),
        original
    );
}

#[test]
fn a_zlib_bomb_is_written_in_full_through_bounded_steps() {
    const INFLATED: usize = 16 * 1024 * 1024;
    let compressed = zlib(&vec![0_u8; INFLATED]);
    assert!(
        compressed.len() < INFLATED / 500,
        "the input is a real bomb: {} bytes",
        compressed.len()
    );
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file_with("s1", "f1", "bomb", "zip=zlib"));
    stream(&mut rig, "s1", "f1", &compressed);

    let replies = rig.replies();
    assert_eq!(
        replies.last().expect("a reply"),
        &status_bytes(
            "s1",
            Some("f1"),
            "OK",
            Some(u64::try_from(INFLATED).expect("small"))
        )
    );
    rig.feed("ac=finish;id=s1");
    let metadata = std::fs::metadata(rig.home().join("bomb")).expect("metadata");
    assert_eq!(metadata.len(), u64::try_from(INFLATED).expect("small"));
}

#[test]
fn a_truncated_or_corrupt_zlib_stream_fails_the_file_at_end_data() {
    let compressed = zlib(&vec![5_u8; 50_000]);

    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file_with("s1", "f1", "t", "zip=zlib"));
    rig.feed(&end_data("s1", "f1", &compressed[..compressed.len() - 4]));
    assert_eq!(
        rig.replies().last().expect("a reply"),
        &status_bytes("s1", Some("f1"), "EINVAL:Invalid data", None)
    );
    rig.feed("ac=finish;id=s1");
    assert_eq!(entries(rig.home()), Vec::<String>::new());

    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file_with("s1", "f1", "t", "zip=zlib"));
    rig.feed(&data("s1", "f1", b"this is not zlib data"));
    assert_eq!(
        rig.replies().last().expect("a reply"),
        &status_bytes("s1", Some("f1"), "EINVAL:Invalid data", None)
    );
}

#[test]
fn an_existing_file_is_replaced_when_the_new_one_is_finished() {
    let mut rig = Rig::accepted("s1", 0);
    std::fs::write(rig.home().join("old.txt"), b"old content").expect("seed");
    rig.feed(&file("s1", "f1", "old.txt"));
    rig.feed(&end_data("s1", "f1", b"new"));
    let _ = rig.replies();
    assert_eq!(
        std::fs::read(rig.home().join("old.txt")).expect("read"),
        b"old content",
        "the old file stays until finish"
    );

    rig.feed("ac=finish;id=s1");

    assert_eq!(
        std::fs::read(rig.home().join("old.txt")).expect("read"),
        b"new"
    );
    assert_eq!(entries(rig.home()), ["old.txt"]);
}

#[test]
fn a_destination_that_is_a_directory_is_refused() {
    let mut rig = Rig::accepted("s1", 0);
    std::fs::create_dir(rig.home().join("dir")).expect("seed");
    rig.feed(&file("s1", "f1", "dir"));
    assert_eq!(
        rig.replies(),
        vec![status_bytes(
            "s1",
            Some("f1"),
            "EISDIR:Cannot replace a directory with a file",
            None
        )]
    );
}

#[test]
fn paths_outside_home_are_refused_and_create_nothing() {
    let mut rig = Rig::accepted("s1", 0);
    for (n, name) in [
        "../escape",
        "~/../escape",
        "a/../../escape",
        "/etc/freminal-test",
    ]
    .into_iter()
    .enumerate()
    {
        rig.feed(&file("s1", &format!("f{n}"), name));
        assert_eq!(
            rig.replies(),
            vec![status_bytes(
                "s1",
                Some(&format!("f{n}")),
                "EPERM:Path not allowed",
                None
            )],
            "{name}"
        );
    }
    assert_eq!(entries(rig.home()), Vec::<String>::new());
    assert!(!Path::new("/etc/freminal-test").exists());
}

#[test]
fn a_missing_or_malformed_name_is_invalid() {
    let mut rig = Rig::accepted("s1", 0);
    rig.feed("ac=file;id=s1;fid=f1");
    rig.feed("ac=file;id=s1;fid=f2;n=!!!!");
    assert_eq!(
        rig.replies(),
        vec![
            status_bytes("s1", Some("f1"), "EINVAL:Invalid file name", None),
            status_bytes("s1", Some("f2"), "EINVAL:Invalid file name", None),
        ]
    );
}

#[test]
fn a_file_command_without_a_file_id_is_ignored() {
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&format!("ac=file;id=s1;n={}", b64("a")));
    assert_silent(&mut rig, "there is no fid to answer for");
    assert_eq!(entries(rig.home()), Vec::<String>::new());
}

#[test]
fn a_duplicate_file_id_fails_the_new_file_and_keeps_the_first() {
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file("s1", "f1", "first"));
    rig.feed(&file("s1", "f1", "second"));
    assert_eq!(
        rig.replies(),
        vec![
            status_bytes("s1", Some("f1"), "STARTED", None),
            status_bytes("s1", Some("f1"), "EINVAL:Duplicate file id", None),
        ]
    );
    rig.feed(&end_data("s1", "f1", b"data"));
    rig.feed("ac=finish;id=s1");
    assert_eq!(entries(rig.home()), ["first"]);
    assert_eq!(
        std::fs::read(rig.home().join("first")).expect("read"),
        b"data"
    );
}

#[test]
fn the_ten_thousandth_file_is_accepted_and_the_next_is_refused() {
    // No descriptor is held before data, so regular files reach the limit.
    let mut rig = Rig::accepted("s1", 1);
    for n in 0..10_000 {
        rig.feed(&file("s1", &format!("f{n}"), &format!("d{n}")));
    }
    assert_silent(&mut rig, "q=1 hides the acknowledgements");

    rig.feed(&file("s1", "over", "over"));
    assert_eq!(
        rig.replies(),
        vec![status_bytes(
            "s1",
            Some("over"),
            "EINVAL:Too many files",
            None
        )]
    );

    // Data for the last accepted file still lands; the refused one is unknown.
    rig.feed(&end_data("s1", "f9999", b"last"));
    rig.feed(&end_data("s1", "over", b"never"));
    rig.feed("ac=finish;id=s1");
    assert_eq!(
        std::fs::read(rig.home().join("d9999")).expect("read"),
        b"last"
    );
    assert!(!rig.home().join("over").exists());
}

#[test]
#[cfg(target_os = "linux")]
fn started_files_hold_no_descriptors_until_their_data_arrives() {
    let mut rig = Rig::accepted("s1", 1);
    for n in 0..300 {
        rig.feed(&file("s1", &format!("f{n}"), &format!("d{n}")));
    }
    let home = std::fs::canonicalize(rig.home()).expect("canonical home");
    let held = || {
        std::fs::read_dir("/proc/self/fd")
            .expect("fd directory")
            .filter_map(Result::ok)
            .filter_map(|entry| std::fs::read_link(entry.path()).ok())
            .filter(|target| target.starts_with(&home))
            .count()
    };
    assert_eq!(held(), 0);

    rig.feed(&data("s1", "f0", b"abc"));
    assert_eq!(held(), 1, "data opens exactly one file");
    rig.feed(&end_data("s1", "f0", b"def"));
    assert_eq!(held(), 0, "a finished file holds none");
}

#[test]
fn at_most_sixteen_files_may_be_open_at_once_and_the_seventeenth_fails_alone() {
    let mut rig = Rig::accepted("s1", 0);
    for n in 0..17 {
        rig.feed(&file("s1", &format!("f{n}"), &format!("d{n}")));
    }
    let _ = rig.replies();
    for n in 0..16 {
        rig.feed(&data("s1", &format!("f{n}"), b"x"));
    }
    let _ = rig.replies();
    assert_eq!(staged_names(rig.home()).len(), 16);

    rig.feed(&data("s1", "f16", b"x"));
    assert_eq!(
        rig.replies(),
        vec![status_bytes(
            "s1",
            Some("f16"),
            "EINVAL:Too many files",
            None
        )]
    );
    assert_eq!(staged_names(rig.home()).len(), 16);

    // The others carry on, and one finishing makes room only for new files.
    rig.feed(&end_data("s1", "f0", b"y"));
    assert_eq!(
        rig.replies(),
        vec![status_bytes("s1", Some("f0"), "OK", Some(2))]
    );
    rig.feed(&data("s1", "f16", b"x"));
    assert_silent(&mut rig, "the failed file stays failed");
}

#[test]
fn quiet_levels_hide_acknowledgements_and_quiet_two_hides_errors_too() {
    for q in 0..=2_u8 {
        let mut rig = Rig::accepted("s1", q);
        rig.feed(&file("s1", "f1", "a"));
        rig.feed(&data("s1", "f1", b"abc"));
        rig.feed(&end_data("s1", "f1", b"d"));
        rig.feed(&file_with("s1", "d1", "dir", "ft=directory"));
        rig.feed(&file("s1", "bad", "../x"));
        let expected: Vec<Vec<u8>> = match q {
            0 => vec![
                status_bytes("s1", Some("f1"), "STARTED", None),
                status_bytes("s1", Some("f1"), "PROGRESS", Some(3)),
                status_bytes("s1", Some("f1"), "OK", Some(4)),
                status_bytes("s1", Some("d1"), "OK", None),
                status_bytes("s1", Some("bad"), "EPERM:Path not allowed", None),
            ],
            1 => vec![status_bytes(
                "s1",
                Some("bad"),
                "EPERM:Path not allowed",
                None,
            )],
            _ => Vec::new(),
        };
        assert_eq!(rig.replies(), expected, "q={q}");
    }
}

/// An `OSC 5113` packet that is over the size cap.
fn oversize_packet() -> Vec<u8> {
    let mut packet = b"\x1b]5113;ac=data;id=s1;fid=f1;d=".to_vec();
    packet.extend(std::iter::repeat_n(b'A', 20_000));
    packet.extend_from_slice(b"\x1b\\");
    packet
}

#[test]
fn an_over_cap_packet_fails_every_open_file_and_nothing_else() {
    let mut rig = Rig::accepted("s1", 0);
    rig.accept("s2", 0);
    rig.feed(&file("s1", "open", "open"));
    rig.feed(&file("s1", "done", "done"));
    rig.feed(&end_data("s1", "done", b"ok"));
    rig.feed(&file_with("s1", "dir", "dir", "ft=directory"));
    rig.feed(&file("s2", "open2", "open2"));
    // A receive session and a send session still waiting for the user are not
    // writing files.
    rig.feed(&receive("r1", "1", 0));
    rig.feed(&file("r1", "rf", "/some/path"));
    rig.feed(&send("s3", 0));
    let _ = rig.requested_ids();
    let _ = rig.replies();

    rig.feed_bytes(&oversize_packet());

    let mut got = rig.replies();
    got.sort();
    let mut expected = vec![
        status_bytes("s1", Some("open"), "EINVAL:Packet too large", None),
        status_bytes("s2", Some("open2"), "EINVAL:Packet too large", None),
    ];
    expected.sort();
    assert_eq!(got, expected);

    // The failed file ignores the rest, and the finished one still lands.
    rig.feed(&end_data("s1", "open", b"late"));
    assert_silent(&mut rig, "");
    rig.feed("ac=finish;id=s1");
    assert_eq!(entries(rig.home()), ["dir", "done"]);

    // The receive session and the waiting send session are still live.
    rig.feed("ac=cancel;id=r1");
    rig.feed("ac=cancel;id=s3");
    assert_eq!(rig.statuses(), ["CANCELED", "CANCELED"]);
}

#[test]
fn a_cut_short_packet_fails_open_files_with_packet_lost() {
    for cut in [0x18_u8, 0x1a] {
        let mut rig = Rig::accepted("s1", 0);
        rig.feed(&file("s1", "f1", "a"));
        let _ = rig.replies();

        let mut packet = b"\x1b]5113;ac=data;id=s1;fid=f1;d=AAAA".to_vec();
        packet.push(cut);
        rig.feed_bytes(&packet);

        assert_eq!(
            rig.replies(),
            vec![status_bytes("s1", Some("f1"), "EINVAL:Packet lost", None)],
            "cut by {cut:#x}"
        );
        rig.feed(&end_data("s1", "f1", b"x"));
        assert_silent(&mut rig, "the file is failed");
        rig.feed("ac=finish;id=s1");
        assert_eq!(entries(rig.home()), Vec::<String>::new());
    }
}

#[test]
fn two_files_naming_one_destination_end_with_the_later_ones_content() {
    // A fresh table is hashed afresh each time, so repeat to rule out luck.
    for _ in 0..20 {
        let mut rig = Rig::accepted("s1", 0);
        rig.feed(&file("s1", "zeta", "same.txt"));
        rig.feed(&file("s1", "alpha", "same.txt"));
        rig.feed(&end_data("s1", "zeta", b"first"));
        rig.feed(&end_data("s1", "alpha", b"second"));
        let _ = rig.replies();

        rig.feed("ac=finish;id=s1");

        assert_eq!(
            std::fs::read(rig.home().join("same.txt")).expect("read"),
            b"second",
            "the file whose `file` command came last wins"
        );
    }
}

#[test]
fn the_later_file_wins_whichever_order_their_data_finishes() {
    for _ in 0..20 {
        let mut rig = Rig::accepted("s1", 0);
        rig.feed(&file("s1", "a", "same.txt"));
        rig.feed(&file("s1", "b", "same.txt"));
        rig.feed(&end_data("s1", "b", b"from b"));
        rig.feed(&end_data("s1", "a", b"from a"));
        let _ = rig.replies();
        rig.feed("ac=finish;id=s1");
        assert_eq!(
            std::fs::read(rig.home().join("same.txt")).expect("read"),
            b"from b"
        );
    }
}

#[test]
fn a_lost_packet_replies_for_open_files_in_the_order_they_were_started() {
    for _ in 0..20 {
        let mut rig = Rig::accepted("s1", 0);
        for (fid, name) in [("zeta", "a"), ("alpha", "b"), ("mid", "c"), ("beta", "d")] {
            rig.feed(&file("s1", fid, name));
        }
        // One finishes, so it is not open; the rest are.
        rig.feed(&end_data("s1", "mid", b"done"));
        let _ = rig.replies();

        rig.feed_bytes(&oversize_packet());

        assert_eq!(
            rig.replies(),
            vec![
                status_bytes("s1", Some("zeta"), "EINVAL:Packet too large", None),
                status_bytes("s1", Some("alpha"), "EINVAL:Packet too large", None),
                status_bytes("s1", Some("beta"), "EINVAL:Packet too large", None),
            ]
        );
    }
}

#[test]
fn a_lost_packet_with_no_open_file_or_no_session_says_nothing() {
    let mut rig = Rig::asking();
    rig.feed_bytes(&oversize_packet());
    assert_silent(&mut rig, "no session");

    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file("s1", "f1", "a"));
    rig.feed(&end_data("s1", "f1", b"done"));
    let _ = rig.replies();
    rig.feed_bytes(&oversize_packet());
    assert_silent(&mut rig, "the only file is finished");
    rig.feed("ac=finish;id=s1");
    assert_eq!(entries(rig.home()), ["a"]);
}

#[test]
fn a_lost_packet_fails_an_open_file_even_at_quiet_two_without_telling_the_client() {
    let mut rig = Rig::accepted("s1", 2);
    rig.feed(&file("s1", "f1", "a"));
    rig.feed_bytes(&oversize_packet());
    assert_silent(&mut rig, "q=2 hides errors");
    rig.feed(&end_data("s1", "f1", b"x"));
    rig.feed("ac=finish;id=s1");
    assert_eq!(entries(rig.home()), Vec::<String>::new());
}

#[test]
fn a_file_reply_carries_no_path_or_name() {
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file("s1", "f1", "secret-name.txt"));
    rig.feed(&end_data("s1", "f1", b"abc"));
    rig.feed(&file("s1", "f2", "../secret-escape"));
    let text: String = rig
        .replies()
        .iter()
        .map(|raw| String::from_utf8_lossy(raw).into_owned())
        .collect();
    assert!(!text.contains("secret"));
    let home = rig.home().to_string_lossy().into_owned();
    assert!(!text.contains(&home));
}

#[test]
fn nothing_from_a_transfer_reaches_a_log_line() {
    let mut rig = Rig::accepted("s1", 0);
    let events = log_capture::capture(|| {
        rig.feed(&file("s1", "FIDSECRET", "NAMESECRET.txt"));
        rig.feed(&data("s1", "FIDSECRET", b"DATASECRET"));
        rig.feed(&file_with("s1", "LINKSECRET", "LINKNAME", "ft=symlink"));
        rig.feed(&end_data("s1", "LINKSECRET", b"path:TARGETSECRET"));
        rig.feed(&file("s1", "BADSECRET", "../ESCAPESECRET"));
        rig.feed(&file_with("s1", "ZSECRET", "ZNAME", "zip=zlib"));
        rig.feed(&data("s1", "ZSECRET", b"not zlib SECRETDATA"));
        rig.feed("ac=finish;id=s1");
    });
    assert_ne!(events.len(), 0);
    for (_, text) in &events {
        for secret in [
            "FIDSECRET",
            "NAMESECRET",
            "DATASECRET",
            "LINKSECRET",
            "LINKNAME",
            "TARGETSECRET",
            "BADSECRET",
            "ESCAPESECRET",
            "ZSECRET",
            "ZNAME",
            "SECRETDATA",
        ] {
            assert!(!text.contains(secret), "{secret} in log line {text:?}");
        }
        assert!(
            !text.contains(&rig.home().to_string_lossy().into_owned()),
            "the home path in {text:?}"
        );
    }
    assert!(log_capture::warnings(&events).is_empty(), "{events:?}");
}

// ── links and metadata (the send direction's finish) ────────────────────────

#[cfg(unix)]
const COMMIT_FAILED: &str = "EIO:Failed to commit";
const UNKNOWN_LINK_TARGET: &str = "EINVAL:Unknown link target";

/// Send `finish` for session `s1` and return what the client hears.
fn finish(rig: &mut Rig) -> Vec<Vec<u8>> {
    rig.feed("ac=finish;id=s1");
    rig.replies()
}

/// Send a whole regular file.
fn put(rig: &mut Rig, fid: &str, name: &str, content: &[u8]) {
    rig.feed(&file("s1", fid, name));
    rig.feed(&end_data("s1", fid, content));
}

/// Send a whole regular file with `extra` keys on its `file` command.
#[cfg(unix)]
fn put_with(rig: &mut Rig, fid: &str, name: &str, content: &[u8], extra: &str) {
    rig.feed(&file_with("s1", fid, name, extra));
    rig.feed(&end_data("s1", fid, content));
}

/// Send a link of file type `file_type` (`link` or `symlink`) with `target` as
/// its data.
fn put_link(rig: &mut Rig, fid: &str, name: &str, file_type: &str, target: &str) {
    rig.feed(&file_with("s1", fid, name, &format!("ft={file_type}")));
    rig.feed(&end_data("s1", fid, target.as_bytes()));
}

/// Create the directory `name` below home.
fn put_directory(rig: &mut Rig, fid: &str, name: &str, extra: &str) {
    rig.feed(&file_with(
        "s1",
        fid,
        name,
        &format!("ft=directory;{extra}"),
    ));
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;

    std::fs::symlink_metadata(path)
        .unwrap_or_else(|error| panic!("metadata: {error}"))
        .permissions()
        .mode()
        & 0o7777
}

/// Whole seconds since the epoch of the modification time of `path` itself.
#[cfg(unix)]
fn mtime_secs_of(path: &Path) -> u64 {
    std::fs::symlink_metadata(path)
        .and_then(|meta| meta.modified())
        .unwrap_or_else(|error| panic!("modified time: {error}"))
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_else(|error| panic!("before the epoch: {error}"))
        .as_secs()
}

#[cfg(unix)]
fn inode_of(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;

    std::fs::metadata(path)
        .unwrap_or_else(|error| panic!("metadata: {error}"))
        .ino()
}

#[test]
#[cfg(unix)]
fn a_tree_with_hard_links_and_every_kind_of_symlink_is_made_at_finish() {
    let mut rig = Rig::accepted("s1", 0);
    put_directory(&mut rig, "d", "tree", "");
    put(&mut rig, "a", "tree/a.txt", b"alpha");
    put(&mut rig, "b", "tree/b.txt", b"beta");
    let _ = rig.replies();

    put_link(&mut rig, "h1", "tree/hard1", "link", "fid:a");
    put_link(&mut rig, "h2", "tree/hard2", "link", "b");
    put_link(&mut rig, "s1", "tree/rel", "symlink", "fid:a");
    put_link(&mut rig, "s2", "tree/abs", "symlink", "fid_abs:b");
    put_link(&mut rig, "s3", "tree/lit", "symlink", "path:../outside/x");
    put_link(&mut rig, "s4", "links/up", "symlink", "fid:a");
    assert_eq!(
        rig.replies(),
        vec![
            status_bytes("s1", Some("h1"), "STARTED", None),
            status_bytes("s1", Some("h1"), "OK", Some(5)),
            status_bytes("s1", Some("h2"), "STARTED", None),
            status_bytes("s1", Some("h2"), "OK", Some(1)),
            status_bytes("s1", Some("s1"), "STARTED", None),
            status_bytes("s1", Some("s1"), "OK", Some(5)),
            status_bytes("s1", Some("s2"), "STARTED", None),
            status_bytes("s1", Some("s2"), "OK", Some(9)),
            status_bytes("s1", Some("s3"), "STARTED", None),
            status_bytes("s1", Some("s3"), "OK", Some(17)),
            status_bytes("s1", Some("s4"), "STARTED", None),
            status_bytes("s1", Some("s4"), "OK", Some(5)),
        ],
        "a link's OK carries the length of its data"
    );
    let tree = rig.home().join("tree");
    for name in ["hard1", "hard2", "rel", "abs", "lit"] {
        assert!(
            std::fs::symlink_metadata(tree.join(name)).is_err(),
            "{name} is not made before finish"
        );
    }

    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());

    assert_eq!(inode_of(&tree.join("hard1")), inode_of(&tree.join("a.txt")));
    assert_eq!(inode_of(&tree.join("hard2")), inode_of(&tree.join("b.txt")));
    assert_eq!(std::fs::read(tree.join("hard1")).expect("read"), b"alpha");
    assert_eq!(
        std::fs::read_link(tree.join("rel")).expect("read_link"),
        Path::new("a.txt")
    );
    assert_eq!(std::fs::read(tree.join("rel")).expect("read"), b"alpha");
    assert_eq!(
        std::fs::read_link(tree.join("abs")).expect("read_link"),
        tree.join("b.txt")
    );
    assert_eq!(std::fs::read(tree.join("abs")).expect("read"), b"beta");
    assert_eq!(
        std::fs::read_link(tree.join("lit")).expect("read_link"),
        Path::new("../outside/x"),
        "a literal target is made as given, even when it dangles"
    );
    assert_eq!(
        std::fs::read_link(rig.home().join("links").join("up")).expect("read_link"),
        Path::new("../tree/a.txt")
    );
    assert_eq!(staged_names(&tree), Vec::<String>::new());
    assert_eq!(staged_names(rig.home()), Vec::<String>::new());
}

#[test]
fn link_data_that_names_nothing_usable_is_invalid_at_end_data() {
    let mut rig = Rig::accepted("s1", 0);
    put_directory(&mut rig, "dir", "dir", "");
    put(&mut rig, "f", "f", b"x");
    put_link(&mut rig, "sym", "sym", "symlink", "path:t");
    let _ = rig.replies();

    for (n, (file_type, target)) in [
        ("link", "fid:nope"),
        ("link", "nope"),
        ("link", "fid:dir"),
        ("link", "fid:sym"),
        ("link", "fid:self"),
        ("link", "fid:"),
        ("symlink", "fid:nope"),
        ("symlink", "fid_abs:nope"),
        ("symlink", "fid:self"),
        ("symlink", "url:x"),
        ("symlink", "f"),
        ("symlink", "path:"),
    ]
    .into_iter()
    .enumerate()
    {
        // `self` stands for the link's own fid.
        let fid = format!("l{n}");
        let target = target.replace("self", &fid);
        rig.feed(&file_with(
            "s1",
            &fid,
            &format!("link{n}"),
            &format!("ft={file_type}"),
        ));
        rig.feed(&end_data("s1", &fid, target.as_bytes()));
        assert_eq!(
            rig.replies(),
            vec![
                status_bytes("s1", Some(&fid), "STARTED", None),
                status_bytes("s1", Some(&fid), UNKNOWN_LINK_TARGET, None),
            ],
            "{file_type} {target:?}"
        );
        // The failed link takes no more data.
        rig.feed(&end_data("s1", &fid, b"fid:f"));
        assert_silent(&mut rig, "a failed link ignores the rest");
    }

    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());
    assert_eq!(
        entries(rig.home()),
        ["dir", "f", "sym"],
        "no failed link was made"
    );
}

#[test]
fn a_link_that_leaves_home_or_lands_on_a_directory_fails_at_its_file_command() {
    let mut rig = Rig::accepted("s1", 0);
    std::fs::create_dir(rig.home().join("dir")).expect("seed");
    rig.feed(&file_with("s1", "a", "../escape", "ft=symlink"));
    rig.feed(&file_with("s1", "b", "/etc/freminal-test", "ft=link"));
    rig.feed(&file_with("s1", "c", "dir", "ft=symlink"));
    assert_eq!(
        rig.replies(),
        vec![
            status_bytes("s1", Some("a"), "EPERM:Path not allowed", None),
            status_bytes("s1", Some("b"), "EPERM:Path not allowed", None),
            status_bytes(
                "s1",
                Some("c"),
                "EISDIR:Cannot replace a directory with a file",
                None
            ),
        ]
    );
    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());
    assert_eq!(entries(rig.home()), ["dir"]);
}

#[test]
#[cfg(unix)]
fn a_symlink_standing_where_a_file_will_be_written_is_refused_and_writes_nothing_through_it() {
    let mut rig = Rig::accepted("s1", 0);
    let outside = freminal_common::test_temp::tempdir().expect("outside directory");
    put_link(
        &mut rig,
        "l",
        "a",
        "symlink",
        &format!("path:{}", outside.path().display()),
    );
    put(&mut rig, "f", "a/x", b"data");
    let _ = rig.replies();

    assert_eq!(
        finish(&mut rig),
        vec![status_bytes("s1", None, COMMIT_FAILED, None)]
    );

    let real = rig.home().join("a");
    assert!(
        std::fs::symlink_metadata(&real)
            .expect("metadata")
            .file_type()
            .is_dir(),
        "the path stays the directory the file was written into"
    );
    assert_eq!(std::fs::read(real.join("x")).expect("read"), b"data");
    assert_eq!(entries(outside.path()), Vec::<String>::new());
}

#[test]
#[cfg(unix)]
fn a_symlink_named_for_a_directory_the_session_already_wrote_into_fails_at_its_file_command() {
    let mut rig = Rig::accepted("s1", 0);
    let outside = freminal_common::test_temp::tempdir().expect("outside directory");
    put(&mut rig, "f", "a/x", b"data");
    let _ = rig.replies();

    rig.feed(&file_with("s1", "l", "a", "ft=symlink"));
    assert_eq!(
        rig.replies(),
        vec![status_bytes(
            "s1",
            Some("l"),
            "EISDIR:Cannot replace a directory with a file",
            None
        )]
    );
    rig.feed(&end_data(
        "s1",
        "l",
        format!("path:{}", outside.path().display()).as_bytes(),
    ));
    assert_silent(&mut rig, "the refused link takes no data");

    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());
    assert_eq!(
        std::fs::read(rig.home().join("a").join("x")).expect("read"),
        b"data"
    );
    assert_eq!(entries(outside.path()), Vec::<String>::new());
}

#[test]
#[cfg(unix)]
fn a_symlink_over_a_directory_the_session_made_is_refused() {
    let mut rig = Rig::accepted("s1", 0);
    let outside = freminal_common::test_temp::tempdir().expect("outside directory");
    put_link(
        &mut rig,
        "l",
        "a",
        "symlink",
        &format!("path:{}", outside.path().display()),
    );
    put_directory(&mut rig, "d", "a/sub", "");
    let _ = rig.replies();

    assert_eq!(
        finish(&mut rig),
        vec![status_bytes("s1", None, COMMIT_FAILED, None)]
    );
    assert!(rig.home().join("a").join("sub").is_dir());
    assert_eq!(entries(outside.path()), Vec::<String>::new());
}

#[test]
#[cfg(unix)]
fn two_entries_at_one_destination_refuse_the_symlink_but_land_the_file() {
    let mut rig = Rig::accepted("s1", 0);
    put(&mut rig, "f", "same", b"file");
    put_link(&mut rig, "l", "same", "symlink", "path:elsewhere");
    let _ = rig.replies();

    assert_eq!(
        finish(&mut rig),
        vec![status_bytes("s1", None, COMMIT_FAILED, None)]
    );
    assert_eq!(
        std::fs::read(rig.home().join("same")).expect("read"),
        b"file"
    );
}

#[test]
#[cfg(unix)]
fn a_link_replaces_what_is_at_its_destination_without_writing_through_it() {
    let mut rig = Rig::accepted("s1", 0);
    let home = rig.home().to_path_buf();
    std::fs::write(home.join("old"), b"old file").expect("seed");
    std::fs::write(home.join("real"), b"keep").expect("seed");
    std::os::unix::fs::symlink(home.join("real"), home.join("was-link")).expect("seed");
    std::fs::write(home.join("shared"), b"old shared").expect("seed");
    std::fs::hard_link(home.join("shared"), home.join("sibling")).expect("seed");

    put(&mut rig, "src", "src", b"new content");
    put_link(&mut rig, "a", "old", "symlink", "path:somewhere");
    put_link(&mut rig, "b", "was-link", "symlink", "path:else");
    put_link(&mut rig, "c", "shared", "link", "fid:src");
    let _ = rig.replies();

    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());

    assert_eq!(
        std::fs::read_link(home.join("old")).expect("read_link"),
        Path::new("somewhere")
    );
    assert_eq!(
        std::fs::read_link(home.join("was-link")).expect("read_link"),
        Path::new("else")
    );
    assert_eq!(
        std::fs::read(home.join("real")).expect("read"),
        b"keep",
        "the old link's target is untouched"
    );
    assert_eq!(
        std::fs::read(home.join("shared")).expect("read"),
        b"new content"
    );
    assert_eq!(
        std::fs::read(home.join("sibling")).expect("read"),
        b"old shared",
        "the other link to the replaced file keeps its content"
    );
    assert_eq!(staged_names(&home), Vec::<String>::new());
}

#[test]
#[cfg(unix)]
fn a_hard_link_to_a_file_that_never_finished_is_not_made_and_fails_the_commit() {
    let mut rig = Rig::accepted("s1", 0);
    rig.feed(&file("s1", "f", "f"));
    rig.feed(&data("s1", "f", b"partial"));
    put_link(&mut rig, "h", "hard", "link", "fid:f");
    let _ = rig.replies();

    assert_eq!(
        finish(&mut rig),
        vec![status_bytes("s1", None, COMMIT_FAILED, None)]
    );
    assert_eq!(entries(rig.home()), Vec::<String>::new());
}

#[test]
#[cfg(unix)]
fn one_failed_step_does_not_stop_the_others() {
    let mut rig = Rig::accepted("s1", 0);
    put(&mut rig, "good", "good", b"fine");
    put_link(&mut rig, "bad", "bad", "link", "fid:good");
    // Made unfinished by a lost packet's absence: it is announced and never sent.
    rig.feed(&file("s1", "never", "never"));
    put_link(&mut rig, "dangling", "dangling", "link", "fid:never");
    put_link(&mut rig, "ok", "ok", "symlink", "fid:good");
    let _ = rig.replies();

    assert_eq!(
        finish(&mut rig),
        vec![status_bytes("s1", None, COMMIT_FAILED, None)],
        "one reply however many steps failed"
    );
    assert_eq!(
        std::fs::read(rig.home().join("good")).expect("read"),
        b"fine"
    );
    assert_eq!(
        std::fs::read(rig.home().join("bad")).expect("read"),
        b"fine"
    );
    assert!(!rig.home().join("dangling").exists());
    assert_eq!(
        std::fs::read_link(rig.home().join("ok")).expect("read_link"),
        Path::new("good")
    );
}

#[test]
#[cfg(unix)]
fn given_metadata_is_applied_and_omitted_or_unspecified_metadata_is_not() {
    use std::os::unix::fs::PermissionsExt;

    let mut rig = Rig::accepted("s1", 0);
    let home = rig.home().to_path_buf();
    std::fs::write(home.join("replaced"), b"old").expect("seed");
    std::fs::set_permissions(
        home.join("replaced"),
        std::fs::Permissions::from_mode(0o754),
    )
    .expect("chmod");

    put_with(
        &mut rig,
        "f1",
        "given",
        b"x",
        &format!("prm={};mod=1700000000000000000", 0o640),
    );
    put(&mut rig, "f2", "fresh", b"x");
    put_with(&mut rig, "f3", "replaced", b"new", "");
    put_with(&mut rig, "f4", "unspecified", b"x", "prm=-1;mod=-1");
    put_with(&mut rig, "f5", "zero-mode", b"x", "prm=0");
    let _ = rig.replies();

    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());

    assert_eq!(mode_of(&home.join("given")), 0o640);
    assert_eq!(mtime_secs_of(&home.join("given")), 1_700_000_000);
    assert_eq!(
        mode_of(&home.join("fresh")),
        0o600,
        "a new file keeps the temporary file's mode"
    );
    assert_eq!(
        mode_of(&home.join("replaced")),
        0o754,
        "a replaced file keeps its mode"
    );
    assert_eq!(std::fs::read(home.join("replaced")).expect("read"), b"new");
    assert_eq!(
        mode_of(&home.join("unspecified")),
        0o600,
        "-1 means unspecified"
    );
    assert_ne!(mtime_secs_of(&home.join("unspecified")), 0);
    assert_eq!(
        mode_of(&home.join("zero-mode")),
        0,
        "a mode of zero is given, not omitted"
    );
}

#[test]
#[cfg(unix)]
fn setuid_and_setgid_are_never_set_and_sticky_is_kept() {
    // Only modes the client sends are tested here. That a replaced setuid
    // file does not pass the bit on is tested on the mode, in the crate's
    // metadata unit tests: a build sandbox (Nix's on Linux and on macOS)
    // refuses or drops setuid on a file the test would seed.
    let mut rig = Rig::accepted("s1", 0);
    let home = rig.home().to_path_buf();

    put_with(&mut rig, "f1", "setuid", b"x", &format!("prm={}", 0o4755));
    put_with(&mut rig, "f2", "setgid", b"x", &format!("prm={}", 0o2750));
    put_with(&mut rig, "f3", "all", b"x", &format!("prm={}", 0o7777));
    put_directory(&mut rig, "d1", "shared", &format!("prm={}", 0o3775));
    let _ = rig.replies();

    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());

    assert_eq!(mode_of(&home.join("setuid")), 0o755);
    assert_eq!(mode_of(&home.join("setgid")), 0o750);
    assert_eq!(mode_of(&home.join("all")), 0o1777, "sticky is kept");
    assert_eq!(mode_of(&home.join("shared")), 0o1775);
}

#[test]
#[cfg(unix)]
fn directory_metadata_is_applied_deepest_first() {
    use std::os::unix::fs::PermissionsExt;

    let mut rig = Rig::accepted("s1", 0);
    let home = rig.home().to_path_buf();
    // The parent ends up unsearchable, so its child can only be set before it.
    put_directory(&mut rig, "p", "p", "prm=384;mod=1600000000000000000");
    put_directory(
        &mut rig,
        "c",
        "p/c",
        &format!("prm={};mod=1500000000000000000", 0o750),
    );
    put_directory(&mut rig, "plain", "plain", "");
    let _ = rig.replies();
    let default_mode = mode_of(&home.join("plain"));

    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());

    // Restore search on the parent so the temporary home can be removed.
    let parent_mode = mode_of(&home.join("p"));
    std::fs::set_permissions(home.join("p"), std::fs::Permissions::from_mode(0o700))
        .expect("restore");
    assert_eq!(parent_mode, 0o600);
    assert_eq!(mode_of(&home.join("p").join("c")), 0o750);
    assert_eq!(mtime_secs_of(&home.join("p").join("c")), 1_500_000_000);
    assert_eq!(mtime_secs_of(&home.join("p")), 1_600_000_000);
    assert_eq!(
        mode_of(&home.join("plain")),
        default_mode,
        "a directory sent without metadata keeps its default"
    );
}

#[test]
#[cfg(unix)]
fn an_existing_directory_keeps_its_mode_and_time_whatever_the_entry_says() {
    use std::os::unix::fs::PermissionsExt;

    let mut rig = Rig::accepted("s1", 0);
    let home = rig.home().to_path_buf();
    std::fs::create_dir(home.join(".ssh")).expect("seed");
    std::fs::set_permissions(home.join(".ssh"), std::fs::Permissions::from_mode(0o700))
        .expect("chmod");
    let before = mtime_secs_of(&home.join(".ssh"));

    put_directory(
        &mut rig,
        "d1",
        ".ssh",
        &format!("prm={};mod=1500000000000000000", 0o777),
    );
    let _ = rig.replies();
    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());

    assert_eq!(mode_of(&home.join(".ssh")), 0o700);
    assert_eq!(mtime_secs_of(&home.join(".ssh")), before);
}

#[test]
#[cfg(unix)]
fn a_new_directory_gets_its_mode_and_time_and_so_does_one_made_on_the_way() {
    let mut rig = Rig::accepted("s1", 0);
    let home = rig.home().to_path_buf();
    // The deeper entry arrives first, so its parent is made on the way to it
    // and the parent's own entry then names a directory that is already there.
    put_directory(
        &mut rig,
        "c",
        "n/m/c",
        &format!("prm={};mod=1500000000000000000", 0o750),
    );
    put_directory(
        &mut rig,
        "m",
        "n/m",
        &format!("prm={};mod=1600000000000000000", 0o755),
    );
    let _ = rig.replies();

    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());

    assert_eq!(mode_of(&home.join("n/m/c")), 0o750);
    assert_eq!(mtime_secs_of(&home.join("n/m/c")), 1_500_000_000);
    assert_eq!(mode_of(&home.join("n/m")), 0o755);
    assert_eq!(mtime_secs_of(&home.join("n/m")), 1_600_000_000);
}

#[test]
#[cfg(unix)]
fn a_file_sent_into_an_existing_directory_lands_and_the_directory_is_unchanged() {
    use std::os::unix::fs::PermissionsExt;

    let mut rig = Rig::accepted("s1", 0);
    let home = rig.home().to_path_buf();
    std::fs::create_dir(home.join("keep")).expect("seed");
    std::fs::set_permissions(home.join("keep"), std::fs::Permissions::from_mode(0o750))
        .expect("chmod");

    put_directory(&mut rig, "d", "keep", &format!("prm={}", 0o777));
    put(&mut rig, "f", "keep/new.txt", b"hello");
    let _ = rig.replies();
    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());

    assert_eq!(
        std::fs::read(home.join("keep/new.txt")).expect("read"),
        b"hello"
    );
    assert_eq!(mode_of(&home.join("keep")), 0o750);
}

#[test]
#[cfg(unix)]
fn symlinks_are_not_chmodded_and_hard_links_leave_their_targets_metadata_alone() {
    let mut rig = Rig::accepted("s1", 0);
    let home = rig.home().to_path_buf();
    put_with(
        &mut rig,
        "t",
        "target",
        b"x",
        &format!("prm={};mod=1700000000000000000", 0o644),
    );
    rig.feed(&file_with(
        "s1",
        "sl",
        "sym",
        "ft=symlink;prm=0;mod=1500000000000000000",
    ));
    rig.feed(&end_data("s1", "sl", b"fid:t"));
    rig.feed(&file_with(
        "s1",
        "hl",
        "hard",
        "ft=link;prm=0;mod=1400000000000000000",
    ));
    rig.feed(&end_data("s1", "hl", b"fid:t"));
    let _ = rig.replies();

    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());

    assert_eq!(
        mode_of(&home.join("target")),
        0o644,
        "neither link's mode reaches the file"
    );
    assert_eq!(mtime_secs_of(&home.join("target")), 1_700_000_000);
    assert_eq!(
        mtime_secs_of(&home.join("sym")),
        1_500_000_000,
        "the symlink's own time is set, not its target's"
    );
    assert_eq!(mtime_secs_of(&home.join("hard")), 1_700_000_000);
}

#[test]
#[cfg(unix)]
fn no_log_line_from_links_and_metadata_carries_a_name_or_target() {
    let mut rig = Rig::accepted("s1", 0);
    let events = log_capture::capture(|| {
        put_directory(&mut rig, "DIRSECRET", "DIRNAME", "prm=448;mod=1");
        put_with(
            &mut rig,
            "FILESECRET",
            "DIRNAME/FILENAME",
            b"x",
            "prm=384;mod=1",
        );
        put_link(
            &mut rig,
            "HARDSECRET",
            "DIRNAME/HARDNAME",
            "link",
            "fid:FILESECRET",
        );
        put_link(
            &mut rig,
            "SYMSECRET",
            "DIRNAME/SYMNAME",
            "symlink",
            "path:TARGETNAME",
        );
        put_link(
            &mut rig,
            "BADSECRET",
            "DIRNAME/BADNAME",
            "link",
            "fid:UNKNOWNSECRET",
        );
        rig.feed("ac=finish;id=s1");
    });
    let home = rig.home().to_string_lossy().into_owned();
    assert_ne!(events.len(), 0);
    for (_, text) in &events {
        for secret in [
            "DIRSECRET",
            "DIRNAME",
            "FILESECRET",
            "FILENAME",
            "HARDSECRET",
            "HARDNAME",
            "SYMSECRET",
            "SYMNAME",
            "TARGETNAME",
            "BADSECRET",
            "BADNAME",
            "UNKNOWNSECRET",
            &home,
        ] {
            assert!(!text.contains(secret), "{secret} in log line {text:?}");
        }
    }
    assert!(log_capture::warnings(&events).is_empty(), "{events:?}");
}

// ── rsync: updating a file that already exists ──────────────────────────────

#[cfg(unix)]
mod rsync_send {
    use std::time::Duration;

    use freminal_terminal_emulator::terminal_handler::{
        InputHold,
        rsync::{DeltaGenerator, Progress, SignatureParser, SignatureWriter, default_block_size},
    };

    use super::*;

    /// `len` bytes that do not repeat, the same every time for one `seed`.
    fn noise(len: usize, seed: u64) -> Vec<u8> {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state.to_le_bytes()[3]
            })
            .collect()
    }

    /// The reply that announces a delta for file `fid`.
    fn rsync_started(fid: &str) -> Vec<u8> {
        format!(
            "\x1b]5113;ac=status;id=s1;fid={fid};st={};tt=rsync\x1b\\",
            b64("STARTED")
        )
        .into_bytes()
    }

    /// The `data` and `end_data` replies among `replies`: whether each ends
    /// the stream, and its decoded bytes.
    fn data_packets(replies: &[Vec<u8>]) -> Vec<(bool, Vec<u8>)> {
        replies
            .iter()
            .filter_map(|raw| {
                let text = String::from_utf8_lossy(raw);
                let body = text.strip_prefix("\x1b]5113;")?.strip_suffix("\x1b\\")?;
                let mut items = body.split(';');
                let end = match items.next()? {
                    "ac=data" => false,
                    "ac=end_data" => true,
                    _ => return None,
                };
                let payload = items.find_map(|item| item.strip_prefix("d="))?;
                Some((end, base64::decode(payload.as_bytes()).ok()?))
            })
            .collect()
    }

    /// The signature of `old`, as the client would receive it.
    fn signature_of(old: &[u8]) -> Vec<u8> {
        let mut writer = SignatureWriter::new(
            std::io::Cursor::new(old.to_vec()),
            default_block_size(u64::try_from(old.len()).unwrap_or(u64::MAX)),
        )
        .unwrap_or_else(|error| panic!("signature writer: {error}"));
        let mut out = Vec::new();
        loop {
            match writer.fill(&mut out, 1 << 20) {
                Ok(Progress::More) => {}
                Ok(Progress::Done) => return out,
                Err(error) => panic!("signature: {error}"),
            }
        }
    }

    /// The delta that turns the file `signature` describes into `new`.
    fn delta_against(signature: &[u8], new: &[u8]) -> Vec<u8> {
        let mut parser = SignatureParser::new();
        parser
            .feed(signature)
            .unwrap_or_else(|error| panic!("parse signature: {error}"));
        let parsed = parser
            .finish()
            .unwrap_or_else(|error| panic!("finish signature: {error}"));
        let mut generator = DeltaGenerator::new(parsed, std::io::Cursor::new(new.to_vec()))
            .unwrap_or_else(|error| panic!("delta generator: {error}"));
        let mut delta = Vec::new();
        loop {
            match generator.fill(&mut delta, 1 << 20) {
                Ok(Progress::More) => {}
                Ok(Progress::Done) => return delta,
                Err(error) => panic!("delta: {error}"),
            }
        }
    }

    /// The signature bytes carried by the packets of `replies`.
    fn received_signature(replies: &[Vec<u8>]) -> Vec<u8> {
        data_packets(replies)
            .into_iter()
            .flat_map(|(_, bytes)| bytes)
            .collect()
    }

    fn sz(len: usize) -> Option<u64> {
        u64::try_from(len).ok()
    }

    /// A session with `old` already at `name`, and file `f1` offered as a
    /// delta. Returns what the client heard in answer to the `file` command.
    fn begin(rig: &mut Rig, name: &str, old: &[u8], extra: &str) -> Vec<Vec<u8>> {
        std::fs::write(rig.home().join(name), old)
            .unwrap_or_else(|error| panic!("write the old file: {error}"));
        rig.feed(&file_with("s1", "f1", name, extra));
        rig.replies()
    }

    fn read(rig: &Rig, name: &str) -> Vec<u8> {
        std::fs::read(rig.home().join(name)).unwrap_or_else(|error| panic!("read {name}: {error}"))
    }

    fn edited(old: &[u8]) -> Vec<u8> {
        let mut new = old.to_vec();
        let middle = new.len() / 2;
        new[middle..middle + 100].fill(0xAA);
        new.extend_from_slice(b"a tail that was not there");
        new
    }

    #[test]
    fn an_existing_file_is_offered_as_a_delta_with_a_paced_signature_and_updated() {
        let old = noise(300_000, 1);
        let new = edited(&old);
        let mut rig = Rig::accepted("s1", 0);
        let before = {
            std::fs::write(rig.home().join("a.bin"), &old)
                .unwrap_or_else(|error| panic!("write: {error}"));
            inode_of(&rig.home().join("a.bin"))
        };
        rig.feed(&file_with("s1", "f1", "a.bin", "tt=rsync"));
        let replies = rig.replies();

        assert_eq!(replies[0], rsync_started("f1"));
        let packets = data_packets(&replies[1..]);
        assert_eq!(replies.len(), 1 + packets.len(), "nothing else was said");
        assert!(packets.len() > 1, "the signature spans several packets");
        assert!(packets.iter().all(|(_, bytes)| bytes.len() <= 4096));
        let (last, rest) = packets
            .split_last()
            .unwrap_or_else(|| panic!("no signature"));
        assert!(last.0, "the last packet is end_data");
        assert!(
            rest.iter().all(|(end, _)| !end),
            "no earlier packet ends it"
        );

        let delta = delta_against(&received_signature(&replies[1..]), &new);
        assert!(delta.len() < new.len() / 4, "the delta is small");
        stream(&mut rig, "s1", "f1", &delta);
        let heard = rig.replies();
        assert_eq!(
            heard.last(),
            Some(&status_bytes("s1", Some("f1"), "OK", sz(new.len())))
        );
        assert_eq!(
            read(&rig, "a.bin"),
            old,
            "the old file stays until the session finishes"
        );

        assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());
        assert_eq!(read(&rig, "a.bin"), new);
        assert_ne!(inode_of(&rig.home().join("a.bin")), before);
        assert_eq!(staged_names(rig.home()), Vec::<String>::new());
    }

    #[test]
    fn a_compressed_delta_updates_the_file_too() {
        let old = noise(200_000, 2);
        let new = edited(&old);
        let mut rig = Rig::accepted("s1", 0);
        let replies = begin(&mut rig, "z.bin", &old, "tt=rsync;zip=zlib");
        assert_eq!(replies[0], rsync_started("f1"));

        let delta = delta_against(&received_signature(&replies[1..]), &new);
        stream(&mut rig, "s1", "f1", &zlib(&delta));
        assert_eq!(
            rig.replies().last(),
            Some(&status_bytes("s1", Some("f1"), "OK", sz(new.len())))
        );
        assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());
        assert_eq!(read(&rig, "z.bin"), new);
    }

    #[test]
    fn a_file_with_no_usable_old_version_is_sent_whole() {
        let old = noise(70_000, 3);
        let new = noise(70_000, 4);
        for case in [
            "missing",
            "symlink",
            "two links",
            "not asked for",
            "directory",
        ] {
            let mut rig = Rig::accepted("s1", 0);
            let home = rig.home().to_path_buf();
            let mut extra = "tt=rsync";
            match case {
                "symlink" => {
                    std::fs::write(home.join("real"), &old)
                        .unwrap_or_else(|error| panic!("write: {error}"));
                    std::os::unix::fs::symlink(home.join("real"), home.join("t.bin"))
                        .unwrap_or_else(|error| panic!("symlink: {error}"));
                }
                "two links" => {
                    std::fs::write(home.join("real"), &old)
                        .unwrap_or_else(|error| panic!("write: {error}"));
                    std::fs::hard_link(home.join("real"), home.join("t.bin"))
                        .unwrap_or_else(|error| panic!("hard link: {error}"));
                }
                "not asked for" => {
                    std::fs::write(home.join("t.bin"), &old)
                        .unwrap_or_else(|error| panic!("write: {error}"));
                    extra = "";
                }
                "directory" => {
                    std::fs::create_dir(home.join("t.bin"))
                        .unwrap_or_else(|error| panic!("mkdir: {error}"));
                }
                _ => {}
            }
            if case == "directory" {
                // A directory is not a file to update; the destination is
                // refused as it always was, with no signature.
                rig.feed(&file_with("s1", "f1", "t.bin", extra));
                let heard = rig.replies();
                assert!(data_packets(&heard).is_empty(), "{case}");
                continue;
            }
            rig.feed(&file_with("s1", "f1", "t.bin", extra));
            assert_eq!(
                rig.replies(),
                vec![status_bytes("s1", Some("f1"), "STARTED", None)],
                "{case}: a plain STARTED and no signature"
            );
            stream(&mut rig, "s1", "f1", &new);
            assert_eq!(
                rig.replies().last(),
                Some(&status_bytes("s1", Some("f1"), "OK", sz(new.len()))),
                "{case}"
            );
            assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());
            assert_eq!(read(&rig, "t.bin"), new, "{case}");
        }
    }

    #[test]
    fn a_small_old_file_is_not_offered_as_a_delta_and_is_replaced_by_the_whole_file() {
        let old = noise(1024, 20);
        let new = noise(2048, 21);
        let mut rig = Rig::accepted("s1", 0);
        let replies = begin(&mut rig, "tiny.bin", &old, "tt=rsync");
        assert_eq!(
            replies,
            vec![status_bytes("s1", Some("f1"), "STARTED", None)],
            "a plain STARTED, no tt and no signature"
        );
        stream(&mut rig, "s1", "f1", &new);
        assert_eq!(
            rig.replies().last(),
            Some(&status_bytes("s1", Some("f1"), "OK", sz(new.len())))
        );
        assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());
        assert_eq!(read(&rig, "tiny.bin"), new);
    }

    #[test]
    fn a_delta_is_offered_for_exactly_the_smallest_size_and_not_one_byte_less() {
        let at = noise(64 * 1024, 22);
        let mut rig = Rig::accepted("s1", 0);
        let replies = begin(&mut rig, "at.bin", &at, "tt=rsync");
        assert_eq!(replies[0], rsync_started("f1"));
        assert_eq!(received_signature(&replies[1..]), signature_of(&at));

        let under = noise(64 * 1024 - 1, 23);
        let mut rig = Rig::accepted("s1", 0);
        let replies = begin(&mut rig, "under.bin", &under, "tt=rsync");
        assert_eq!(
            replies,
            vec![status_bytes("s1", Some("f1"), "STARTED", None)]
        );
    }

    #[test]
    fn a_client_that_asked_for_fewer_replies_is_sent_the_file_whole() {
        let old = noise(70_000, 5);
        let new = noise(60_000, 6);
        for q in [1_u8, 2] {
            let mut rig = Rig::accepted("s1", q);
            std::fs::write(rig.home().join("q.bin"), &old)
                .unwrap_or_else(|error| panic!("write: {error}"));
            rig.feed(&file_with("s1", "f1", "q.bin", "tt=rsync"));
            assert_eq!(rig.replies(), Vec::<Vec<u8>>::new(), "q={q}: no signature");
            // Whole bytes would fail as a delta; they are accepted as a file.
            stream(&mut rig, "s1", "f1", &new);
            assert_eq!(rig.replies(), Vec::<Vec<u8>>::new(), "q={q}: no error");
            assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());
            assert_eq!(read(&rig, "q.bin"), new, "q={q}");
        }
    }

    #[test]
    fn a_basis_that_changed_after_the_signature_fails_the_file_and_keeps_the_old_one() {
        let old = noise(80_000, 7);
        let new = edited(&old);
        for change in ["longer", "replaced", "removed"] {
            let mut rig = Rig::accepted("s1", 0);
            let replies = begin(&mut rig, "c.bin", &old, "tt=rsync");
            let delta = delta_against(&received_signature(&replies[1..]), &new);
            let path = rig.home().join("c.bin");
            let kept = match change {
                "longer" => {
                    let longer = noise(80_001, 8);
                    std::fs::write(&path, &longer).unwrap_or_else(|error| panic!("write: {error}"));
                    Some(longer)
                }
                "replaced" => {
                    let other = noise(80_000, 9);
                    std::fs::write(rig.home().join("other"), &other)
                        .unwrap_or_else(|error| panic!("write: {error}"));
                    std::fs::rename(rig.home().join("other"), &path)
                        .unwrap_or_else(|error| panic!("rename: {error}"));
                    Some(other)
                }
                _ => {
                    std::fs::remove_file(&path).unwrap_or_else(|error| panic!("remove: {error}"));
                    None
                }
            };
            stream(&mut rig, "s1", "f1", &delta);
            assert_eq!(
                rig.replies(),
                vec![status_bytes(
                    "s1",
                    Some("f1"),
                    "EIO:Failed to write to file",
                    None
                )],
                "{change}"
            );
            assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());
            assert_eq!(staged_names(rig.home()), Vec::<String>::new(), "{change}");
            match kept {
                Some(content) => assert_eq!(read(&rig, "c.bin"), content, "{change}"),
                None => assert!(!path.exists(), "{change}"),
            }
        }
    }

    /// A delta of `ops` copies of the whole old file, which asks for far more
    /// than the old file may be copied for.
    fn copy_everything_repeatedly(old_len: usize, ops: usize) -> Vec<u8> {
        let size = u64::try_from(old_len).unwrap_or(u64::MAX);
        let block = u64::from(default_block_size(size));
        let last = u32::try_from(size.div_ceil(block) - 1).unwrap_or(u32::MAX);
        let mut delta = Vec::new();
        for _ in 0..ops {
            delta.push(3);
            delta.extend_from_slice(&0_u64.to_le_bytes());
            delta.extend_from_slice(&last.to_le_bytes());
        }
        delta
    }

    #[test]
    fn a_delta_that_is_wrong_fails_that_file_with_einval_and_another_file_still_lands() {
        let old = noise(70_000, 10);
        let new = edited(&old);
        let block = u64::from(default_block_size(70_000));
        let beyond = 70_000_u64.div_ceil(block) + 5;
        for case in ["bad hash", "block out of range", "copies without bound"] {
            let mut rig = Rig::accepted("s1", 0);
            let replies = begin(&mut rig, "w.bin", &old, "tt=rsync");
            let signature = received_signature(&replies[1..]);
            let delta = match case {
                "bad hash" => {
                    let mut delta = delta_against(&signature, &new);
                    let last = delta.len() - 1;
                    delta[last] ^= 1;
                    delta
                }
                "block out of range" => {
                    let mut delta = vec![0];
                    delta.extend_from_slice(&beyond.to_le_bytes());
                    delta
                }
                _ => copy_everything_repeatedly(70_000, 1_500),
            };
            put(&mut rig, "f2", "fine.txt", b"still here");
            rig.replies();
            stream(&mut rig, "s1", "f1", &delta);
            // A packet that copies a lot of the old file is applied in steps.
            pump_until_flowing(&mut rig);
            let heard = rig.replies();
            assert_eq!(
                heard.last(),
                Some(&status_bytes(
                    "s1",
                    Some("f1"),
                    "EINVAL:Invalid delta",
                    None
                )),
                "{case}"
            );
            assert!(
                heard[..heard.len() - 1]
                    .iter()
                    .all(|raw| status_text(raw) == "PROGRESS"),
                "{case}: only progress comes before the error"
            );
            assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new(), "{case}");
            assert_eq!(read(&rig, "w.bin"), old, "{case}: the old file is kept");
            assert_eq!(read(&rig, "fine.txt"), b"still here", "{case}");
            assert_eq!(staged_names(rig.home()), Vec::<String>::new(), "{case}");
        }
    }

    #[test]
    fn a_signature_is_produced_only_as_fast_as_the_client_reads_it() {
        let old = noise(3 << 20, 11);
        let mut rig = Rig::with(FileTransferPolicy::Ask, 1);
        rig.accept("s1", 0);
        std::fs::write(rig.home().join("big.bin"), &old)
            .unwrap_or_else(|error| panic!("write: {error}"));
        rig.feed(&file_with("s1", "f1", "big.bin", "tt=rsync"));
        // A reply that follows the file is queued behind its signature.
        rig.feed(&file("s1", "f2", "next.txt"));

        assert_eq!(rig.rx.len(), 1, "the writer has room for one message");
        let heard = rig.replies();
        assert_eq!(heard[0], rsync_started("f1"));
        let packets = data_packets(&heard);
        assert!(packets.len() > 8, "a long signature: {}", packets.len());
        assert_eq!(heard.len(), packets.len() + 2);
        assert_eq!(
            heard.last(),
            Some(&status_bytes("s1", Some("f2"), "STARTED", None)),
            "the reply after the job comes after its end_data"
        );
        assert!(
            data_packets(&heard[heard.len() - 2..heard.len() - 1])[0].0,
            "and directly after the last packet"
        );
        assert_eq!(
            received_signature(&heard),
            signature_of(&old),
            "the stream is the signature of the file"
        );
    }

    #[test]
    fn the_signature_of_a_large_old_file_takes_several_pumps_and_is_still_exact() {
        // About 8 MiB: the signature itself is small, so only the work of
        // reading the file can make it take more than one pump.
        let old = noise(8 << 20, 14);
        let mut rig = Rig::asking();
        rig.accept("s1", 0);
        std::fs::write(rig.home().join("huge.bin"), &old)
            .unwrap_or_else(|error| panic!("write: {error}"));
        rig.feed(&file_with("s1", "f1", "huge.bin", "tt=rsync"));
        rig.feed(&file("s1", "f2", "next.txt"));

        let mut heard = Vec::new();
        let mut pumps = 0_usize;
        let mut yields = 0_usize;
        loop {
            let progress = rig.pump_once();
            pumps += 1;
            heard.extend(rig.drain());
            match progress {
                PacedProgress::Idle => break,
                PacedProgress::Yielded => yields += 1,
                PacedProgress::Blocked => {}
            }
            assert!(pumps < 200, "the signature never ends");
        }

        // The command that announced the file already pumped once or twice
        // before the count started, so not all eight megabytes are left.
        assert!(
            yields >= 4,
            "8 MiB of reading took {yields} yielding pumps of {pumps}"
        );
        assert_eq!(heard[0], rsync_started("f1"));
        assert_eq!(
            received_signature(&heard),
            signature_of(&old),
            "the stream is still the signature of the file"
        );
        assert_eq!(
            heard.last(),
            Some(&status_bytes("s1", Some("f2"), "STARTED", None)),
            "and what was queued behind it still follows it"
        );
    }

    #[test]
    fn a_cancel_stops_a_signature_after_the_one_packet_already_on_its_way() {
        let old = noise(1 << 20, 12);
        let total = signature_of(&old).len().div_ceil(4096);
        assert!(total > 3, "a signature of {total} packets");
        let mut rig = Rig::with(FileTransferPolicy::Ask, 1);
        rig.accept("s1", 0);
        std::fs::write(rig.home().join("c.bin"), &old)
            .unwrap_or_else(|error| panic!("write: {error}"));
        rig.feed(&file_with("s1", "f1", "c.bin", "tt=rsync"));
        rig.feed("ac=cancel;id=s1");

        let heard = rig.replies();
        assert_eq!(heard[0], rsync_started("f1"));
        // The writer took STARTED; the first packet was made and is waiting
        // for room, and the rest of the signature was never made.
        assert_eq!(data_packets(&heard).len(), 1);
        assert_eq!(
            heard
                .iter()
                .map(|raw| status_text_or_data(raw))
                .collect::<Vec<_>>(),
            ["STARTED", "data", "CANCELED"]
        );
        assert!(rig.state.handler.time_until_paced_retry().is_none());
    }

    #[test]
    fn a_cancel_stops_a_signature_that_is_half_sent() {
        let old = noise(1 << 20, 13);
        let total = signature_of(&old).len().div_ceil(4096);
        let mut rig = Rig::with(FileTransferPolicy::Ask, 1);
        rig.accept("s1", 0);
        std::fs::write(rig.home().join("c.bin"), &old)
            .unwrap_or_else(|error| panic!("write: {error}"));
        rig.feed(&file_with("s1", "f1", "c.bin", "tt=rsync"));
        assert_eq!(rig.drain(), vec![rsync_started("f1")]);
        assert_eq!(rig.pump_once(), PacedProgress::Blocked);
        rig.feed("ac=cancel;id=s1");

        let heard = rig.replies();
        assert_eq!(
            heard
                .iter()
                .map(|raw| status_text_or_data(raw))
                .collect::<Vec<_>>(),
            ["data", "data", "CANCELED"],
            "one packet written, one waiting for room, then nothing"
        );
        assert!(data_packets(&heard).len() < total);
    }

    /// `data` for a data packet, otherwise the status text.
    fn status_text_or_data(raw: &[u8]) -> String {
        if data_packets(&[raw.to_vec()]).is_empty() {
            status_text(raw)
        } else {
            "data".to_owned()
        }
    }

    // ── a delta applied a step at a time ────────────────────────────────────

    /// A session whose file `f1` is about to receive a delta that copies a
    /// large old file whole: applying it takes several steps.
    fn ready_to_copy_a_large_file() -> (Rig, Vec<u8>, Vec<u8>) {
        let old = noise(8 << 20, 14);
        let mut rig = Rig::accepted("s1", 0);
        let replies = begin(&mut rig, "large.bin", &old, "tt=rsync");
        let delta = delta_against(&received_signature(&replies[1..]), &old);
        assert!(delta.len() < 4096, "one packet");
        (rig, old, delta)
    }

    fn pump_until_flowing(rig: &mut Rig) -> usize {
        let mut pumps = 0;
        while rig.state.handler.file_transfer_hold() == InputHold::Held {
            rig.pump_once();
            pumps += 1;
            assert!(pumps < 200, "the packet is never finished");
        }
        pumps
    }

    #[test]
    fn a_large_delta_holds_the_output_after_it_and_resumes_it_in_order() {
        let (mut rig, old, delta) = ready_to_copy_a_large_file();
        rig.feed(&end_data("s1", "f1", &delta));

        assert_eq!(rig.state.handler.file_transfer_hold(), InputHold::Held);
        assert_eq!(
            rig.state.handler.time_until_paced_retry(),
            Some(Duration::ZERO),
            "the next step is due at once"
        );
        // A query that arrives meanwhile is read and kept, not answered.
        rig.feed_bytes(DA1);
        assert_eq!(rig.drain(), Vec::<Vec<u8>>::new());

        let pumps = pump_until_flowing(&mut rig);
        assert!(pumps >= 3, "the work took {pumps} steps");
        let heard = rig.drain();
        assert_eq!(heard.len(), 2, "{heard:?}");
        assert_eq!(
            heard[0],
            status_bytes("s1", Some("f1"), "OK", sz(old.len())),
            "the file's reply comes first"
        );
        assert!(
            heard[1].starts_with(b"\x1b[?"),
            "then the answer to the query"
        );
        assert!(rig.state.handler.time_until_paced_retry().is_none());

        assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());
        assert_eq!(read(&rig, "large.bin"), old);
    }

    #[test]
    fn a_send_session_counts_the_signature_it_reads_and_the_bytes_a_delta_writes_per_step() {
        /// A step copies a megabyte, and one more block at the most.
        const STEP_BOUND: u64 = (1 << 20) + 1024 * 1024;
        let (mut rig, old, delta) = ready_to_copy_a_large_file();
        let old_len = u64::try_from(old.len()).unwrap_or(u64::MAX);
        assert_eq!(
            rig.work(),
            old_len,
            "the old file was read once to make its signature"
        );

        // The command that carries the packet applies its first step, and the
        // pump that follows it applies the second.
        let before = rig.work();
        rig.feed(&end_data("s1", "f1", &delta));
        let command = rig.work() - before;
        assert!(command <= 2 * STEP_BOUND, "{command}");
        let mut steps = Vec::new();
        for _ in 0..200 {
            if rig.state.handler.file_transfer_hold() != InputHold::Held {
                break;
            }
            let before = rig.work();
            rig.pump_once();
            steps.push(rig.work() - before);
        }

        assert!(steps.iter().all(|&grown| grown <= STEP_BOUND), "{steps:?}");
        assert!(
            steps.iter().filter(|&&grown| grown > 0).count() >= 3,
            "the copy took several steps: {steps:?}"
        );
        assert!(command > 0, "the first steps ran with the command");
        assert_eq!(
            rig.work(),
            2 * old_len,
            "the delta copied the old file whole, once"
        );
    }

    /// The text of the cell at column `x` of row `y` of the visible screen.
    fn screen_text_at(rig: &Rig, y: usize, x: usize) -> String {
        let buffer = rig.state.handler.buffer();
        buffer
            .visible_rows(0)
            .get(y)
            .and_then(|row| row.cells().get(x))
            .map_or_else(|| " ".to_string(), |cell| cell.into_utf8(buffer.clusters()))
    }

    #[test]
    fn a_text_sizing_block_after_a_held_delta_lands_after_it() {
        let (mut rig, old, delta) = ready_to_copy_a_large_file();
        rig.state.set_win_size(20, 4, 8, 16);
        // One read: the packet that holds the output, then a 2x2 block and a
        // combining mark that must wait behind it.
        let one_read = format!(
            "\x1b]5113;{}\x1b\\\x1b]66;s=2;X\x07\u{0301}",
            end_data("s1", "f1", &delta)
        );
        rig.feed_bytes(one_read.as_bytes());

        assert_eq!(rig.state.handler.file_transfer_hold(), InputHold::Held);
        let held_cursor = rig.state.handler.buffer().cursor().pos;
        assert_eq!(
            (held_cursor.x, held_cursor.y),
            (0, 0),
            "the cursor has not moved while held"
        );
        for (y, x) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            assert_eq!(screen_text_at(&rig, y, x), " ", "({y}, {x}) while held");
        }

        pump_until_flowing(&mut rig);
        let _ = rig.drain();

        // The block is placed, the mark joined its text on both rows, and the
        // cursor is past the block.
        for y in 0..2 {
            assert_eq!(screen_text_at(&rig, y, 0), "X\u{0301}", "row {y}");
            assert_eq!(screen_text_at(&rig, y, 1), " ", "row {y}");
        }
        let pos = rig.state.handler.buffer().cursor().pos;
        assert_eq!((pos.x, pos.y), (2, 0), "the cursor is after the block");
        assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());
        assert_eq!(read(&rig, "large.bin"), old);
    }

    #[test]
    fn a_block_refused_while_held_still_recovers_table_room_when_it_is_resumed() {
        use freminal_common::buffer_states::cluster_table::{
            MAX_MULTICELL_TABLE_BYTES, MAX_MULTICELL_TEXT_BYTES,
        };

        let (mut rig, old, delta) = ready_to_copy_a_large_file();
        rig.state.set_win_size(20, 4, 8, 16);
        let block = |n: usize| {
            let text = format!("{n:04}{}", "x".repeat(MAX_MULTICELL_TEXT_BYTES - 4));
            format!("\x1b[H\x1b]66;w=1;{text}\x07")
        };
        // Fill the block-text budget with texts that overwrite one another, so
        // all but the last are unused.
        for n in 0..MAX_MULTICELL_TABLE_BYTES / MAX_MULTICELL_TEXT_BYTES {
            rig.feed_bytes(block(n).as_bytes());
        }
        assert_eq!(
            rig.state.handler.buffer().clusters().multicell_byte_len(),
            MAX_MULTICELL_TABLE_BYTES,
            "the budget is full before anything is held"
        );

        // One read: the packet that holds the output, then a block the full
        // budget turns away once it is acted on.
        let one_read = format!(
            "\x1b]5113;{}\x1b\\{}",
            end_data("s1", "f1", &delta),
            block(1000)
        );
        rig.feed_bytes(one_read.as_bytes());
        assert_eq!(rig.state.handler.file_transfer_hold(), InputHold::Held);

        pump_until_flowing(&mut rig);
        let _ = rig.drain();

        assert!(
            rig.state.handler.buffer().clusters().multicell_byte_len() < MAX_MULTICELL_TABLE_BYTES,
            "the resumed output's refusal was followed by a sweep"
        );
        assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());
        assert_eq!(read(&rig, "large.bin"), old);
    }

    #[test]
    fn rows_scrolled_by_output_that_waited_behind_a_packet_reach_the_reflow_log() {
        use freminal_terminal_emulator::reflow_log::ReflowSince;

        let (mut rig, _old, delta) = ready_to_copy_a_large_file();
        rig.state.set_win_size(20, 10, 8, 16);
        for n in 0..30 {
            rig.feed_bytes(format!("line {n:02}\r\n").as_bytes());
        }
        rig.feed_bytes(b"\x1b[10;1HSTATUS");
        let status = rig.state.handler.buffer().cursor_row_number();
        let (before, _) = rig.state.handler.reflow_snapshot();

        // One read: the packet that holds the output, then a scroll region
        // over every row but the status line, and three line feeds at its
        // bottom. They scroll rows into the scrollback and renumber the
        // status line, but only after the packet is applied.
        let one_read = format!(
            "\x1b]5113;{}\x1b\\\x1b[1;9r\x1b[9;1H\n\n\n",
            end_data("s1", "f1", &delta)
        );
        rig.feed_bytes(one_read.as_bytes());
        assert_eq!(rig.state.handler.file_transfer_hold(), InputHold::Held);
        assert_eq!(
            rig.state.handler.reflow_snapshot().0,
            before,
            "nothing has scrolled while the output waits"
        );

        pump_until_flowing(&mut rig);

        let (after, log) = rig.state.handler.reflow_snapshot();
        assert_eq!(after, before.next(), "the resumed output was recorded");
        let log = log.unwrap_or_else(|| panic!("the log holds the entry"));
        let ReflowSince::Stages(stages) = log.since(before) else {
            panic!("the entry chains onto the generation before it");
        };
        assert_eq!(stages.len(), 1);
        let followed = stages
            .iter()
            .try_fold((status, 2), |(row, col), stage| stage.map_cell(row, col));
        assert_eq!(
            followed,
            Some((status.saturating_add(3), 2)),
            "the status line moved up by the three lines that scrolled"
        );
    }

    #[test]
    fn the_output_loop_is_flagged_only_for_a_tmux_payload_or_an_outstanding_hold() {
        use freminal_terminal_emulator::terminal_handler::BatchAttention;

        let (mut rig, _old, delta) = ready_to_copy_a_large_file();
        rig.feed_bytes(b"plain text\r\n");
        assert_eq!(rig.state.handler.batch_attention(), BatchAttention::None);

        rig.feed_bytes(b"\x1bPtmux;\x1b\x1b[1m\x1b\\");
        assert_eq!(
            rig.state.handler.batch_attention(),
            BatchAttention::None,
            "the payload was processed and the flag cleared"
        );

        rig.feed(&end_data("s1", "f1", &delta));
        assert_eq!(rig.state.handler.file_transfer_hold(), InputHold::Held);
        assert_eq!(rig.state.handler.batch_attention(), BatchAttention::Needed);

        pump_until_flowing(&mut rig);
        rig.feed_bytes(b"plain text\r\n");
        assert_eq!(rig.state.handler.batch_attention(), BatchAttention::None);
    }

    #[test]
    fn a_cancel_that_arrives_while_a_packet_is_held_applies_after_it() {
        let (mut rig, old, delta) = ready_to_copy_a_large_file();
        rig.feed(&end_data("s1", "f1", &delta));
        assert_eq!(rig.state.handler.file_transfer_hold(), InputHold::Held);
        rig.feed("ac=cancel;id=s1");
        assert_eq!(rig.drain(), Vec::<Vec<u8>>::new(), "not acted on yet");

        pump_until_flowing(&mut rig);
        let heard = rig.replies();
        let mut statuses: Vec<String> = Vec::new();
        statuses.extend(heard.iter().map(|raw| status_text(raw)));
        assert_eq!(statuses.last().map(String::as_str), Some("CANCELED"));
        assert_eq!(read(&rig, "large.bin"), old, "nothing was committed");
        assert_eq!(staged_names(rig.home()), Vec::<String>::new());
    }

    #[test]
    fn a_read_that_waited_is_parsed_under_the_modes_the_output_before_it_set() {
        let (mut rig, _old, delta) = ready_to_copy_a_large_file();
        // One read: the packet, then S8C1T set inside a tmux payload (which
        // the outer parser never sees). The next read is a bare 0x9B DSR,
        // which is a CSI only once S8C1T is in force.
        let inner = "\x1b\x1b G";
        let read = format!(
            "\x1b]5113;{}\x1b\\\x1bPtmux;{inner}\x1b\\",
            end_data("s1", "f1", &delta)
        );
        rig.feed_bytes(read.as_bytes());
        assert_eq!(rig.state.handler.file_transfer_hold(), InputHold::Held);
        rig.feed_bytes(b"\x9b5n");
        assert_eq!(
            rig.drain(),
            Vec::<Vec<u8>>::new(),
            "nothing is answered yet"
        );

        pump_until_flowing(&mut rig);
        let heard = rig.drain();
        assert_eq!(
            heard.last(),
            Some(&b"\x9b0n".to_vec()),
            "the DSR was read as a CSI and answered in 8-bit framing: {heard:?}"
        );
    }

    #[test]
    fn a_session_that_ends_while_a_packet_is_held_releases_it_and_the_output_behind() {
        let (mut rig, old, delta) = ready_to_copy_a_large_file();
        rig.feed(&end_data("s1", "f1", &delta));
        assert_eq!(rig.state.handler.file_transfer_hold(), InputHold::Held);
        rig.feed_bytes(DA1);
        assert_eq!(rig.drain(), Vec::<Vec<u8>>::new());

        rig.set_policy(FileTransferPolicy::Refused);
        assert_eq!(rig.state.handler.file_transfer_hold(), InputHold::Flowing);
        assert_eq!(
            staged_names(rig.home()),
            Vec::<String>::new(),
            "the temporary file went with the session"
        );

        rig.pump_once();
        let heard = rig.replies();
        let texts: Vec<String> = heard
            .iter()
            .filter(|raw| raw.starts_with(b"\x1b]5113;"))
            .map(|raw| status_text(raw))
            .collect();
        assert_eq!(texts, [DISABLED]);
        assert!(
            heard.iter().any(|raw| raw.starts_with(b"\x1b[?")),
            "the query that waited is answered: {heard:?}"
        );
        assert_eq!(read(&rig, "large.bin"), old);
    }

    #[test]
    fn a_packet_inside_a_tmux_wrapper_holds_and_the_output_after_it_follows_in_order() {
        let (mut rig, old, delta) = ready_to_copy_a_large_file();
        // Inside the payload: the packet, a DA1 query, then S8C1T. After the
        // payload, in the same read: a DSR, which is answered in 8-bit framing
        // because S8C1T is in force by then.
        let inner = format!(
            "\x1b]5113;{}\x1b\\\x1b[c\x1b G",
            end_data("s1", "f1", &delta)
        );
        let wrapped = format!(
            "\x1bPtmux;{}\x1b\\\x1b[5n",
            inner.replace('\x1b', "\x1b\x1b")
        );
        rig.feed_bytes(wrapped.as_bytes());

        assert_eq!(
            rig.state.handler.file_transfer_hold(),
            InputHold::Held,
            "a payload holds like any other output"
        );
        assert_eq!(
            rig.state.handler.time_until_paced_retry(),
            Some(Duration::ZERO)
        );
        assert_eq!(rig.drain(), Vec::<Vec<u8>>::new(), "nothing after it yet");
        // A later read, waiting too.
        rig.feed_bytes(b"\x9b5n");
        assert_eq!(rig.drain(), Vec::<Vec<u8>>::new());

        let pumps = pump_until_flowing(&mut rig);
        assert!(pumps >= 3, "the work took {pumps} steps");
        let heard: Vec<Vec<u8>> = rig
            .drain()
            .into_iter()
            .filter(|raw| !raw.windows(4).any(|window| window == b"5113"))
            .collect();
        assert_eq!(heard.len(), 3, "{heard:?}");
        assert!(
            heard[0].starts_with(b"\x1b[?") && heard[0].ends_with(b"c"),
            "the query inside the payload, in 7-bit framing: {:?}",
            heard[0]
        );
        assert_eq!(heard[1], b"\x9b0n", "after the payload, 8-bit framing");
        assert_eq!(
            heard[2], b"\x9b0n",
            "the later raw read is a CSI: S8C1T set in the payload is in force"
        );
        assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());
        assert_eq!(read(&rig, "large.bin"), old);
    }

    #[test]
    fn vt52_entered_inside_a_payload_after_a_held_packet_governs_a_later_read() {
        let (mut rig, _old, delta) = ready_to_copy_a_large_file();
        let inner = format!("\x1b]5113;{}\x1b\\\x1b[?2l", end_data("s1", "f1", &delta));
        let wrapped = format!("\x1bPtmux;{}\x1b\\", inner.replace('\x1b', "\x1b\x1b"));
        rig.feed_bytes(wrapped.as_bytes());
        assert_eq!(rig.state.handler.file_transfer_hold(), InputHold::Held);
        // VT52 direct cursor address: row 2, column 5.
        rig.feed_bytes(b"\x1bY\"%");

        pump_until_flowing(&mut rig);
        let cursor = rig.state.handler.cursor_pos();
        assert_eq!((cursor.x, cursor.y), (5, 2));
    }

    #[test]
    fn a_small_delta_holds_nothing() {
        let old = noise(70_000, 15);
        let new = edited(&old);
        let mut rig = Rig::accepted("s1", 0);
        let replies = begin(&mut rig, "s.bin", &old, "tt=rsync");
        let delta = delta_against(&received_signature(&replies[1..]), &new);
        rig.feed(&end_data("s1", "f1", &delta));
        assert_eq!(rig.state.handler.file_transfer_hold(), InputHold::Flowing);
        assert!(rig.state.handler.time_until_paced_retry().is_none());
    }
}

// ── receive sessions: the listing ───────────────────────────────────────────

#[cfg(unix)]
mod listing {
    use std::{
        fs,
        os::unix::fs::{MetadataExt, PermissionsExt, symlink},
        path::PathBuf,
        time::{Duration, UNIX_EPOCH},
    };

    use freminal_common::buffer_states::{
        consent::RequestedPath, file_transfer::MAX_FT_PATH_BYTES,
    };

    use super::*;

    const TOO_MANY_FILES: &str = "EINVAL:Too many files";

    /// Whether `raw` is one `file` entry of a listing.
    fn is_entry(raw: &[u8]) -> bool {
        raw.starts_with(b"\x1b]5113;ac=file;")
    }

    fn text(raw: &[u8]) -> String {
        String::from_utf8_lossy(raw).into_owned()
    }

    /// The `key=value` pairs of one reply.
    fn pairs(raw: &[u8]) -> Vec<(String, String)> {
        let reply = text(raw);
        let body = reply
            .strip_prefix("\x1b]5113;")
            .and_then(|rest| rest.strip_suffix("\x1b\\"))
            .unwrap_or_else(|| panic!("not a 7-bit OSC 5113 reply: {reply:?}"));
        body.split(';')
            .filter_map(|item| item.split_once('='))
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect()
    }

    /// The decoded value of base64 key `key`.
    fn decoded(raw: &[u8], key: &str) -> Option<String> {
        let (_, value) = pairs(raw).into_iter().find(|(k, _)| k == key)?;
        let bytes = base64::decode(value.as_bytes()).unwrap_or_else(|_| panic!("{key} base64"));
        Some(String::from_utf8(bytes).unwrap_or_else(|_| panic!("{key} UTF-8")))
    }

    /// What a listing entry must read as. Every field the client sees.
    struct Expect {
        fid: &'static str,
        st: usize,
        pr: Option<usize>,
        name: String,
        sz: u64,
        mtime: i64,
        prm: u32,
        ft: Option<&'static str>,
        d: Option<usize>,
    }

    impl Expect {
        /// The exact reply for session `id`: the keys in the order the
        /// serializer writes them, base64 unpadded.
        fn wire(&self, id: &str) -> String {
            let pr = self.pr.map_or_else(String::new, |pr| format!(";pr={pr}"));
            let ft = self.ft.map_or_else(String::new, |ft| format!(";ft={ft}"));
            let d = self
                .d
                .map_or_else(String::new, |d| format!(";d={}", b64(&d.to_string())));
            format!(
                "\x1b]5113;ac=file;id={id};fid={};st={}{pr};n={};sz={};mod={};prm={}{ft}{d}\x1b\\",
                self.fid,
                b64(&self.st.to_string()),
                b64(&self.name),
                self.sz,
                self.mtime,
                self.prm,
            )
        }
    }

    /// The closing reply: `OK` with the home directory.
    fn done(id: &str, home: &Path) -> String {
        format!(
            "\x1b]5113;ac=status;id={id};st={};n={}\x1b\\",
            b64("OK"),
            b64(home.to_str().unwrap_or_else(|| panic!("UTF-8 home")))
        )
    }

    fn status(id: &str, fid: Option<&str>, st: &str) -> String {
        text(&status_bytes(id, fid, st, None))
    }

    fn lstat_nanos(path: &Path) -> i64 {
        let metadata = fs::symlink_metadata(path).unwrap_or_else(|error| panic!("lstat: {error}"));
        metadata.mtime() * 1_000_000_000 + metadata.mtime_nsec()
    }

    fn lstat_size(path: &Path) -> u64 {
        fs::symlink_metadata(path)
            .unwrap_or_else(|error| panic!("lstat: {error}"))
            .len()
    }

    fn lstat_mode(path: &Path) -> u32 {
        fs::symlink_metadata(path)
            .unwrap_or_else(|error| panic!("lstat: {error}"))
            .mode()
            & 0o7777
    }

    /// Set `path`'s modification time to `secs` after the epoch, and return it
    /// in nanoseconds.
    fn set_mtime(path: &Path, secs: u64) -> i64 {
        fs::File::open(path)
            .unwrap_or_else(|error| panic!("open: {error}"))
            .set_modified(UNIX_EPOCH + Duration::from_secs(secs))
            .unwrap_or_else(|error| panic!("set mtime: {error}"));
        i64::try_from(secs).unwrap_or_else(|error| panic!("small: {error}")) * 1_000_000_000
    }

    fn write_file(path: &Path, content: &[u8]) {
        fs::write(path, content).unwrap_or_else(|error| panic!("write file: {error}"));
    }

    fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .unwrap_or_else(|error| panic!("chmod: {error}"));
    }

    /// Start receive session `id` for `paths` (client ids `f1`, `f2`, ...) and
    /// let the user agree. Nothing is read from the writer.
    fn start(rig: &mut Rig, id: &str, q: u8, paths: &[&str]) {
        rig.feed(&receive(id, &paths.len().to_string(), q));
        for (n, path) in paths.iter().enumerate() {
            rig.feed(&file(id, &format!("f{}", n + 1), path));
        }
        let ids = rig.requested_ids();
        rig.answer(ids[0], ConsentDecision::Allowed);
    }

    /// Run a receive session to the end and return every reply as text.
    fn listing(rig: &mut Rig, id: &str, q: u8, paths: &[&str]) -> Vec<String> {
        start(rig, id, q, paths);
        rig.replies().iter().map(|raw| text(raw)).collect()
    }

    /// A directory `home/name` holding `count` empty files `f000`, `f001`, ...
    fn directory_of(home: &Path, name: &str, count: usize) -> PathBuf {
        let top = home.join(name);
        fs::create_dir(&top).unwrap_or_else(|error| panic!("dir: {error}"));
        for n in 0..count {
            fs::write(top.join(format!("f{n:03}")), b"")
                .unwrap_or_else(|error| panic!("file: {error}"));
        }
        top
    }

    // ── what is listed ──────────────────────────────────────────────────────

    /// The modification times the tree's files and directories were given, in
    /// nanoseconds.
    struct TreeTimes {
        file: i64,
        empty: i64,
        inner: i64,
        sub: i64,
        top: i64,
    }

    /// `top` with directories, a regular and an empty file, a hard link, and a
    /// relative, an absolute and a directory symlink.
    fn build_tree(top: &Path) -> TreeTimes {
        fs::create_dir_all(top.join("sub")).unwrap_or_else(|error| panic!("dirs: {error}"));
        write_file(&top.join("a.txt"), b"hello");
        write_file(&top.join("empty"), b"");
        write_file(&top.join("sub/inner.txt"), b"x");
        let link = |target: &Path, name: &str| {
            symlink(target, top.join(name)).unwrap_or_else(|error| panic!("symlink: {error}"));
        };
        link(Path::new("a.txt"), "rel-link");
        link(&top.join("a.txt"), "abs-link");
        link(Path::new("sub"), "dir-link");
        fs::hard_link(top.join("a.txt"), top.join("hard"))
            .unwrap_or_else(|error| panic!("hard link: {error}"));
        set_mode(&top.join("a.txt"), 0o640);
        set_mode(&top.join("empty"), 0o600);
        set_mode(&top.join("sub/inner.txt"), 0o644);
        set_mode(&top.join("sub"), 0o700);
        set_mode(top, 0o750);
        // Directories last: making entries inside one changes its time.
        TreeTimes {
            file: set_mtime(&top.join("a.txt"), 1_700_000_001),
            empty: set_mtime(&top.join("empty"), 1_700_000_002),
            inner: set_mtime(&top.join("sub/inner.txt"), 1_700_000_003),
            sub: set_mtime(&top.join("sub"), 1_700_000_004),
            top: set_mtime(top, 1_700_000_005),
        }
    }

    /// What the listing of [`build_tree`]'s `home/tree` must say, entry by
    /// entry: sorted by name, depth first.
    fn tree_entries(home: &Path, times: &TreeTimes) -> Vec<Expect> {
        let top = home.join("tree");
        let name = |tail: &str| format!("{}/tree{tail}", home.display());
        let symlink_entry = |st: usize, tail: &str, sz: u64, d: usize| {
            let path = top.join(tail.trim_start_matches('/'));
            Expect {
                fid: "f1",
                st,
                pr: Some(0),
                name: name(tail),
                sz,
                mtime: lstat_nanos(&path),
                prm: lstat_mode(&path),
                ft: Some("symlink"),
                d: Some(d),
            }
        };
        let plain = |st: usize, pr: usize, tail: &str, sz: u64, mtime: i64, prm: u32| Expect {
            fid: "f1",
            st,
            pr: Some(pr),
            name: name(tail),
            sz,
            mtime,
            prm,
            ft: None,
            d: None,
        };
        let directory = |st: usize, pr: Option<usize>, tail: &str, mtime: i64, prm: u32| Expect {
            pr,
            ft: Some("directory"),
            // A directory's own `st_size`, which depends on the filesystem.
            ..plain(
                st,
                0,
                tail,
                lstat_size(&top.join(tail.trim_start_matches('/'))),
                mtime,
                prm,
            )
        };
        let hard = Expect {
            ft: Some("link"),
            d: Some(1),
            ..plain(5, 0, "/hard", 5, times.file, 0o640)
        };
        vec![
            directory(0, None, "", times.top, 0o750),
            plain(1, 0, "/a.txt", 5, times.file, 0o640),
            symlink_entry(
                2,
                "/abs-link",
                u64::try_from(top.join("a.txt").as_os_str().len()).unwrap_or(0),
                1,
            ),
            symlink_entry(3, "/dir-link", 3, 7),
            plain(4, 0, "/empty", 0, times.empty, 0o600),
            hard,
            symlink_entry(6, "/rel-link", 5, 1),
            directory(7, Some(0), "/sub", times.sub, 0o700),
            plain(8, 7, "/sub/inner.txt", 1, times.inner, 0o644),
        ]
    }

    #[test]
    fn a_tree_is_listed_with_exact_ids_parents_metadata_and_link_targets() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        let times = build_tree(&home.join("tree"));

        let got = listing(&mut rig, "r1", 0, &["~/tree"]);

        let mut expected = vec![status("r1", None, "OK")];
        expected.extend(
            tree_entries(&home, &times)
                .iter()
                .map(|entry| entry.wire("r1")),
        );
        expected.push(done("r1", &home));
        assert_eq!(got, expected);
    }

    #[test]
    fn a_requested_symlink_is_listed_as_a_symlink_and_never_followed() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        fs::create_dir(home.join("real")).unwrap_or_else(|error| panic!("dir: {error}"));
        fs::write(home.join("real/inside"), b"x").unwrap_or_else(|error| panic!("file: {error}"));
        symlink("real", home.join("link")).unwrap_or_else(|error| panic!("symlink: {error}"));

        let got = listing(&mut rig, "r1", 0, &["~/link"]);

        let entry = Expect {
            fid: "f1",
            st: 0,
            pr: None,
            name: format!("{}/link", home.display()),
            sz: 4,
            mtime: lstat_nanos(&home.join("link")),
            prm: lstat_mode(&home.join("link")),
            ft: Some("symlink"),
            d: None,
        };
        assert_eq!(
            got,
            [
                status("r1", None, "OK"),
                entry.wire("r1"),
                done("r1", &home)
            ],
            "one symlink entry, no target id (the target is not listed), nothing below it"
        );
    }

    #[test]
    fn requesting_home_lists_it_with_no_parent_and_ends_with_it() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();

        let got = listing(&mut rig, "r1", 0, &["~"]);

        let entry = Expect {
            fid: "f1",
            st: 0,
            pr: None,
            name: home.to_str().unwrap_or_else(|| panic!("UTF-8")).to_owned(),
            sz: lstat_size(&home),
            mtime: lstat_nanos(&home),
            prm: lstat_mode(&home),
            ft: Some("directory"),
            d: None,
        };
        assert_eq!(
            got,
            [
                status("r1", None, "OK"),
                entry.wire("r1"),
                done("r1", &home)
            ]
        );
    }

    #[test]
    fn each_request_keeps_its_client_id_and_ids_run_on_across_requests() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        fs::create_dir(home.join("one")).unwrap_or_else(|error| panic!("dir: {error}"));
        fs::write(home.join("one/a"), b"1").unwrap_or_else(|error| panic!("file: {error}"));
        fs::write(home.join("two"), b"22").unwrap_or_else(|error| panic!("file: {error}"));

        let replies = listing(&mut rig, "r1", 0, &["~/one", "~/two"]);
        let entries: Vec<&String> = replies.iter().filter(|r| is_entry(r.as_bytes())).collect();

        let seen: Vec<(Option<String>, Option<String>, Option<String>)> = entries
            .iter()
            .map(|reply| {
                let find = |key: &str| {
                    pairs(reply.as_bytes())
                        .into_iter()
                        .find(|(k, _)| k == key)
                        .map(|(_, v)| v)
                };
                (find("fid"), decoded(reply.as_bytes(), "st"), find("pr"))
            })
            .collect();
        assert_eq!(
            seen,
            [
                (Some("f1".into()), Some("0".into()), None),
                (Some("f1".into()), Some("1".into()), Some("0".into())),
                (Some("f2".into()), Some("2".into()), None),
            ]
        );
    }

    // ── requests that cannot be listed ──────────────────────────────────────

    #[test]
    fn a_missing_request_gets_enoent_with_its_fid_before_any_entry() {
        for q in 0..=2_u8 {
            let mut rig = Rig::asking();
            let home = rig.home().to_path_buf();
            let dir = directory_of(&home, "d", 1);

            let got = listing(&mut rig, "r1", q, &["~/nope", "~/d"]);

            let entry = |st: usize, pr: Option<usize>, name: String, path: &Path, ft| Expect {
                fid: "f2",
                st,
                pr,
                name,
                sz: lstat_size(path),
                mtime: lstat_nanos(path),
                prm: lstat_mode(path),
                ft,
                d: None,
            };
            let mut expected = Vec::new();
            if q == 0 {
                expected.push(status("r1", None, "OK"));
            }
            if q < 2 {
                expected.push(status("r1", Some("f1"), NOT_FOUND));
            }
            expected.push(
                entry(
                    0,
                    None,
                    dir.to_str().unwrap_or_else(|| panic!("UTF-8")).to_owned(),
                    &dir,
                    Some("directory"),
                )
                .wire("r1"),
            );
            expected.push(
                entry(
                    1,
                    Some(0),
                    format!("{}/f000", dir.display()),
                    &dir.join("f000"),
                    None,
                )
                .wire("r1"),
            );
            expected.push(done("r1", &home));
            assert_eq!(got, expected, "q={q}: the listing is data, errors obey q");
        }
    }

    #[test]
    fn a_refused_prefix_or_an_unusable_name_is_enoent_like_a_missing_file() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        fs::write(home.join("ok"), b"x").unwrap_or_else(|error| panic!("file: {error}"));
        rig.feed(&receive("r1", "5", 0));
        rig.feed(&file("r1", "f1", "/proc/self"));
        rig.feed(&file("r1", "f2", "/proc"));
        rig.feed(&file("r1", "f3", "/dev/zero"));
        rig.feed("ac=file;id=r1;fid=f4;n=!!!!");
        rig.feed(&file("r1", "f5", "~/ok"));
        let ids = rig.requested_ids();
        rig.answer(ids[0], ConsentDecision::Allowed);

        let got: Vec<String> = rig.replies().iter().map(|raw| text(raw)).collect();

        let mut expected = vec![status("r1", None, "OK")];
        for fid in ["f1", "f2", "f3", "f4"] {
            expected.push(status("r1", Some(fid), NOT_FOUND));
        }
        assert_eq!(&got[..5], &expected[..], "every failure is the same reply");
        assert_eq!(got.len(), 7, "{got:?}");
        assert_eq!(
            decoded(got[5].as_bytes(), "n"),
            Some(format!("{}/ok", home.display()))
        );
        assert_eq!(got[6], done("r1", &home));
    }

    // ── the caps ────────────────────────────────────────────────────────────

    #[test]
    fn the_entry_cap_sends_what_was_gathered_then_an_error_and_no_ok() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        directory_of(&home, "d", 10);
        rig.state
            .handler
            .set_file_transfer_listing_limits(5, usize::MAX);

        let got = listing(&mut rig, "r1", 0, &["~/d"]);

        let kinds: Vec<bool> = got.iter().map(|reply| is_entry(reply.as_bytes())).collect();
        assert_eq!(
            kinds,
            [false, true, true, true, true, true, false],
            "{got:?}"
        );
        assert_eq!(got[0], status("r1", None, "OK"));
        assert_eq!(
            got[6],
            status("r1", None, TOO_MANY_FILES),
            "an error closes the listing, not OK"
        );
        let names: Vec<Option<String>> = got[1..6]
            .iter()
            .map(|reply| decoded(reply.as_bytes(), "n"))
            .collect();
        assert_eq!(
            names[0],
            Some(
                home.join("d")
                    .to_str()
                    .unwrap_or_else(|| panic!("UTF-8"))
                    .to_owned()
            )
        );
        let children: Vec<&Option<String>> = names[1..].iter().collect();
        assert!(
            children.windows(2).all(|pair| pair[0] < pair[1]),
            "the names that were held are sent in order: {children:?}"
        );
    }

    #[test]
    fn a_listing_exactly_at_the_entry_cap_is_complete() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        directory_of(&home, "d", 4);
        rig.state
            .handler
            .set_file_transfer_listing_limits(5, usize::MAX);

        let got = listing(&mut rig, "r1", 0, &["~/d"]);

        assert_eq!(got.iter().filter(|r| is_entry(r.as_bytes())).count(), 5);
        assert_eq!(got.last(), Some(&done("r1", &home)), "five fit in five");
    }

    #[test]
    fn the_error_that_ends_a_capped_listing_obeys_quiet_but_the_entries_do_not() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        directory_of(&home, "d", 10);
        rig.state
            .handler
            .set_file_transfer_listing_limits(3, usize::MAX);

        let got = listing(&mut rig, "r1", 2, &["~/d"]);

        assert_eq!(got.len(), 3, "{got:?}");
        assert!(got.iter().all(|reply| is_entry(reply.as_bytes())));
    }

    #[test]
    fn the_listing_byte_budget_stops_the_listing_one_byte_past_it() {
        // Each entry is charged its path bytes plus a fixed cost for its
        // record. `d` and two of its files fit; the third file does not.
        let cost = usize::try_from(
            freminal_terminal_emulator::terminal_handler::TerminalHandler::file_transfer_listing_entry_cost(),
        )
            .unwrap_or_else(|error| panic!("small: {error}"));
        let home_len = |rig: &Rig| rig.home().as_os_str().len();
        let (dir_len, file_len) = {
            let rig = Rig::asking();
            let dir = home_len(&rig) + "/d".len();
            (dir, dir + "/f000".len())
        };
        // The slots of the three names stay charged until the directory is
        // done (see `buffered_name_slot_bytes`), and when the second file is
        // listed the third name's text is still waiting.
        let slot = std::mem::size_of::<std::ffi::OsString>();
        let exact = dir_len + 2 * file_len + 3 * cost + 3 * slot + "f000".len();
        let all = exact + file_len + cost;

        for (limit, entries, closes_with_error) in [(exact, 3, true), (all, 4, false)] {
            let mut rig = Rig::asking();
            let home = rig.home().to_path_buf();
            directory_of(&home, "d", 3);
            rig.state
                .handler
                .set_file_transfer_listing_limits(usize::MAX, limit);

            let got = listing(&mut rig, "r1", 0, &["~/d"]);

            assert_eq!(
                got.iter().filter(|r| is_entry(r.as_bytes())).count(),
                entries,
                "limit {limit}"
            );
            let last = got.last().unwrap_or_else(|| panic!("a closing reply"));
            if closes_with_error {
                assert_eq!(last, &status("r1", None, TOO_MANY_FILES));
            } else {
                assert_eq!(last, &done("r1", &home), "all of it fits exactly");
            }
        }
    }

    #[test]
    fn the_listing_byte_budget_is_shared_by_the_sessions_of_a_pane_and_given_back_when_one_ends() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        directory_of(&home, "a", 2);
        directory_of(&home, "b", 2);
        // Each entry is charged its path bytes plus a fixed cost for its
        // record. A directory of two files is three entries, and so is either
        // of the two directories here.
        let cost = usize::try_from(
            freminal_terminal_emulator::terminal_handler::TerminalHandler::file_transfer_listing_entry_cost(),
        )
            .unwrap_or_else(|error| panic!("small: {error}"));
        let dir_len = home.as_os_str().len() + "/a".len();
        let file_len = dir_len + "/f000".len();
        // The slots of a directory's two names stay charged until it is done.
        let slot = std::mem::size_of::<std::ffi::OsString>();
        let whole = dir_len + 2 * file_len + 3 * cost + 2 * slot;
        // Room for one whole listing, and then for a directory and one file.
        rig.state.handler.set_file_transfer_listing_limits(
            usize::MAX,
            whole + dir_len + file_len + 2 * cost + 2 * slot,
        );

        let first = listing(&mut rig, "r1", 0, &["~/a"]);
        assert_eq!(first.iter().filter(|r| is_entry(r.as_bytes())).count(), 3);
        assert_eq!(first.last(), Some(&done("r1", &home)));

        // The first session's listing is still held, so the second gets only
        // what is left of the pane's room.
        let second = listing(&mut rig, "r2", 0, &["~/b"]);
        assert_eq!(second.iter().filter(|r| is_entry(r.as_bytes())).count(), 2);
        assert_eq!(second.last(), Some(&status("r2", None, TOO_MANY_FILES)));

        // Ending the first session gives its room back: a third listing as
        // large as the first fits again.
        rig.feed("ac=cancel;id=r1");
        let _ = rig.replies();
        let third = listing(&mut rig, "r3", 0, &["~/a"]);
        assert_eq!(third.iter().filter(|r| is_entry(r.as_bytes())).count(), 3);
        assert_eq!(third.last(), Some(&done("r3", &home)));
    }

    // ── pacing ──────────────────────────────────────────────────────────────

    #[test]
    fn a_large_tree_is_walked_over_several_turns_before_its_first_entry() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        directory_of(&home, "big", 1300);
        start(&mut rig, "r1", 0, &["~/big"]);

        let mut early = Vec::new();
        let mut yields = 0_u32;
        loop {
            let progress = rig.pump_once();
            let got = rig.drain();
            let reached_entries = got.iter().any(|raw| is_entry(raw));
            early.extend(got);
            if reached_entries {
                break;
            }
            assert_eq!(progress, PacedProgress::Yielded, "walking, not stalled");
            yields += 1;
            assert!(yields < 100, "never reaches its entries");
        }
        early.extend(rig.replies());

        assert!(
            yields >= 4,
            "2,600 filesystem calls took only {yields} turns"
        );
        assert_eq!(text(&early[0]), status("r1", None, "OK"));
        let ids: Vec<Option<String>> = early
            .iter()
            .filter(|raw| is_entry(raw))
            .map(|raw| decoded(raw, "st"))
            .collect();
        let expected: Vec<Option<String>> = (0..=1300).map(|n| Some(n.to_string())).collect();
        assert_eq!(ids, expected, "every entry once, in order");
        assert_eq!(
            text(early.last().unwrap_or_else(|| panic!("a reply"))),
            done("r1", &home)
        );
    }

    #[test]
    fn a_stalled_writer_holds_the_listing_back_without_dropping_any_of_it() {
        // Room for two messages in the writer's queue.
        let mut rig = Rig::with(FileTransferPolicy::Ask, 2);
        let home = rig.home().to_path_buf();
        directory_of(&home, "d", 20);
        start(&mut rig, "r1", 0, &["~/d"]);

        let mut progress = rig.pump_once();
        for _ in 0..8 {
            if progress != PacedProgress::Yielded {
                break;
            }
            progress = rig.pump_once();
        }
        assert_eq!(progress, PacedProgress::Blocked);
        assert_eq!(rig.rx.len(), 2, "no more than the queue holds");
        assert_eq!(rig.state.handler.dropped_replies(), 0);

        let got = rig.replies();

        let entries: Vec<Option<String>> = got
            .iter()
            .filter(|raw| is_entry(raw))
            .map(|raw| decoded(raw, "st"))
            .collect();
        let expected: Vec<Option<String>> = (0..=20).map(|n| Some(n.to_string())).collect();
        assert_eq!(entries, expected, "all 21 entries, in order");
        assert_eq!(text(&got[0]), status("r1", None, "OK"));
        assert_eq!(
            text(got.last().unwrap_or_else(|| panic!("a reply"))),
            done("r1", &home)
        );
        assert_eq!(rig.state.handler.dropped_replies(), 0);
    }

    #[test]
    fn cancelling_while_a_listing_is_being_walked_drops_the_rest_of_it() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        directory_of(&home, "big", 1300);
        start(&mut rig, "r1", 0, &["~/big"]);
        let _ = rig.pump_once();
        let mut got = rig.drain();

        rig.feed("ac=cancel;id=r1");
        got.extend(rig.replies());

        assert!(
            got.iter().all(|raw| !is_entry(raw)),
            "no entry was sent before the cancel"
        );
        assert_eq!(
            text(got.last().unwrap_or_else(|| panic!("a reply"))),
            status("r1", None, "CANCELED")
        );
        assert_eq!(rig.replies().len(), 0, "and nothing follows");
    }

    #[test]
    fn a_bypassed_receive_is_listed_without_asking() {
        let mut rig = Rig::asking_with_password("hunter2");
        let home = rig.home().to_path_buf();
        fs::write(home.join("a"), b"x").unwrap_or_else(|error| panic!("file: {error}"));

        rig.feed(&format!(
            "ac=receive;id=r1;sz=1;pw={}",
            pw_for("r1", "hunter2")
        ));
        rig.feed(&file("r1", "f1", "~/a"));

        assert_nothing_queued(&mut rig, "a matching password asks nobody");
        let got = rig.replies();
        assert_eq!(got.len(), 3, "OK, one entry, and the end");
        assert!(is_entry(&got[1]));
        assert_eq!(text(&got[2]), done("r1", &home));
    }

    /// Announce receive session `id` for `paths` and return the protocol the
    /// consent request carries, without answering it.
    fn asked_protocol(rig: &mut Rig, id: &str, paths: &[&str]) -> (ConsentId, ConsentProtocol) {
        rig.feed(&receive(id, &paths.len().to_string(), 0));
        for (n, path) in paths.iter().enumerate() {
            rig.feed(&file(id, &format!("f{}", n + 1), path));
        }
        let commands = rig.window_commands();
        assert_eq!(commands.len(), 1, "{commands:?}");
        let WindowManipulation::RequestConsent { id, protocol, .. } = &commands[0] else {
            panic!("not a consent request: {commands:?}");
        };
        (*id, protocol.clone())
    }

    #[test]
    fn the_consent_request_carries_each_resolved_path_with_what_it_is() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        fs::create_dir(home.join("dir")).unwrap_or_else(|error| panic!("dir: {error}"));
        write_file(&home.join("file"), b"x");
        symlink("file", home.join("link")).unwrap_or_else(|error| panic!("symlink: {error}"));
        let _socket = std::os::unix::net::UnixListener::bind(home.join("sock"))
            .unwrap_or_else(|error| panic!("socket: {error}"));
        let at = |name: &str| format!("{}/{name}", home.display());

        let (_, protocol) = asked_protocol(
            &mut rig,
            "r1",
            &["~", "~/dir", "dir/../file", "~/link", "~/sock", "~/missing"],
        );

        let home_text = home.to_str().unwrap_or_else(|| panic!("UTF-8 home"));
        assert_eq!(
            protocol,
            ConsentProtocol::file_receive_kinds([
                (home_text, RequestedKind::Directory),
                (at("dir").as_str(), RequestedKind::Directory),
                (at("file").as_str(), RequestedKind::File),
                (at("link").as_str(), RequestedKind::Symlink),
                (at("sock").as_str(), RequestedKind::Other),
                (at("missing").as_str(), RequestedKind::Skipped),
            ]),
            "every path is the resolved absolute one, with `~` expanded and `..` removed"
        );
    }

    #[test]
    fn a_path_under_a_symlinked_directory_carries_where_it_really_is_and_lists_as_written() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        let real = fs::canonicalize(&home).unwrap_or_else(|error| panic!("canonical: {error}"));
        fs::create_dir(home.join("secret")).unwrap_or_else(|error| panic!("dir: {error}"));
        write_file(&home.join("secret/key"), b"x");
        symlink("secret", home.join("proj")).unwrap_or_else(|error| panic!("symlink: {error}"));

        let (id, protocol) = asked_protocol(&mut rig, "r1", &["~/proj/key"]);

        assert_eq!(
            protocol,
            ConsentProtocol::file_receive_requested([RequestedPath::new(
                &format!("{}/proj/key", home.display()),
                RequestedKind::File
            )
            .reached_through_link(&format!("{}/secret/key", real.display()))])
        );

        rig.answer(id, ConsentDecision::Allowed);
        let got: Vec<String> = rig.replies().iter().map(|raw| text(raw)).collect();

        assert_eq!(got.len(), 3, "OK, one entry, the end: {got:?}");
        assert_eq!(
            decoded(got[1].as_bytes(), "n"),
            Some(format!("{}/proj/key", home.display())),
            "the listing keeps the path as requested"
        );
    }

    #[test]
    fn a_refused_or_unresolvable_name_is_shown_as_written_and_skipped() {
        let mut rig = Rig::asking();

        let (_, protocol) = asked_protocol(&mut rig, "r1", &["/proc/self/mem"]);

        assert_eq!(
            protocol,
            ConsentProtocol::file_receive_kinds([("/proc/self/mem", RequestedKind::Skipped)])
        );
    }

    /// The path-kind changes the listing refuses, as the function that makes
    /// the change.
    fn replace_with_directory(path: &Path) {
        fs::remove_file(path).unwrap_or_else(|error| panic!("remove: {error}"));
        fs::create_dir(path).unwrap_or_else(|error| panic!("dir: {error}"));
    }

    fn replace_with_symlink(path: &Path) {
        fs::remove_file(path).unwrap_or_else(|error| panic!("remove: {error}"));
        symlink("b", path).unwrap_or_else(|error| panic!("symlink: {error}"));
    }

    #[test]
    fn a_path_that_changed_kind_after_consent_is_refused_and_the_rest_is_listed() {
        for change in [replace_with_directory, replace_with_symlink] {
            let mut rig = Rig::asking();
            let home = rig.home().to_path_buf();
            write_file(&home.join("a"), b"1");
            write_file(&home.join("b"), b"2");
            let (id, protocol) = asked_protocol(&mut rig, "r1", &["~/a", "~/b"]);
            assert_eq!(
                protocol,
                ConsentProtocol::file_receive_kinds([
                    (format!("{}/a", home.display()), RequestedKind::File),
                    (format!("{}/b", home.display()), RequestedKind::File),
                ])
            );

            change(&home.join("a"));
            rig.answer(id, ConsentDecision::Allowed);
            let got: Vec<String> = rig.replies().iter().map(|raw| text(raw)).collect();

            assert_eq!(got.len(), 4, "OK, the refusal, one entry, the end: {got:?}");
            assert_eq!(got[0], status("r1", None, "OK"));
            assert_eq!(got[1], status("r1", Some("f1"), NOT_FOUND));
            assert!(is_entry(got[2].as_bytes()));
            assert!(
                pairs(got[2].as_bytes()).contains(&("fid".to_owned(), "f2".to_owned())),
                "the unchanged path is listed under its own fid"
            );
            assert_eq!(got[3], done("r1", &home));
        }
    }

    /// A home with `real/key` and `other/key`, a link `proj` to `real`, and a
    /// plain file `b`; the prompt for `~/proj/key` and `~/b` has been seen and
    /// is not yet answered.
    fn asked_about_a_linked_parent() -> (Rig, PathBuf, ConsentId) {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        for dir in ["real", "other"] {
            fs::create_dir(home.join(dir)).unwrap_or_else(|error| panic!("dir: {error}"));
            write_file(&home.join(dir).join("key"), dir.as_bytes());
        }
        write_file(&home.join("b"), b"2");
        symlink("real", home.join("proj")).unwrap_or_else(|error| panic!("symlink: {error}"));
        let (id, _) = asked_protocol(&mut rig, "r1", &["~/proj/key", "~/b"]);
        (rig, home, id)
    }

    /// The replies of a listing in which the first request is refused and the
    /// second is listed.
    fn assert_only_the_second_is_listed(got: &[String], home: &Path) {
        assert_eq!(got.len(), 4, "OK, the refusal, one entry, the end: {got:?}");
        assert_eq!(got[0], status("r1", None, "OK"));
        assert_eq!(got[1], status("r1", Some("f1"), NOT_FOUND));
        assert!(is_entry(got[2].as_bytes()));
        assert!(pairs(got[2].as_bytes()).contains(&("fid".to_owned(), "f2".to_owned())));
        assert_eq!(got[3], done("r1", home));
    }

    #[test]
    fn a_link_retargeted_after_consent_is_refused_and_the_rest_is_listed() {
        let (mut rig, home, id) = asked_about_a_linked_parent();

        fs::remove_file(home.join("proj")).unwrap_or_else(|error| panic!("remove: {error}"));
        symlink("other", home.join("proj")).unwrap_or_else(|error| panic!("symlink: {error}"));
        rig.answer(id, ConsentDecision::Allowed);
        let got: Vec<String> = rig.replies().iter().map(|raw| text(raw)).collect();

        assert_only_the_second_is_listed(&got, &home);
    }

    #[test]
    fn a_link_retargeted_while_an_earlier_spec_is_still_being_walked_is_refused_when_reached() {
        // The first spec holds 5,000 files, so its walk takes tens of pumps
        // (512 filesystem calls each, two or more a file). The second spec's
        // parent is checked when the specs are gathered, in the first pump of
        // the walk, and again when the walk reaches it.
        const FILES: usize = 5_000;
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        fs::create_dir(home.join("big")).unwrap_or_else(|error| panic!("dir: {error}"));
        for n in 0..FILES {
            write_file(&home.join("big").join(format!("f{n}")), b"x");
        }
        for dir in ["real", "other"] {
            fs::create_dir(home.join(dir)).unwrap_or_else(|error| panic!("dir: {error}"));
            write_file(&home.join(dir).join("key"), dir.as_bytes());
        }
        symlink("real", home.join("proj")).unwrap_or_else(|error| panic!("symlink: {error}"));
        let (id, _) = asked_protocol(&mut rig, "r1", &["~/big", "~/proj/key"]);

        rig.answer(id, ConsentDecision::Allowed);
        let mut early = Vec::new();
        for _ in 0..5 {
            rig.pump_once();
            early.extend(rig.drain());
        }
        assert!(
            early.iter().all(|raw| !is_entry(raw)),
            "the walk is still gathering, so no entry has been sent yet"
        );
        fs::remove_file(home.join("proj")).unwrap_or_else(|error| panic!("remove: {error}"));
        symlink("other", home.join("proj")).unwrap_or_else(|error| panic!("symlink: {error}"));
        let mut got = early;
        got.extend(rig.replies());

        let texts: Vec<String> = got.iter().map(|raw| text(raw)).collect();
        assert!(
            texts.contains(&status("r1", Some("f2"), NOT_FOUND)),
            "the retargeted spec is refused like a missing path"
        );
        let entries_of = |fid: &str| {
            got.iter()
                .filter(|raw| is_entry(raw))
                .filter(|raw| pairs(raw).contains(&("fid".to_owned(), fid.to_owned())))
                .count()
        };
        assert_eq!(entries_of("f1"), FILES + 1, "the first spec lists fully");
        assert_eq!(entries_of("f2"), 0);
        assert_eq!(texts.last(), Some(&done("r1", &home)));
    }

    #[test]
    fn a_direct_path_whose_parent_became_a_link_after_consent_is_refused() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        fs::create_dir(home.join("d")).unwrap_or_else(|error| panic!("dir: {error}"));
        write_file(&home.join("d/key"), b"1");
        fs::create_dir(home.join("elsewhere")).unwrap_or_else(|error| panic!("dir: {error}"));
        write_file(&home.join("elsewhere/key"), b"x");
        write_file(&home.join("b"), b"2");
        let (id, _) = asked_protocol(&mut rig, "r1", &["~/d/key", "~/b"]);

        fs::remove_dir_all(home.join("d")).unwrap_or_else(|error| panic!("remove: {error}"));
        symlink("elsewhere", home.join("d")).unwrap_or_else(|error| panic!("symlink: {error}"));
        rig.answer(id, ConsentDecision::Allowed);
        let got: Vec<String> = rig.replies().iter().map(|raw| text(raw)).collect();

        assert_only_the_second_is_listed(&got, &home);
    }

    #[test]
    fn a_linked_parent_that_is_unchanged_is_listed_as_written() {
        let (mut rig, home, id) = asked_about_a_linked_parent();

        rig.answer(id, ConsentDecision::Allowed);
        let got: Vec<String> = rig.replies().iter().map(|raw| text(raw)).collect();

        assert_eq!(got.len(), 4, "OK, two entries, the end: {got:?}");
        assert_eq!(
            decoded(got[1].as_bytes(), "n"),
            Some(format!("{}/proj/key", home.display()))
        );
    }

    #[test]
    fn an_existing_path_too_long_to_show_in_full_is_marked_and_refused_at_listing() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        // Three components of 200 escape characters: about 600 bytes on disk
        // (under macOS's 1,024-byte path limit), each shown as eight, so past
        // what the prompt will show.
        let component = "\x1b".repeat(200);
        let relative = vec![component; 3].join("/");
        let on_disk = home.join(&relative);
        fs::create_dir_all(on_disk.parent().unwrap_or_else(|| panic!("a parent")))
            .unwrap_or_else(|error| panic!("dirs: {error}"));
        write_file(&on_disk, b"x");
        write_file(&home.join("b"), b"2");

        let (id, protocol) = asked_protocol(&mut rig, "r1", &[&format!("~/{relative}"), "~/b"]);

        let ConsentProtocol::FileTransfer {
            direction: TransferDirection::Receive(requested),
        } = &protocol
        else {
            panic!("not a receive request: {protocol:?}");
        };
        let first = &requested.paths()[0];
        assert_eq!(first.kind(), RequestedKind::TooLongToShow);
        assert!(first.path().as_str().len() <= MAX_FT_PATH_BYTES + '…'.len_utf8());
        assert_eq!(requested.paths()[1].kind(), RequestedKind::File);

        rig.answer(id, ConsentDecision::Allowed);
        let got: Vec<String> = rig.replies().iter().map(|raw| text(raw)).collect();

        assert_eq!(got.len(), 4, "OK, the refusal, one entry, the end: {got:?}");
        assert_eq!(got[1], status("r1", Some("f1"), NOT_FOUND));
        assert!(is_entry(got[2].as_bytes()));
    }

    #[test]
    fn a_path_missing_at_consent_that_exists_later_is_refused() {
        let mut rig = Rig::asking();
        let home = rig.home().to_path_buf();
        let (id, protocol) = asked_protocol(&mut rig, "r1", &["~/late"]);
        assert_eq!(
            protocol,
            ConsentProtocol::file_receive_kinds([(
                format!("{}/late", home.display()),
                RequestedKind::Skipped
            )])
        );

        write_file(&home.join("late"), b"x");
        rig.answer(id, ConsentDecision::Allowed);
        let got: Vec<String> = rig.replies().iter().map(|raw| text(raw)).collect();

        assert_eq!(
            got,
            [
                status("r1", None, "OK"),
                status("r1", Some("f1"), NOT_FOUND),
                done("r1", &home)
            ]
        );
    }
}

// ── receive sessions: the data ──────────────────────────────────────────────

#[cfg(unix)]
mod receive_data {
    use std::{
        fs,
        io::Read,
        os::unix::fs::{PermissionsExt, symlink},
        path::PathBuf,
    };

    use super::*;

    const PATH_REFUSED: &str = "EPERM:Path not allowed";
    const DUPLICATE: &str = "EINVAL:Duplicate file id";
    const READ_FAILED: &str = "EIO:Could not read";
    const INVALID_NAME: &str = "EINVAL:Invalid file name";
    const CHUNK: usize = 4096;

    /// The exact bytes of a 7-bit-framed `data` (`last` false) or `end_data`
    /// reply.
    fn reply_wire(last: bool, id: &str, fid: &str, bytes: &[u8]) -> Vec<u8> {
        let action = if last { "end_data" } else { "data" };
        let payload = if bytes.is_empty() {
            String::new()
        } else {
            format!(";d={}", base64::encode_unpadded(bytes))
        };
        format!("\x1b]5113;ac={action};id={id};fid={fid}{payload}\x1b\\").into_bytes()
    }

    /// One `data` or `end_data` reply, taken apart.
    #[derive(Debug)]
    struct Packet {
        last: bool,
        fid: String,
        bytes: Vec<u8>,
    }

    fn is_packet(raw: &[u8]) -> bool {
        raw.starts_with(b"\x1b]5113;ac=data;") || raw.starts_with(b"\x1b]5113;ac=end_data;")
    }

    fn packet(raw: &[u8]) -> Packet {
        let text = String::from_utf8_lossy(raw);
        let body = text
            .strip_prefix("\x1b]5113;")
            .and_then(|rest| rest.strip_suffix("\x1b\\"))
            .unwrap_or_else(|| panic!("not a 7-bit OSC 5113 reply: {text:?}"));
        let mut action = "";
        let mut fid = String::new();
        let mut bytes = Vec::new();
        for item in body.split(';') {
            match item.split_once('=') {
                Some(("ac", value)) => action = value,
                Some(("fid", value)) => value.clone_into(&mut fid),
                Some(("d", value)) => {
                    assert!(!value.contains('='), "padding in {body:?}");
                    bytes = base64::decode(value.as_bytes())
                        .unwrap_or_else(|_| panic!("d is not base64 in {body:?}"));
                }
                _ => {}
            }
        }
        assert!(
            action == "data" || action == "end_data",
            "not a data reply: {body:?}"
        );
        Packet {
            last: action == "end_data",
            fid,
            bytes,
        }
    }

    fn packets(raw: &[Vec<u8>]) -> Vec<Packet> {
        raw.iter().map(|raw| packet(raw)).collect()
    }

    /// `len` bytes that do not compress.
    fn noise(len: usize) -> Vec<u8> {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                u8::try_from(state >> 56).unwrap_or(0)
            })
            .collect()
    }

    fn write_file(path: &Path, content: &[u8]) {
        fs::write(path, content).unwrap_or_else(|error| panic!("write file: {error}"));
    }

    /// Start receive session `id` for `paths` (client ids `f1`, `f2`, ...),
    /// let the user agree and read the listing.
    fn start(rig: &mut Rig, id: &str, q: u8, paths: &[&str]) -> Vec<Vec<u8>> {
        rig.feed(&receive(id, &paths.len().to_string(), q));
        for (n, path) in paths.iter().enumerate() {
            rig.feed(&file(id, &format!("f{}", n + 1), path));
        }
        let ids = rig.requested_ids();
        rig.answer(ids[0], ConsentDecision::Allowed);
        rig.replies()
    }

    /// A rig with `home/tree` (built by `build`) listed under session `r1` at
    /// quiet level `q`.
    fn listed(q: u8, build: impl FnOnce(&Path)) -> Rig {
        let mut rig = Rig::asking();
        let tree = rig.home().join("tree");
        fs::create_dir(&tree).unwrap_or_else(|error| panic!("dir: {error}"));
        build(&tree);
        let _ = start(&mut rig, "r1", q, &["~/tree"]);
        rig
    }

    /// Ask session `r1` for the data of `path`, below home, under `fid`;
    /// `extra` is more keys.
    fn request(rig: &mut Rig, fid: &str, path: &str, extra: &str) {
        let path = rig.home().join(path);
        request_at(rig, fid, &path, extra);
    }

    /// As [`request`], for a path that is not below home.
    fn request_at(rig: &mut Rig, fid: &str, path: &Path, extra: &str) {
        let path = path
            .to_str()
            .unwrap_or_else(|| panic!("a UTF-8 path in the test"));
        rig.feed(&format!("{}{extra}", file("r1", fid, path)));
    }

    fn tree_file(rig: &Rig, name: &str) -> PathBuf {
        rig.home().join("tree").join(name)
    }

    /// Everything the writer has for one data request.
    fn fetch(rig: &mut Rig, fid: &str, path: &str, extra: &str) -> Vec<Vec<u8>> {
        request(rig, fid, path, extra);
        rig.replies()
    }

    /// As [`fetch`], for a path that is not below home.
    fn fetch_at(rig: &mut Rig, fid: &str, path: &Path, extra: &str) -> Vec<Vec<u8>> {
        request_at(rig, fid, path, extra);
        rig.replies()
    }

    /// Whether `replies` is exactly one error status for `fid`.
    fn assert_refused(replies: &[Vec<u8>], fid: &str, error: &str) {
        assert_eq!(
            replies,
            [status_bytes("r1", Some(fid), error, None)],
            "one error for {fid}"
        );
    }

    /// How many open descriptors point below `dir`.
    #[cfg(target_os = "linux")]
    fn descriptors_below(dir: &Path) -> usize {
        let dir = fs::canonicalize(dir).unwrap_or_else(|error| panic!("canonical: {error}"));
        fs::read_dir("/proc/self/fd")
            .unwrap_or_else(|error| panic!("fd directory: {error}"))
            .filter_map(Result::ok)
            .filter_map(|entry| fs::read_link(entry.path()).ok())
            .filter(|target| target.starts_with(&dir))
            .count()
    }

    // ── a listed file ───────────────────────────────────────────────────────

    #[test]
    fn a_listed_file_is_sent_in_chunks_of_four_thousand_ninety_six_with_the_last_in_end_data() {
        let content = noise(2 * CHUNK + 1808);
        let mut rig = listed(0, |tree| write_file(&tree.join("a"), &content));

        let got = fetch(&mut rig, "d1", "tree/a", "");

        assert_eq!(
            got,
            [
                reply_wire(false, "r1", "d1", &content[..CHUNK]),
                reply_wire(false, "r1", "d1", &content[CHUNK..2 * CHUNK]),
                reply_wire(true, "r1", "d1", &content[2 * CHUNK..]),
            ]
        );
    }

    #[test]
    fn a_file_of_whole_chunks_ends_with_a_full_end_data_and_never_an_empty_one() {
        let content = noise(2 * CHUNK);
        let mut rig = listed(0, |tree| write_file(&tree.join("a"), &content));

        let got = fetch(&mut rig, "d1", "tree/a", "");

        assert_eq!(
            got,
            [
                reply_wire(false, "r1", "d1", &content[..CHUNK]),
                reply_wire(true, "r1", "d1", &content[CHUNK..]),
            ]
        );
    }

    #[test]
    fn an_empty_file_is_a_bare_end_data() {
        let mut rig = listed(0, |tree| write_file(&tree.join("empty"), b""));

        let got = fetch(&mut rig, "d1", "tree/empty", "");

        assert_eq!(
            got,
            [b"\x1b]5113;ac=end_data;id=r1;fid=d1\x1b\\".to_vec()],
            "no d key, and nothing else"
        );
    }

    #[test]
    fn a_file_may_be_asked_for_by_an_equivalent_spelling_of_its_listed_path() {
        let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"abc"));
        let home = rig.home().to_string_lossy().into_owned();

        let got = fetch_at(&mut rig, "d1", Path::new(&format!("{home}//tree/./a")), "");

        assert_eq!(got, [reply_wire(true, "r1", "d1", b"abc")]);
    }

    // ── compression ─────────────────────────────────────────────────────────

    fn inflate(compressed: &[u8]) -> std::io::Result<Vec<u8>> {
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(compressed).read_to_end(&mut out)?;
        Ok(out)
    }

    #[test]
    fn a_zlib_file_is_one_stream_in_packets_of_at_most_four_thousand_ninety_six_bytes() {
        let content = noise(300_000);
        let mut rig = listed(0, |tree| write_file(&tree.join("a"), &content));

        let got = packets(&fetch(&mut rig, "d1", "tree/a", ";zip=zlib"));

        assert!(got.len() > 2, "{} packets", got.len());
        assert!(got.iter().all(|p| p.fid == "d1"));
        assert!(
            got.iter().all(|p| p.bytes.len() <= CHUNK),
            "no packet over the cap"
        );
        let (last, earlier) = got.split_last().unwrap_or_else(|| panic!("packets"));
        assert!(last.last, "the last packet is end_data");
        assert!(earlier.iter().all(|p| !p.last), "and only the last");
        let joined: Vec<u8> = got.iter().flat_map(|p| p.bytes.iter().copied()).collect();
        assert_eq!(inflate(&joined).expect("a whole zlib stream"), content);
        assert!(
            inflate(&joined[..joined.len() - last.bytes.len()]).is_err(),
            "without the last packet the stream is cut short: it ends in the last packet"
        );
    }

    #[test]
    fn a_zlib_stream_starts_with_a_zlib_header() {
        let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"hello hello hello"));

        let got = packets(&fetch(&mut rig, "d1", "tree/a", ";zip=zlib"));

        assert_eq!(got.len(), 1);
        assert_eq!(got[0].bytes.first(), Some(&0x78), "RFC 1950 CMF byte");
        assert_eq!(
            inflate(&got[0].bytes).expect("stream"),
            b"hello hello hello"
        );
    }

    #[test]
    fn an_empty_zlib_file_is_one_end_data_holding_a_complete_stream() {
        let mut rig = listed(0, |tree| write_file(&tree.join("empty"), b""));

        let got = packets(&fetch(&mut rig, "d1", "tree/empty", ";zip=zlib"));

        assert_eq!(got.len(), 1);
        assert!(got[0].last);
        assert_eq!(inflate(&got[0].bytes).expect("stream"), b"");
    }

    #[test]
    fn a_highly_compressible_file_is_read_in_bounded_pumps() {
        const LEN: usize = 16 << 20;
        let mut rig = listed(0, |tree| write_file(&tree.join("zeros"), &vec![0; LEN]));
        request(&mut rig, "d1", "tree/zeros", ";zip=zlib");

        // The request itself pumped once; keep pumping and count how often the
        // source gave the thread back instead of reading the whole file.
        let mut yields = 0;
        let mut raw = rig.drain();
        for _ in 0..1000 {
            let progress = rig.pump_once();
            raw.extend(rig.drain());
            match progress {
                PacedProgress::Yielded => yields += 1,
                PacedProgress::Idle | PacedProgress::Blocked => break,
            }
        }

        assert!(
            yields >= 14,
            "16 MiB read in {yields} yields: one pump read without bound"
        );
        let got = packets(&raw);
        let joined: Vec<u8> = got.iter().flat_map(|p| p.bytes.iter().copied()).collect();
        let plain = inflate(&joined).expect("a whole stream");
        assert_eq!(plain.len(), LEN);
        assert!(plain.iter().all(|&byte| byte == 0));
        assert!(got.last().is_some_and(|p| p.last));
    }

    // ── links ───────────────────────────────────────────────────────────────

    #[test]
    fn a_relative_symlink_is_sent_as_its_target_text_in_one_end_data() {
        let mut rig = listed(0, |tree| {
            write_file(&tree.join("a.txt"), b"x");
            symlink("a.txt", tree.join("rel")).unwrap_or_else(|error| panic!("symlink: {error}"));
        });

        let got = fetch(&mut rig, "d1", "tree/rel", "");

        assert_eq!(got, [reply_wire(true, "r1", "d1", b"a.txt")]);
    }

    #[test]
    fn a_symlink_requested_with_zlib_inflates_to_its_target_text() {
        let mut rig = listed(0, |tree| {
            write_file(&tree.join("a.txt"), b"x");
            symlink("a.txt", tree.join("rel")).unwrap_or_else(|error| panic!("symlink: {error}"));
        });

        let got = packets(&fetch(&mut rig, "d1", "tree/rel", ";zip=zlib"));

        assert_eq!(got.len(), 1, "a short target compresses into one packet");
        assert!(got[0].last);
        assert_eq!(inflate(&got[0].bytes).expect("stream"), b"a.txt");
    }

    // The property needs a link target of about 4 KiB, which macOS refuses to
    // store (its limit is 1,023 bytes).
    #[test]
    #[cfg(not(target_os = "macos"))]
    fn a_near_four_kib_poorly_compressing_target_arrives_within_the_packet_cap_and_inflates() {
        // Random printable ASCII (about seven bits a byte, so it barely
        // compresses), in components short enough for the filesystem.
        let target: String = noise(4000)
            .iter()
            .enumerate()
            .map(|(n, byte)| {
                if n % 100 == 99 {
                    '/'
                } else {
                    char::from(b'!' + byte % 90)
                }
            })
            .collect();
        let mut rig = listed(0, |tree| {
            symlink(&target, tree.join("rel")).unwrap_or_else(|error| panic!("symlink: {error}"));
        });

        let got = packets(&fetch(&mut rig, "d1", "tree/rel", ";zip=zlib"));

        assert!(!got.is_empty());
        assert!(got.iter().all(|p| p.bytes.len() <= CHUNK));
        assert!(got.last().is_some_and(|p| p.last));
        assert!(got[..got.len() - 1].iter().all(|p| !p.last));
        let joined: Vec<u8> = got.iter().flat_map(|p| p.bytes.iter().copied()).collect();
        assert_eq!(inflate(&joined).expect("stream"), target.as_bytes());
    }

    #[test]
    fn a_symlink_that_changed_target_is_sent_with_the_target_it_has_now_only_if_it_is_the_same_link()
     {
        let mut rig = listed(0, |tree| {
            symlink("old", tree.join("rel")).unwrap_or_else(|error| panic!("symlink: {error}"));
        });
        let link = tree_file(&rig, "rel");
        // A different link at the same path: a new inode.
        symlink("new", tree_file(&rig, "rel.next"))
            .unwrap_or_else(|error| panic!("symlink: {error}"));
        fs::rename(tree_file(&rig, "rel.next"), &link)
            .unwrap_or_else(|error| panic!("rename: {error}"));

        let got = fetch_at(&mut rig, "d1", &link, "");

        assert_refused(&got, "d1", PATH_REFUSED);
    }

    // ── what is refused ─────────────────────────────────────────────────────

    #[test]
    fn a_path_that_was_not_listed_is_refused_and_not_read() {
        let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"x"));
        write_file(&rig.home().join("secret"), b"SECRET");

        for (fid, path) in [
            ("d1", rig.home().join("secret")),
            ("d2", rig.home().join("tree/missing")),
            ("d3", rig.home().join("tree/../secret")),
            ("d4", PathBuf::from("/etc/hostname")),
        ] {
            let got = fetch_at(&mut rig, fid, &path, "");
            assert_refused(&got, fid, PATH_REFUSED);
        }
    }

    #[test]
    fn a_relative_name_is_not_a_listed_path() {
        let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"x"));

        let got = fetch_at(&mut rig, "d1", Path::new("tree/a"), "");

        assert_refused(&got, "d1", PATH_REFUSED);
    }

    #[test]
    fn a_directory_and_a_hard_link_entry_are_refused() {
        let mut rig = listed(0, |tree| {
            fs::create_dir(tree.join("sub")).unwrap_or_else(|error| panic!("dir: {error}"));
            write_file(&tree.join("a"), b"x");
            fs::hard_link(tree.join("a"), tree.join("hard"))
                .unwrap_or_else(|error| panic!("hard link: {error}"));
        });

        for (fid, name) in [("d1", "sub"), ("d2", "hard"), ("d3", "")] {
            let got = fetch(&mut rig, fid, &format!("tree/{name}"), "");
            assert_refused(&got, fid, PATH_REFUSED);
        }
        // The first name of a hard-linked file is an ordinary entry.
        let got = fetch(&mut rig, "d4", "tree/a", "");
        assert_eq!(got, [reply_wire(true, "r1", "d4", b"x")]);
    }

    #[test]
    fn an_absolute_symlink_is_sent_as_its_target_text_plain_and_zlib() {
        let mut target = PathBuf::new();
        let mut rig = listed(0, |tree| {
            write_file(&tree.join("a"), b"x");
            target = tree.join("a");
            symlink(&target, tree.join("abs")).unwrap_or_else(|error| panic!("symlink: {error}"));
        });
        let text = target.to_string_lossy().into_owned();

        let plain = fetch(&mut rig, "d1", "tree/abs", "");
        assert_eq!(plain, [reply_wire(true, "r1", "d1", text.as_bytes())]);

        let zipped = packets(&fetch(&mut rig, "d2", "tree/abs", ";zip=zlib"));
        assert_eq!(zipped.len(), 1, "a short target compresses into one packet");
        assert!(zipped[0].last);
        assert_eq!(inflate(&zipped[0].bytes).expect("stream"), text.as_bytes());
    }

    #[test]
    fn a_symlink_whose_target_is_not_utf8_is_refused_and_the_session_goes_on() {
        use std::os::unix::ffi::OsStrExt;

        let mut rig = listed(0, |tree| {
            write_file(&tree.join("a"), b"x");
            let target = std::ffi::OsStr::from_bytes(b"\xff\xfe");
            symlink(target, tree.join("bad")).unwrap_or_else(|error| panic!("symlink: {error}"));
        });

        let plain = fetch(&mut rig, "d1", "tree/bad", "");
        assert_refused(&plain, "d1", PATH_REFUSED);

        let zipped = fetch(&mut rig, "d2", "tree/bad", ";zip=zlib");
        assert_refused(&zipped, "d2", PATH_REFUSED);

        let next = fetch(&mut rig, "d3", "tree/a", "");
        assert_eq!(next, [reply_wire(true, "r1", "d3", b"x")]);
    }

    #[test]
    fn a_swapped_absolute_symlink_is_refused() {
        let mut rig = listed(0, |tree| {
            write_file(&tree.join("a"), b"x");
            symlink(tree.join("a"), tree.join("abs"))
                .unwrap_or_else(|error| panic!("symlink: {error}"));
        });
        let link = tree_file(&rig, "abs");
        // A different absolute link at the same path: a new inode.
        symlink("/etc", tree_file(&rig, "abs.next"))
            .unwrap_or_else(|error| panic!("symlink: {error}"));
        fs::rename(tree_file(&rig, "abs.next"), &link)
            .unwrap_or_else(|error| panic!("rename: {error}"));

        let got = fetch_at(&mut rig, "d1", &link, "");

        assert_refused(&got, "d1", PATH_REFUSED);
    }

    #[test]
    fn an_absolute_symlink_cannot_be_asked_for_as_a_delta() {
        let mut rig = listed(0, |tree| {
            write_file(&tree.join("a"), b"x");
            symlink(tree.join("a"), tree.join("abs"))
                .unwrap_or_else(|error| panic!("symlink: {error}"));
        });

        let got = fetch(&mut rig, "d1", "tree/abs", ";tt=rsync");

        assert_refused(&got, "d1", PATH_REFUSED);
    }

    #[test]
    fn a_request_before_the_listing_is_complete_is_refused_even_for_a_path_it_will_list() {
        // Room for one reply: the listing has not run when the request comes.
        let mut rig = Rig::with(FileTransferPolicy::Ask, 1);
        let tree = rig.home().join("tree");
        fs::create_dir(&tree).unwrap_or_else(|error| panic!("dir: {error}"));
        write_file(&tree.join("a"), b"x");
        rig.feed(&receive("r1", "1", 0));
        rig.feed(&file("r1", "f1", "~/tree"));
        let ids = rig.requested_ids();
        rig.answer(ids[0], ConsentDecision::Allowed);
        assert_eq!(rig.pump_once(), PacedProgress::Blocked);

        request_at(&mut rig, "d1", &tree.join("a"), "");
        let got = rig.replies();

        assert_eq!(
            got.last(),
            Some(&status_bytes("r1", Some("d1"), PATH_REFUSED, None)),
            "the refusal follows the listing"
        );
        assert!(
            got.iter().all(|raw| !is_packet(raw)),
            "no data for a request made too early"
        );
    }

    #[test]
    fn a_file_id_used_twice_is_refused_the_second_time_and_the_first_is_served() {
        let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"x"));
        request(&mut rig, "d1", "tree/a", "");
        request(&mut rig, "d1", "tree/a", "");

        let got = rig.replies();

        assert_eq!(
            got,
            [
                reply_wire(true, "r1", "d1", b"x"),
                status_bytes("r1", Some("d1"), DUPLICATE, None),
            ]
        );
    }

    #[test]
    fn a_data_request_without_a_name_is_invalid_and_without_a_file_id_is_ignored() {
        let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"x"));

        rig.feed("ac=file;id=r1;fid=d1");
        assert_eq!(
            rig.replies(),
            [status_bytes("r1", Some("d1"), INVALID_NAME, None)]
        );

        let name = b64(tree_file(&rig, "a").to_str().unwrap_or_default());
        rig.feed(&format!("ac=file;id=r1;n={name}"));
        assert_silent(&mut rig, "nothing to answer a request that has no fid");
    }

    // ── one file at a time ──────────────────────────────────────────────────

    #[test]
    fn files_are_served_one_at_a_time_in_the_order_they_were_asked_for() {
        let big = noise(3 * CHUNK + 5);
        let mut rig = listed(0, |tree| {
            write_file(&tree.join("big"), &big);
            write_file(&tree.join("small"), b"s");
            write_file(&tree.join("mid"), &noise(CHUNK + 1));
        });
        request(&mut rig, "d2", "tree/big", "");
        request(&mut rig, "d1", "tree/small", "");
        request(&mut rig, "d3", "tree/mid", "");

        let got = packets(&rig.replies());

        let order: Vec<&str> = got.iter().map(|p| p.fid.as_str()).collect();
        assert_eq!(
            order,
            ["d2", "d2", "d2", "d2", "d1", "d3", "d3"],
            "each file ends before the next begins"
        );
        let ends: Vec<bool> = got.iter().map(|p| p.last).collect();
        assert_eq!(ends, [false, false, false, true, true, false, true]);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn only_the_file_being_sent_is_open() {
        // Room for a few replies: the reader stalls with the first file half
        // sent and the second waiting.
        let mut rig = Rig::with(FileTransferPolicy::Ask, 4);
        let tree = rig.home().join("tree");
        fs::create_dir(&tree).unwrap_or_else(|error| panic!("dir: {error}"));
        write_file(&tree.join("one"), &noise(40 * CHUNK));
        write_file(&tree.join("two"), &noise(40 * CHUNK));
        let _ = start(&mut rig, "r1", 0, &["~/tree"]);
        assert_eq!(descriptors_below(rig.home()), 0, "a listing holds none");

        request_at(&mut rig, "d1", &tree.join("one"), "");
        request_at(&mut rig, "d2", &tree.join("two"), "");

        assert_eq!(
            descriptors_below(rig.home()),
            1,
            "one file open, the other not yet"
        );
        let got = packets(&rig.replies());
        assert_eq!(got.len(), 80);
        assert!(got[..40].iter().all(|p| p.fid == "d1"));
        assert!(got[40..].iter().all(|p| p.fid == "d2"));
        assert_eq!(descriptors_below(rig.home()), 0, "a sent file is closed");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn finish_ends_the_session_and_drops_the_files_still_queued() {
        let mut rig = Rig::with(FileTransferPolicy::Ask, 3);
        let tree = rig.home().join("tree");
        fs::create_dir(&tree).unwrap_or_else(|error| panic!("dir: {error}"));
        write_file(&tree.join("one"), &noise(40 * CHUNK));
        write_file(&tree.join("two"), &noise(40 * CHUNK));
        let _ = start(&mut rig, "r1", 0, &["~/tree"]);
        request_at(&mut rig, "d1", &tree.join("one"), "");
        request_at(&mut rig, "d2", &tree.join("two"), "");
        assert_eq!(descriptors_below(rig.home()), 1);

        rig.feed("ac=finish;id=r1");

        assert_eq!(descriptors_below(rig.home()), 0, "the open file is closed");
        let got = rig.replies();
        // The three the channel holds and the one staged behind them.
        assert!(
            got.len() <= 4,
            "only what was already queued: {}",
            got.len()
        );
        assert!(
            got.iter()
                .all(|raw| is_packet(raw) && packet(raw).fid == "d1"),
            "nothing of the second file, and no reply for finish"
        );
        assert!(
            got.iter().all(|raw| !packet(raw).last),
            "the first file was cut off"
        );
        request_at(&mut rig, "d3", &tree.join("one"), "");
        assert_silent(&mut rig, "the session is gone");
    }

    // ── what changed since the listing ──────────────────────────────────────

    #[test]
    fn a_file_replaced_after_the_listing_is_refused() {
        let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"listed"));
        let path = tree_file(&rig, "a");
        // Made while the old file still exists, so it has another inode.
        write_file(&tree_file(&rig, "a.next"), b"REPLACED");
        fs::rename(tree_file(&rig, "a.next"), &path)
            .unwrap_or_else(|error| panic!("rename: {error}"));

        let got = fetch_at(&mut rig, "d1", &path, "");

        assert_refused(&got, "d1", PATH_REFUSED);
    }

    #[test]
    fn a_file_replaced_by_a_symlink_is_refused_and_the_target_is_not_read() {
        let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"listed"));
        let path = tree_file(&rig, "a");
        write_file(&rig.home().join("other"), b"OTHER");
        symlink(rig.home().join("other"), tree_file(&rig, "a.next"))
            .unwrap_or_else(|error| panic!("symlink: {error}"));
        fs::rename(tree_file(&rig, "a.next"), &path)
            .unwrap_or_else(|error| panic!("rename: {error}"));

        let got = fetch_at(&mut rig, "d1", &path, "");

        assert_refused(&got, "d1", PATH_REFUSED);
    }

    #[test]
    fn a_file_replaced_by_a_directory_is_refused() {
        let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"listed"));
        let path = tree_file(&rig, "a");
        fs::remove_file(&path).unwrap_or_else(|error| panic!("remove: {error}"));
        fs::create_dir(&path).unwrap_or_else(|error| panic!("dir: {error}"));

        let got = fetch_at(&mut rig, "d1", &path, "");

        assert_refused(&got, "d1", PATH_REFUSED);
    }

    #[test]
    fn a_directory_replaced_by_a_symlink_cannot_redirect_the_read() {
        let mut rig = listed(0, |tree| {
            fs::create_dir(tree.join("sub")).unwrap_or_else(|error| panic!("dir: {error}"));
            write_file(&tree.join("sub/inner"), b"listed");
        });
        // Another directory holds a file of the same name.
        let elsewhere = rig.home().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap_or_else(|error| panic!("dir: {error}"));
        write_file(&elsewhere.join("inner"), b"OUTSIDE");
        fs::rename(tree_file(&rig, "sub"), tree_file(&rig, "sub.moved"))
            .unwrap_or_else(|error| panic!("rename: {error}"));
        symlink(&elsewhere, tree_file(&rig, "sub"))
            .unwrap_or_else(|error| panic!("symlink: {error}"));

        let got = fetch(&mut rig, "d1", "tree/sub/inner", "");

        assert_refused(&got, "d1", PATH_REFUSED);
        assert!(
            got.iter()
                .all(|raw| !String::from_utf8_lossy(raw)
                    .contains(&base64::encode_unpadded(b"OUTSIDE"))),
            "nothing from outside the listed tree was sent"
        );
    }

    #[test]
    fn a_file_that_has_gone_is_a_read_error() {
        let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"listed"));
        let path = tree_file(&rig, "a");
        fs::remove_file(&path).unwrap_or_else(|error| panic!("remove: {error}"));

        let got = fetch_at(&mut rig, "d1", &path, "");

        assert_refused(&got, "d1", READ_FAILED);
    }

    #[test]
    fn a_file_that_cannot_be_opened_is_a_read_error_not_a_refusal() {
        let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"listed"));
        let path = tree_file(&rig, "a");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000))
            .unwrap_or_else(|error| panic!("chmod: {error}"));
        if fs::File::open(&path).is_ok() {
            // A privileged user reads any file, so no read can be made to
            // fail this way; the failing-reader unit tests cover the reply.
            return;
        }

        let got = fetch_at(&mut rig, "d1", &path, "");

        assert_refused(&got, "d1", READ_FAILED);
    }

    // ── quiet levels ────────────────────────────────────────────────────────

    #[test]
    fn data_flows_at_quiet_two_and_errors_are_hidden_there_but_not_at_quiet_one() {
        let mut quiet = listed(2, |tree| write_file(&tree.join("a"), b"data"));
        let got = fetch(&mut quiet, "d1", "tree/a", "");
        assert_eq!(got, [reply_wire(true, "r1", "d1", b"data")]);
        let missing = quiet.home().join("nope");
        let got = fetch_at(&mut quiet, "d2", &missing, "");
        assert_eq!(got, Vec::<Vec<u8>>::new(), "errors are hidden at q=2");

        let mut errors = listed(1, |tree| write_file(&tree.join("a"), b"data"));
        let missing = errors.home().join("nope");
        let got = fetch_at(&mut errors, "d1", &missing, "");
        assert_refused(&got, "d1", PATH_REFUSED);
        let got = fetch(&mut errors, "d2", "tree/a", "");
        assert_eq!(got, [reply_wire(true, "r1", "d2", b"data")]);
    }

    // ── logs ────────────────────────────────────────────────────────────────

    #[test]
    fn nothing_from_serving_data_reaches_a_log_line() {
        let mut rig = Rig::asking();
        let tree = rig.home().join("treeSECRETDIR");
        fs::create_dir(&tree).unwrap_or_else(|error| panic!("dir: {error}"));
        write_file(&tree.join("fileSECRETNAME"), b"CONTENTSECRET");
        symlink("targetSECRETLINK", tree.join("linkSECRETNAME"))
            .unwrap_or_else(|error| panic!("symlink: {error}"));
        let events = log_capture::capture(|| {
            let _ = start(&mut rig, "r1", 0, &["~/treeSECRETDIR"]);
            for (fid, name, extra) in [
                ("FIDSECRET1", "fileSECRETNAME", ""),
                ("FIDSECRET2", "fileSECRETNAME", ";zip=zlib"),
                ("FIDSECRET3", "linkSECRETNAME", ""),
                ("FIDSECRET1", "fileSECRETNAME", ""),
                ("FIDSECRET4", "missingSECRETNAME", ""),
            ] {
                request_at(&mut rig, fid, &tree.join(name), extra);
                let _ = rig.replies();
            }
            rig.feed("ac=finish;id=r1");
        });
        assert_ne!(events.len(), 0);
        for (_, text) in &events {
            for secret in ["SECRET", "r1"] {
                assert!(!text.contains(secret), "{secret} in log line {text:?}");
            }
            assert!(
                !text.contains(&rig.home().to_string_lossy().into_owned()),
                "the home path in {text:?}"
            );
        }
        assert!(log_capture::warnings(&events).is_empty(), "{events:?}");
    }

    // ── the work counter ────────────────────────────────────────────────────

    #[test]
    fn a_file_read_for_the_client_adds_the_bytes_it_read_to_the_work_counter() {
        let content = noise(3 << 20);
        for extra in ["", ";zip=zlib"] {
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), &content));
            let before = rig.work();

            let got = fetch(&mut rig, "d1", "tree/a", extra);

            assert!(!got.is_empty(), "{extra}: the file was sent");
            assert_eq!(
                rig.work() - before,
                u64::try_from(content.len()).unwrap_or(u64::MAX),
                "{extra}: the file is read once, whole"
            );
        }
    }

    #[test]
    fn a_listing_adds_its_filesystem_calls_to_the_counter_and_no_pump_adds_more_than_a_turn() {
        /// What one turn of a listing may spend.
        const STEPS_PER_TURN: u64 = 512;
        const FILES: u64 = 1500;
        let mut rig = Rig::asking();
        let tree = rig.home().join("tree");
        fs::create_dir(&tree).unwrap_or_else(|error| panic!("dir: {error}"));
        for n in 0..FILES {
            write_file(&tree.join(format!("f{n:04}")), b"x");
        }
        rig.feed(&receive("r1", "1", 0));
        rig.feed(&file("r1", "f1", "~/tree"));
        let ids = rig.requested_ids();
        assert_eq!(
            rig.listing_steps(),
            0,
            "nothing is listed before the answer"
        );

        // The answer starts the listing and pumps once; the pumps after it
        // finish it.
        let mut turns = Vec::new();
        let before = rig.listing_steps();
        rig.answer(ids[0], ConsentDecision::Allowed);
        turns.push(rig.listing_steps() - before);
        for _ in 0..200 {
            let before = rig.listing_steps();
            let progress = rig.pump_once();
            turns.push(rig.listing_steps() - before);
            let _ = rig.drain();
            if !matches!(progress, PacedProgress::Yielded) {
                break;
            }
        }

        assert!(
            turns.iter().all(|&grown| grown <= STEPS_PER_TURN),
            "{turns:?}"
        );
        assert!(
            turns.iter().filter(|&&grown| grown > 0).count() >= 3,
            "the walk took several turns: {turns:?}"
        );
        assert!(
            rig.listing_steps() >= FILES,
            "every entry costs a call: {} steps",
            rig.listing_steps()
        );
        assert_eq!(rig.work(), 0, "listing is not counted as bytes");
    }

    // ── a delta against the client's signature ──────────────────────────────

    mod delta {
        use freminal_terminal_emulator::terminal_handler::rsync::{
            DeltaApplier, Progress, SignatureWriter, default_block_size, signature_charge,
        };

        use super::*;

        const TOO_LARGE: &str = "EINVAL:Signature too large";
        const INVALID_DATA: &str = "EINVAL:Invalid data";
        /// The cap the tests that cross it run with. The real cap is 64 MiB,
        /// which takes seconds to send through the parser. The cap is in
        /// charge units: each 20 bytes of stream cost 32, so a stream of half
        /// the cap plus 4,096 bytes costs 1.6 * (524,288 + 4,096) = about
        /// 845,000, under the cap alone and, with a second, over it.
        const TEST_CAP: usize = 1 << 20;

        fn length(bytes: &[u8]) -> u64 {
            u64::try_from(bytes.len()).unwrap_or(u64::MAX)
        }

        /// The signature of `old`, as the client would send it.
        fn signature_of(old: &[u8]) -> Vec<u8> {
            let mut writer = SignatureWriter::new(
                std::io::Cursor::new(old.to_vec()),
                default_block_size(length(old)),
            )
            .unwrap_or_else(|error| panic!("signature writer: {error}"));
            let mut out = Vec::new();
            loop {
                match writer.fill(&mut out, 1 << 20) {
                    Ok(Progress::More) => {}
                    Ok(Progress::Done) => return out,
                    Err(error) => panic!("signature: {error}"),
                }
            }
        }

        /// `old` with a stretch overwritten and a tail added: what the
        /// terminal's file looks like when the client's copy is out of date.
        fn changed(old: &[u8]) -> Vec<u8> {
            let mut new = old.to_vec();
            let middle = new.len() / 2;
            new[middle..middle + 100].fill(0xAA);
            new.extend_from_slice(b"a tail that was not there");
            new
        }

        /// What the client makes of `delta` applied to its file `old`.
        fn apply(old: &[u8], delta: &[u8]) -> Vec<u8> {
            let mut applier = DeltaApplier::new(length(old), default_block_size(length(old)))
                .unwrap_or_else(|error| panic!("applier: {error}"));
            let mut basis = std::io::Cursor::new(old.to_vec());
            let mut out = Vec::new();
            applier
                .feed_all(delta, &mut basis, &mut |bytes: &[u8]| {
                    out.extend_from_slice(bytes);
                    Ok(())
                })
                .unwrap_or_else(|error| panic!("apply: {error}"));
            applier
                .finish()
                .unwrap_or_else(|error| panic!("finish: {error}"));
            out
        }

        /// The signature as `data` packets of `piece` bytes and a bare
        /// `end_data`.
        fn send_signature(rig: &mut Rig, fid: &str, signature: &[u8], piece: usize) {
            for chunk in signature.chunks(piece) {
                rig.feed(&data("r1", fid, chunk));
            }
            rig.feed(&end_data("r1", fid, &[]));
        }

        /// The delta carried by `got`, which must be one file's packets in the
        /// shape the protocol asks for.
        fn delta_of(got: &[Packet], fid: &str) -> Vec<u8> {
            assert!(!got.is_empty(), "a delta has at least its hash");
            assert!(got.iter().all(|p| p.fid == fid));
            assert!(got.iter().all(|p| p.bytes.len() <= CHUNK));
            let (last, earlier) = got.split_last().unwrap_or_else(|| panic!("packets"));
            assert!(last.last, "the last packet is end_data");
            assert!(earlier.iter().all(|p| !p.last), "and only the last");
            got.iter().flat_map(|p| p.bytes.iter().copied()).collect()
        }

        /// A listed rig, as [`listed`], whose sessions hold at most `cap`
        /// bytes of signature in all.
        fn listed_capped(cap: usize, build: impl FnOnce(&Path)) -> Rig {
            let mut rig = Rig::asking();
            rig.state
                .handler
                .set_file_transfer_signature_cap(u64::try_from(cap).unwrap_or(u64::MAX));
            let tree = rig.home().join("tree");
            fs::create_dir(&tree).unwrap_or_else(|error| panic!("dir: {error}"));
            build(&tree);
            let _ = start(&mut rig, "r1", 0, &["~/tree"]);
            rig
        }

        /// A signature stream of at least `len` bytes that parses: a header
        /// and entries in order.
        fn long_signature(len: usize) -> Vec<u8> {
            let mut out = Vec::with_capacity(len + 20);
            out.extend_from_slice(&[0; 8]);
            out.extend_from_slice(&1_u32.to_le_bytes());
            let mut index = 0_u64;
            while out.len() < len {
                out.extend_from_slice(&index.to_le_bytes());
                out.extend_from_slice(&[0; 12]);
                index += 1;
            }
            out
        }

        // ── the round trip ──────────────────────────────────────────────────

        #[test]
        fn a_delta_is_sent_once_the_signature_has_arrived_and_updates_the_clients_file() {
            let old = noise(300_000);
            let new = changed(&old);
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), &new));

            request(&mut rig, "d1", "tree/a", ";tt=rsync");
            assert_eq!(
                rig.replies(),
                Vec::<Vec<u8>>::new(),
                "nothing is sent before the signature"
            );
            send_signature(&mut rig, "d1", &signature_of(&old), 1000);
            let got = packets(&rig.replies());

            let delta = delta_of(&got, "d1");
            assert!(
                delta.len() < new.len() / 4,
                "{} bytes of delta",
                delta.len()
            );
            assert_eq!(apply(&old, &delta), new);
        }

        #[test]
        fn the_last_bytes_of_the_signature_may_ride_on_end_data() {
            let old = noise(50_000);
            let new = changed(&old);
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), &new));
            request(&mut rig, "d1", "tree/a", ";tt=rsync");

            let signature = signature_of(&old);
            let (head, tail) = signature.split_at(signature.len() - 7);
            for chunk in head.chunks(4096) {
                rig.feed(&data("r1", "d1", chunk));
            }
            rig.feed(&end_data("r1", "d1", tail));

            let delta = delta_of(&packets(&rig.replies()), "d1");
            assert_eq!(apply(&old, &delta), new);
        }

        #[test]
        fn a_compressed_delta_is_one_zlib_stream_across_its_packets() {
            let old = noise(300_000);
            let new = changed(&old);
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), &new));
            request(&mut rig, "d1", "tree/a", ";tt=rsync;zip=zlib");

            send_signature(&mut rig, "d1", &signature_of(&old), 4096);
            let got = packets(&rig.replies());

            let compressed = delta_of(&got, "d1");
            assert_eq!(compressed.first(), Some(&0x78), "RFC 1950 header");
            let delta = inflate(&compressed).expect("a whole zlib stream");
            assert_eq!(apply(&old, &delta), new);
        }

        #[test]
        fn a_compressed_delta_that_needs_many_packets_arrives_whole() {
            // Nothing in common, so the delta is the file itself and does not
            // compress.
            let old = noise(20_000);
            let new = noise(200_000)[1000..].to_vec();
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), &new));
            request(&mut rig, "d1", "tree/a", ";tt=rsync;zip=zlib");

            send_signature(&mut rig, "d1", &signature_of(&old), 4096);
            let got = packets(&rig.replies());

            assert!(got.len() > 20, "{} packets", got.len());
            let delta = inflate(&delta_of(&got, "d1")).expect("a whole zlib stream");
            assert_eq!(apply(&old, &delta), new);
        }

        #[test]
        fn a_delta_adds_its_work_to_the_counter_and_no_pump_adds_more_than_the_bound() {
            use freminal_terminal_emulator::terminal_handler::rsync::MAX_RSYNC_BLOCK_SIZE;

            // A pump's delta work is the work limit (1 MiB) and one generator
            // step, which reads a block and hashes a block.
            const BOUND: u64 = (1 << 20) + 2 * (MAX_RSYNC_BLOCK_SIZE as u64) + 1;
            // The client has the file already, so the generator reads all of
            // it and strong-hashes every block that matches.
            let content = noise(6 << 20);
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), &content));
            request(&mut rig, "d1", "tree/a", ";tt=rsync");
            let signature = signature_of(&content);
            let start = rig.work();
            for chunk in signature.chunks(4096) {
                rig.feed(&data("r1", "d1", chunk));
            }
            assert_eq!(rig.work(), start, "taking a signature is not paced work");

            // The last packet completes the signature and the pump it
            // triggers starts the delta; the pumps after it finish it.
            let mut pumps = Vec::new();
            let before = rig.work();
            rig.feed(&end_data("r1", "d1", &[]));
            pumps.push(rig.work() - before);
            for _ in 0..200 {
                let before = rig.work();
                let progress = rig.pump_once();
                pumps.push(rig.work() - before);
                let _ = rig.drain();
                if !matches!(progress, PacedProgress::Yielded) {
                    break;
                }
            }

            assert!(pumps.iter().all(|&grown| grown <= BOUND), "{pumps:?}");
            assert!(
                pumps.iter().filter(|&&grown| grown > 0).count() >= 4,
                "the delta took several pumps: {pumps:?}"
            );
            assert!(
                rig.work() - start >= length(&content),
                "at least every byte of the file was read: {pumps:?}"
            );
        }

        #[test]
        fn a_client_that_already_has_the_file_gets_a_tiny_delta() {
            let content = noise(300_000);
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), &content));
            request(&mut rig, "d1", "tree/a", ";tt=rsync");

            send_signature(&mut rig, "d1", &signature_of(&content), 4096);
            let got = packets(&rig.replies());

            let delta = delta_of(&got, "d1");
            assert_eq!(got.len(), 1, "one packet");
            assert!(delta.len() < 64, "{} bytes of delta", delta.len());
            assert_eq!(apply(&content, &delta), content);
        }

        #[test]
        fn a_client_with_an_empty_file_is_sent_all_of_it() {
            let new = noise(10_000);
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), &new));
            request(&mut rig, "d1", "tree/a", ";tt=rsync");

            send_signature(&mut rig, "d1", &signature_of(b""), 4096);

            let delta = delta_of(&packets(&rig.replies()), "d1");
            assert_eq!(apply(b"", &delta), new);
        }

        #[test]
        fn an_empty_local_file_is_a_delta_that_makes_an_empty_file() {
            let old = noise(10_000);
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), b""));
            request(&mut rig, "d1", "tree/a", ";tt=rsync");

            send_signature(&mut rig, "d1", &signature_of(&old), 4096);

            let delta = delta_of(&packets(&rig.replies()), "d1");
            assert_eq!(apply(&old, &delta), b"");
        }

        // ── order ───────────────────────────────────────────────────────────

        #[test]
        fn a_request_waiting_for_its_signature_holds_the_requests_behind_it() {
            let old = noise(40_000);
            let new = changed(&old);
            let mut rig = listed(0, |tree| {
                write_file(&tree.join("a"), &new);
                write_file(&tree.join("b"), b"plain file");
            });
            request(&mut rig, "d1", "tree/a", ";tt=rsync");
            request(&mut rig, "d2", "tree/b", "");
            assert_eq!(
                rig.replies(),
                Vec::<Vec<u8>>::new(),
                "the second file waits for the first"
            );

            send_signature(&mut rig, "d1", &signature_of(&old), 4096);
            let got = packets(&rig.replies());

            let order: Vec<&str> = got.iter().map(|p| p.fid.as_str()).collect();
            let first = order.iter().take_while(|fid| **fid == "d1").count();
            assert!(first >= 1);
            assert_eq!(&order[first..], ["d2"], "served in the order asked");
            let delta: Vec<u8> = got[..first]
                .iter()
                .flat_map(|p| p.bytes.iter().copied())
                .collect();
            assert!(got[first - 1].last, "the delta ends before the next file");
            assert_eq!(apply(&old, &delta), new);
            assert_eq!(got[first].bytes, b"plain file");
        }

        #[test]
        fn a_signature_may_arrive_while_an_earlier_file_is_still_being_sent() {
            let old = noise(40_000);
            let new = changed(&old);
            let big = noise(5 * CHUNK);
            let mut rig = listed(0, |tree| {
                write_file(&tree.join("big"), &big);
                write_file(&tree.join("a"), &new);
            });
            request(&mut rig, "d1", "tree/big", "");
            request(&mut rig, "d2", "tree/a", ";tt=rsync");
            // The signature comes before the first file has gone out.
            send_signature(&mut rig, "d2", &signature_of(&old), 4096);

            let got = packets(&rig.replies());

            assert_eq!(got.iter().filter(|p| p.fid == "d1").count(), 5);
            assert!(
                got.iter().take(5).all(|p| p.fid == "d1"),
                "the first file goes first"
            );
            let delta = delta_of(&got[5..], "d2");
            assert_eq!(apply(&old, &delta), new);
        }

        #[test]
        fn two_deltas_are_served_one_after_the_other() {
            let old_a = noise(30_000);
            let new_a = changed(&old_a);
            let old_b = noise(20_000);
            let new_b = changed(&old_b);
            let mut rig = listed(0, |tree| {
                write_file(&tree.join("a"), &new_a);
                write_file(&tree.join("b"), &new_b);
            });
            request(&mut rig, "d1", "tree/a", ";tt=rsync");
            request(&mut rig, "d2", "tree/b", ";tt=rsync");
            // The later request's signature comes first.
            send_signature(&mut rig, "d2", &signature_of(&old_b), 4096);
            assert_eq!(rig.replies(), Vec::<Vec<u8>>::new(), "d1 is still first");
            send_signature(&mut rig, "d1", &signature_of(&old_a), 4096);

            let got = packets(&rig.replies());

            let split = got.iter().position(|p| p.fid == "d2").expect("d2 is sent");
            assert!(got[..split].iter().all(|p| p.fid == "d1"));
            assert!(got[split..].iter().all(|p| p.fid == "d2"));
            assert_eq!(apply(&old_a, &delta_of(&got[..split], "d1")), new_a);
            assert_eq!(apply(&old_b, &delta_of(&got[split..], "d2")), new_b);
        }

        // ── what is refused ─────────────────────────────────────────────────

        #[test]
        fn a_symlink_cannot_be_asked_for_as_a_delta() {
            let mut rig = listed(0, |tree| {
                write_file(&tree.join("a.txt"), b"x");
                symlink("a.txt", tree.join("rel"))
                    .unwrap_or_else(|error| panic!("symlink: {error}"));
            });

            let got = fetch(&mut rig, "d1", "tree/rel", ";tt=rsync");

            assert_refused(&got, "d1", PATH_REFUSED);
        }

        #[test]
        fn a_directory_and_an_unlisted_path_are_refused_as_deltas() {
            let mut rig = listed(0, |tree| {
                fs::create_dir(tree.join("sub")).unwrap_or_else(|error| panic!("dir: {error}"));
                write_file(&tree.join("a"), b"x");
            });

            let got = fetch(&mut rig, "d1", "tree/sub", ";tt=rsync");
            assert_refused(&got, "d1", PATH_REFUSED);
            let got = fetch(&mut rig, "d2", "nowhere", ";tt=rsync");
            assert_refused(&got, "d2", PATH_REFUSED);
        }

        #[test]
        fn data_for_a_file_that_is_not_waiting_for_a_signature_is_ignored() {
            let old = noise(20_000);
            let new = changed(&old);
            let mut rig = listed(0, |tree| {
                write_file(&tree.join("a"), &new);
                write_file(&tree.join("b"), b"plain");
            });
            request(&mut rig, "d1", "tree/a", ";tt=rsync");

            // Unknown, then a plain request's id, then a packet with no id.
            rig.feed(&data("r1", "nope", b"junk"));
            request(&mut rig, "d2", "tree/b", "");
            rig.feed(&data("r1", "d2", b"junk"));
            rig.feed("ac=data;id=r1;d=anVuaw");
            assert_eq!(rig.replies(), Vec::<Vec<u8>>::new(), "nothing is said");

            send_signature(&mut rig, "d1", &signature_of(&old), 4096);
            // A packet after the signature is complete changes nothing.
            rig.feed(&data("r1", "d1", b"late"));
            rig.feed(&end_data("r1", "d1", b"later"));
            let got = packets(&rig.replies());

            let split = got.iter().position(|p| p.fid == "d2").expect("d2 is sent");
            assert_eq!(apply(&old, &delta_of(&got[..split], "d1")), new);
            assert_eq!(got[split].bytes, b"plain");
            assert_eq!(got.len(), split + 1);
        }

        #[test]
        fn a_malformed_signature_fails_that_file_and_the_next_request_is_served() {
            let mut rig = listed(0, |tree| {
                write_file(&tree.join("a"), b"local");
                write_file(&tree.join("b"), b"plain");
            });
            // A header with a type field that is not zero.
            let mut bad = vec![1, 0, 0, 0, 0, 0, 0, 0];
            bad.extend_from_slice(&4096_u32.to_le_bytes());
            request(&mut rig, "d1", "tree/a", ";tt=rsync");
            request(&mut rig, "d2", "tree/b", "");

            rig.feed(&data("r1", "d1", &bad));
            rig.feed(&data("r1", "d1", &[0; 20]));
            rig.feed(&end_data("r1", "d1", &[]));
            let got = rig.replies();

            assert_eq!(
                got,
                [
                    status_bytes("r1", Some("d1"), INVALID_DATA, None),
                    reply_wire(true, "r1", "d2", b"plain"),
                ]
            );
        }

        /// A listed rig with a delta requested as `d1` for a local file.
        fn requesting() -> Rig {
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"local"));
            request(&mut rig, "d1", "tree/a", ";tt=rsync");
            rig
        }

        #[test]
        fn a_signature_that_is_cut_short_or_missing_its_header_fails_that_file() {
            let signature = signature_of(&noise(5000));

            let mut rig = requesting();
            rig.feed(&data("r1", "d1", &signature[..signature.len() - 3]));
            rig.feed(&end_data("r1", "d1", &[]));
            assert_refused(&rig.replies(), "d1", INVALID_DATA);

            let mut rig = requesting();
            rig.feed(&end_data("r1", "d1", &[]));
            assert_refused(&rig.replies(), "d1", INVALID_DATA);

            let mut rig = requesting();
            rig.feed(&end_data("r1", "d1", &signature[..11]));
            assert_refused(&rig.replies(), "d1", INVALID_DATA);
        }

        #[test]
        fn a_signature_entry_out_of_order_fails_that_file_at_once() {
            let signature = signature_of(&noise(5000));
            let mut rig = requesting();

            rig.feed(&data("r1", "d1", &signature[..12]));
            rig.feed(&data("r1", "d1", &signature[12 + 20..12 + 40]));

            assert_refused(&rig.replies(), "d1", INVALID_DATA);
        }

        #[test]
        fn a_data_packet_that_is_not_base64_fails_that_file() {
            let mut rig = requesting();

            rig.feed("ac=data;id=r1;fid=d1;d=!!not base64!!");

            assert_refused(&rig.replies(), "d1", INVALID_DATA);
        }

        #[test]
        fn a_signature_over_the_cap_is_refused_and_the_next_request_is_served() {
            let mut rig = listed_capped(TEST_CAP, |tree| {
                write_file(&tree.join("a"), b"local");
                write_file(&tree.join("b"), b"plain");
            });
            request(&mut rig, "d1", "tree/a", ";tt=rsync");
            request(&mut rig, "d2", "tree/b", "");

            let signature = long_signature(TEST_CAP + 8192);
            for chunk in signature.chunks(CHUNK) {
                rig.feed(&data("r1", "d1", chunk));
            }
            rig.feed(&end_data("r1", "d1", &[]));
            let got = rig.replies();

            assert_eq!(
                got,
                [
                    status_bytes("r1", Some("d1"), TOO_LARGE, None),
                    reply_wire(true, "r1", "d2", b"plain"),
                ]
            );
        }

        #[test]
        fn a_signature_of_exactly_the_cap_is_taken_and_one_entry_more_is_refused() {
            // A header and a thousand entries: 20,012 bytes of stream. The cap
            // counts what the packets are charged, which is 32 bytes for each
            // 20 of stream (twice the 16-byte parsed entry), rounded up per
            // packet, so the exact cap is the sum of the charges of the
            // packets this stream is sent in.
            let wire = 12 + 20 * 1000;
            let charged = |signature: &[u8]| -> usize {
                signature
                    .chunks(CHUNK)
                    .map(|chunk| {
                        usize::try_from(signature_charge(length(chunk))).unwrap_or(usize::MAX)
                    })
                    .sum()
            };
            let cap = charged(&long_signature(wire));
            assert!(cap > wire, "a charge is more than the stream: {cap}");
            for (extra, refused) in [(0, false), (20, true)] {
                let mut rig = listed_capped(cap, |tree| write_file(&tree.join("a"), b"local"));
                request(&mut rig, "d1", "tree/a", ";tt=rsync");

                // One more entry adds at least its own 32-byte charge.
                let signature = long_signature(wire + extra);
                assert_eq!(signature.len(), wire + extra);
                assert_eq!(charged(&signature) > cap, refused);
                for chunk in signature.chunks(CHUNK) {
                    rig.feed(&data("r1", "d1", chunk));
                }
                rig.feed(&end_data("r1", "d1", &[]));
                let got = rig.replies();

                if refused {
                    assert_refused(&got, "d1", TOO_LARGE);
                } else {
                    let sent = packets(&got);
                    assert_eq!(sent.len(), 1, "the delta of a short file, and nothing else");
                    assert!(sent[0].last);
                }
            }
        }

        #[test]
        fn signatures_waiting_together_are_held_to_one_cap_between_them() {
            let mut rig = listed_capped(TEST_CAP, |tree| {
                write_file(&tree.join("a"), b"local a");
                write_file(&tree.join("b"), b"local b");
            });
            request(&mut rig, "d1", "tree/a", ";tt=rsync");
            request(&mut rig, "d2", "tree/b", ";tt=rsync");

            // Each is under the cap alone, and the two together are over it.
            let signature = long_signature(TEST_CAP / 2 + 4096);
            for fid in ["d1", "d2"] {
                for chunk in signature.chunks(CHUNK) {
                    rig.feed(&data("r1", fid, chunk));
                }
            }
            rig.feed(&end_data("r1", "d1", &[]));
            let got = rig.replies();

            let texts: Vec<String> = got
                .iter()
                .filter(|raw| !is_packet(raw))
                .map(|raw| status_text(raw))
                .collect();
            assert_eq!(texts, [TOO_LARGE], "only the second was refused");
            assert_eq!(
                got.last(),
                Some(&status_bytes("r1", Some("d2"), TOO_LARGE, None)),
                "after the first file's delta"
            );
            let first = delta_of(&packets(&got[..got.len() - 1]), "d1");
            assert!(first.len() >= 16, "the first file's delta was sent whole");
        }

        /// A rig with `r1` and `r2` both listing `home/tree` (files `a` and
        /// `b`), whose sessions together hold at most [`TEST_CAP`] bytes of
        /// signature.
        fn two_sessions_listed() -> Rig {
            let mut rig = Rig::asking();
            rig.state
                .handler
                .set_file_transfer_signature_cap(u64::try_from(TEST_CAP).unwrap_or(u64::MAX));
            let tree = rig.home().join("tree");
            fs::create_dir(&tree).unwrap_or_else(|error| panic!("dir: {error}"));
            write_file(&tree.join("a"), b"local a");
            write_file(&tree.join("b"), b"local b");
            for id in ["r1", "r2"] {
                let _ = start(&mut rig, id, 0, &["~/tree"]);
            }
            rig
        }

        /// Ask session `id` for `name` of the tree by rsync, as `fid`.
        fn request_rsync(rig: &mut Rig, id: &str, fid: &str, name: &str) {
            let path = rig.home().join("tree").join(name);
            let path = path
                .to_str()
                .unwrap_or_else(|| panic!("a UTF-8 path in the test"))
                .to_owned();
            rig.feed(&format!("{};tt=rsync", file(id, fid, &path)));
        }

        /// Send `signature` for `fid` of session `id`, without ending it.
        fn send_part(rig: &mut Rig, id: &str, fid: &str, signature: &[u8]) {
            for chunk in signature.chunks(CHUNK) {
                rig.feed(&data(id, fid, chunk));
            }
        }

        /// Session `r1` holds more than half the pane's signature room.
        fn first_holds_over_half(rig: &mut Rig) {
            request_rsync(rig, "r1", "d1", "a");
            send_part(rig, "r1", "d1", &long_signature(TEST_CAP / 2 + 4096));
            assert!(rig.replies().is_empty(), "the first is taken and waits");
        }

        #[test]
        fn a_second_sessions_signature_is_refused_once_the_first_holds_the_pane_cap() {
            let mut rig = two_sessions_listed();
            first_holds_over_half(&mut rig);

            request_rsync(&mut rig, "r2", "d1", "b");
            send_part(&mut rig, "r2", "d1", &long_signature(TEST_CAP / 2 + 4096));
            let got = rig.replies();

            assert_eq!(got, [status_bytes("r2", Some("d1"), TOO_LARGE, None)]);
        }

        #[test]
        fn a_second_sessions_signature_is_taken_once_the_first_job_has_ended() {
            let mut rig = two_sessions_listed();
            first_holds_over_half(&mut rig);
            rig.feed(&end_data("r1", "d1", &[]));
            let first = rig.replies();
            assert!(!first.is_empty() && first.iter().all(|raw| is_packet(raw)));

            request_rsync(&mut rig, "r2", "d1", "b");
            send_part(&mut rig, "r2", "d1", &long_signature(TEST_CAP / 2 + 4096));
            rig.feed(&end_data("r2", "d1", &[]));
            let got = rig.replies();

            assert!(!got.is_empty(), "the delta of the second file was sent");
            assert!(got.iter().all(|raw| is_packet(raw)), "and not refused");
        }

        #[test]
        fn a_second_sessions_signature_is_taken_once_the_first_session_has_ended() {
            let mut rig = two_sessions_listed();
            first_holds_over_half(&mut rig);
            rig.feed("ac=cancel;id=r1");
            let _ = rig.replies();

            request_rsync(&mut rig, "r2", "d1", "b");
            send_part(&mut rig, "r2", "d1", &long_signature(TEST_CAP / 2 + 4096));
            rig.feed(&end_data("r2", "d1", &[]));
            let got = rig.replies();

            assert!(!got.is_empty(), "the delta of the second file was sent");
            assert!(got.iter().all(|raw| is_packet(raw)), "and not refused");
        }

        // ── what changed since the listing ──────────────────────────────────

        #[test]
        fn a_file_replaced_after_the_listing_is_refused_once_the_signature_is_in() {
            let old = noise(5000);
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"listed"));
            let path = tree_file(&rig, "a");
            write_file(&tree_file(&rig, "a.next"), b"REPLACED");
            fs::rename(tree_file(&rig, "a.next"), &path)
                .unwrap_or_else(|error| panic!("rename: {error}"));
            request_at(&mut rig, "d1", &path, ";tt=rsync");

            send_signature(&mut rig, "d1", &signature_of(&old), 4096);
            let got = rig.replies();

            assert_refused(&got, "d1", PATH_REFUSED);
        }

        #[test]
        fn a_file_that_has_gone_is_a_read_error_once_the_signature_is_in() {
            let old = noise(5000);
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"listed"));
            request(&mut rig, "d1", "tree/a", ";tt=rsync");
            fs::remove_file(tree_file(&rig, "a")).unwrap_or_else(|error| panic!("remove: {error}"));

            send_signature(&mut rig, "d1", &signature_of(&old), 4096);

            assert_refused(&rig.replies(), "d1", READ_FAILED);
        }

        // ── pacing ──────────────────────────────────────────────────────────

        #[test]
        fn a_large_file_is_read_a_bounded_amount_per_pump() {
            const LEN: usize = 8 << 20;
            let content = noise(LEN);
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), &content));
            request(&mut rig, "d1", "tree/a", ";tt=rsync");
            send_signature(&mut rig, "d1", &signature_of(&content), 4096);

            // The writer takes everything at once, so only the file's own
            // reading limits a pump. Count how often the source gave the
            // thread back.
            let mut yields = 0;
            let mut raw = rig.drain();
            for _ in 0..1000 {
                let progress = rig.pump_once();
                raw.extend(rig.drain());
                match progress {
                    PacedProgress::Yielded => yields += 1,
                    PacedProgress::Idle | PacedProgress::Blocked => break,
                }
            }

            assert!(
                yields >= 7,
                "8 MiB read in {yields} yields: one pump read without bound"
            );
            let delta = delta_of(&packets(&raw), "d1");
            assert_eq!(apply(&content, &delta), content);
        }

        #[test]
        fn a_compressed_delta_of_a_large_file_is_read_a_bounded_amount_per_pump() {
            const LEN: usize = 8 << 20;
            let content = noise(LEN);
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), &content));
            request(&mut rig, "d1", "tree/a", ";tt=rsync;zip=zlib");
            send_signature(&mut rig, "d1", &signature_of(&content), 4096);

            let mut yields = 0;
            let mut raw = rig.drain();
            for _ in 0..1000 {
                let progress = rig.pump_once();
                raw.extend(rig.drain());
                match progress {
                    PacedProgress::Yielded => yields += 1,
                    PacedProgress::Idle | PacedProgress::Blocked => break,
                }
            }

            assert!(yields >= 7, "8 MiB read in {yields} yields");
            let delta = inflate(&delta_of(&packets(&raw), "d1")).expect("a whole zlib stream");
            assert_eq!(apply(&content, &delta), content);
        }

        #[test]
        fn a_stalled_writer_loses_nothing_of_a_delta() {
            // A literal-heavy delta (many packets) through a queue that holds
            // two replies, drained one at a time.
            let old = noise(20_000);
            let new = noise(200_000)[500..].to_vec();
            let mut rig = Rig::with(FileTransferPolicy::Ask, 2);
            let tree = rig.home().join("tree");
            fs::create_dir(&tree).unwrap_or_else(|error| panic!("dir: {error}"));
            write_file(&tree.join("a"), &new);
            let _ = start(&mut rig, "r1", 0, &["~/tree"]);
            request_at(&mut rig, "d1", &tree.join("a"), ";tt=rsync");
            send_signature(&mut rig, "d1", &signature_of(&old), 4096);

            let mut raw = Vec::new();
            let mut stalled = false;
            for _ in 0..10_000 {
                let progress = rig.pump_once();
                stalled |= progress == PacedProgress::Blocked;
                let got = rig.drain();
                assert!(got.len() <= 2, "the queue holds two replies");
                raw.extend(got);
                if progress == PacedProgress::Idle {
                    break;
                }
            }

            assert!(stalled, "the writer was behind at some point");
            let delta = delta_of(&packets(&raw), "d1");
            assert_eq!(apply(&old, &delta), new);
        }

        // ── ending a session ────────────────────────────────────────────────

        #[test]
        #[cfg(target_os = "linux")]
        fn finish_drops_a_job_that_is_waiting_for_its_signature() {
            let mut rig = listed(0, |tree| write_file(&tree.join("a"), b"local"));
            request(&mut rig, "d1", "tree/a", ";tt=rsync");
            rig.feed(&data("r1", "d1", &signature_of(&noise(1000))[..100]));

            rig.feed("ac=finish;id=r1");
            send_signature(&mut rig, "d1", &signature_of(&noise(1000)), 4096);

            assert_eq!(rig.replies(), Vec::<Vec<u8>>::new(), "the session is gone");
            assert_eq!(descriptors_below(rig.home()), 0);
        }

        // ── quiet levels ────────────────────────────────────────────────────

        #[test]
        fn a_refused_signature_is_hidden_at_quiet_two_and_the_delta_still_flows() {
            let old = noise(20_000);
            let new = changed(&old);
            let mut rig = listed(2, |tree| {
                write_file(&tree.join("a"), &new);
                write_file(&tree.join("b"), b"local");
            });
            request(&mut rig, "d1", "tree/a", ";tt=rsync");
            request(&mut rig, "d2", "tree/b", ";tt=rsync");
            rig.feed(&data("r1", "d2", &[7; 12]));
            rig.feed(&end_data("r1", "d2", &[]));
            send_signature(&mut rig, "d1", &signature_of(&old), 4096);

            let got = packets(&rig.replies());

            assert_eq!(apply(&old, &delta_of(&got, "d1")), new);
        }

        // ── logs ────────────────────────────────────────────────────────────

        #[test]
        fn nothing_from_a_delta_reaches_a_log_line() {
            let old = noise(20_000);
            let new = changed(&old);
            let mut rig = Rig::asking();
            let tree = rig.home().join("treeSECRETDIR");
            fs::create_dir(&tree).unwrap_or_else(|error| panic!("dir: {error}"));
            write_file(&tree.join("fileSECRETNAME"), &new);
            symlink("targetSECRETLINK", tree.join("linkSECRETNAME"))
                .unwrap_or_else(|error| panic!("symlink: {error}"));
            let signature = signature_of(&old);
            let events = log_capture::capture(|| {
                let _ = start(&mut rig, "r1", 0, &["~/treeSECRETDIR"]);
                request_at(
                    &mut rig,
                    "FIDSECRET1",
                    &tree.join("fileSECRETNAME"),
                    ";tt=rsync",
                );
                request_at(
                    &mut rig,
                    "FIDSECRET2",
                    &tree.join("linkSECRETNAME"),
                    ";tt=rsync",
                );
                request_at(
                    &mut rig,
                    "FIDSECRET3",
                    &tree.join("fileSECRETNAME"),
                    ";tt=rsync",
                );
                for fid in ["FIDSECRET1", "FIDSECRET3", "FIDSECRET2", "FIDSECRET9"] {
                    for chunk in signature.chunks(CHUNK) {
                        rig.feed(&data("r1", fid, chunk));
                    }
                    rig.feed(&end_data("r1", fid, &[]));
                }
                rig.feed(&data("r1", "FIDSECRET3", &[9; 30]));
                request_at(
                    &mut rig,
                    "FIDSECRET4",
                    &tree.join("fileSECRETNAME"),
                    ";tt=rsync",
                );
                rig.feed(&data("r1", "FIDSECRET4", &[0xFF; 40]));
                let _ = rig.replies();
                rig.feed("ac=finish;id=r1");
            });
            assert_ne!(events.len(), 0);
            for (_, text) in &events {
                for secret in ["SECRET", "r1"] {
                    assert!(!text.contains(secret), "{secret} in log line {text:?}");
                }
                assert!(
                    !text.contains(&rig.home().to_string_lossy().into_owned()),
                    "the home path in {text:?}"
                );
            }
            assert!(log_capture::warnings(&events).is_empty(), "{events:?}");
        }
    }
}

// ── logs: every session path, through the whole parser ──────────────────────

/// One run of every kind of session at trace level, with a distinctive marker
/// in every id, file id, name, link target, data body and password. No log
/// line and no entry of the parser's recent-bytes ring may carry a marker, raw
/// or as the base64 the wire would have carried it.
#[cfg(unix)]
mod log_audit {
    use std::{fs, io::Cursor, os::unix::fs::symlink};

    use freminal_terminal_emulator::terminal_handler::rsync::{
        DeltaGenerator, Progress, SignatureWriter, default_block_size,
    };

    use super::*;

    const PASSWORD: &str = "PWPASSMARK";

    /// The text of every marker, as the stream carries it.
    const MARKERS: &[&str] = &[
        "IDBYPASSMARK",
        "IDWRONGPWMARK",
        "IDSENDMARK",
        "IDCANCELMARK",
        "IDDENYMARK",
        "IDRECVMARK",
        "FIDBYPASSMARK",
        "FIDFILEMARK",
        "FIDDIRMARK",
        "FIDSYMMARK",
        "FIDHARDMARK",
        "FIDZIPMARK",
        "FIDBADZIPMARK",
        "FIDESCMARK",
        "FIDRSYNCMARK",
        "FIDGHOSTMARK",
        "FIDCANCELMARK",
        "FIDRECVPLAINMARK",
        "FIDRECVZIPMARK",
        "FIDRECVRSYNCMARK",
        "FIDRECVOUTSIDEMARK",
        "FIDRECVMISSINGMARK",
        "NAMEBYPASSMARK",
        "NAMEFILEMARK",
        "NAMEDIRMARK",
        "NAMESYMMARK",
        "NAMEHARDMARK",
        "NAMEZIPMARK",
        "NAMEBADZIPMARK",
        "NAMEESCMARK",
        "NAMERSYNCMARK",
        "NAMECANCELMARK",
        "NAMETREEMARK",
        "NAMERECVPLAINMARK",
        "NAMERECVRSYNCMARK",
        "NAMERECVLINKMARK",
        "NAMEOUTSIDEMARK",
        "NAMEMISSINGMARK",
        "TARGETSYMMARK",
        "TARGETRECVMARK",
        "DATABYPASSMARK",
        "DATAFILEMARK",
        "DATAZIPMARK",
        "DATABADZIPMARK",
        "DATAGHOSTMARK",
        "DATAOLDMARK",
        "DATANEWMARK",
        "DATACANCELMARK",
        "DATARECVMARK",
        "DATARECVNEWMARK",
        "DATARECVOLDMARK",
        PASSWORD,
        "PWWRONGMARK",
    ];

    /// The marker as the wire could have carried it inside a base64 field: the
    /// bytes whose value does not depend on what surrounds the marker, for
    /// each of the three alignments.
    fn base64_forms(marker: &str) -> Vec<String> {
        (0..3_usize)
            .map(|lead| {
                let mut bytes = vec![b'x'; lead];
                bytes.extend_from_slice(marker.as_bytes());
                let text = base64::encode_unpadded(&bytes);
                let from = lead * 8 / 6;
                let to = text.len().saturating_sub(2);
                text.get(from..to).unwrap_or_default().to_owned()
            })
            .collect()
    }

    /// A session driver that records the parser's recent-bytes ring after every
    /// command.
    struct Audited {
        rig: Rig,
        ring: Vec<String>,
    }

    impl Audited {
        fn new() -> Self {
            Self {
                rig: Rig::asking_with_password(PASSWORD),
                ring: Vec::new(),
            }
        }

        fn feed(&mut self, body: &str) {
            self.rig.feed(body);
            self.ring.push(self.rig.state.parser.current_trace_str());
        }

        /// Let the user answer the oldest prompt, then read what the client
        /// hears.
        fn answer_and_read(&mut self, decision: ConsentDecision) -> Vec<Vec<u8>> {
            let ids = self.rig.requested_ids();
            self.rig.answer(ids[0], decision);
            self.rig.replies()
        }

        /// Start send session `id` and let the user allow it.
        fn open_send(&mut self, id: &str) {
            self.feed(&send(id, 0));
            let _ = self.answer_and_read(ConsentDecision::Allowed);
        }
    }

    /// `len` bytes that do not repeat, after `head`.
    fn noise_after(head: &[u8], len: usize) -> Vec<u8> {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut out = head.to_vec();
        out.extend((0..len).map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[3]
        }));
        out
    }

    fn signature_of(old: &[u8]) -> Vec<u8> {
        let mut writer = SignatureWriter::new(
            Cursor::new(old.to_vec()),
            default_block_size(u64::try_from(old.len()).unwrap_or(u64::MAX)),
        )
        .unwrap_or_else(|error| panic!("signature writer: {error}"));
        let mut out = Vec::new();
        loop {
            match writer.fill(&mut out, 1 << 20) {
                Ok(Progress::More) => {}
                Ok(Progress::Done) => return out,
                Err(error) => panic!("signature: {error}"),
            }
        }
    }

    /// The delta that turns the file `signature` describes into `new`.
    fn delta_against(signature: &[u8], new: &[u8]) -> Vec<u8> {
        let mut parser =
            freminal_terminal_emulator::terminal_handler::rsync::SignatureParser::new();
        parser
            .feed(signature)
            .unwrap_or_else(|error| panic!("parse signature: {error}"));
        let parsed = parser
            .finish()
            .unwrap_or_else(|error| panic!("finish signature: {error}"));
        let mut generator = DeltaGenerator::new(parsed, Cursor::new(new.to_vec()))
            .unwrap_or_else(|error| panic!("delta generator: {error}"));
        let mut delta = Vec::new();
        loop {
            match generator.fill(&mut delta, 1 << 20) {
                Ok(Progress::More) => {}
                Ok(Progress::Done) => return delta,
                Err(error) => panic!("delta: {error}"),
            }
        }
    }

    /// The bytes of the `data` and `end_data` replies among `replies`.
    fn data_bytes(replies: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        for raw in replies {
            let text = String::from_utf8_lossy(raw);
            let Some(body) = text
                .strip_prefix("\x1b]5113;")
                .and_then(|rest| rest.strip_suffix("\x1b\\"))
            else {
                continue;
            };
            let is_data = body.starts_with("ac=data;") || body.starts_with("ac=end_data;");
            let payload = body.split(';').find_map(|item| item.strip_prefix("d="));
            if let (true, Some(payload)) = (is_data, payload) {
                out.extend(
                    base64::decode(payload.as_bytes())
                        .unwrap_or_else(|error| panic!("reply data: {error:?}")),
                );
            }
        }
        out
    }

    /// The client's signature for a receive session, as 4096-byte packets.
    fn feed_signature(session: &mut Audited, id: &str, fid: &str, signature: &[u8]) {
        let chunks: Vec<&[u8]> = signature.chunks(4096).collect();
        for (n, chunk) in chunks.iter().enumerate() {
            if n + 1 == chunks.len() {
                session.feed(&end_data(id, fid, chunk));
            } else {
                session.feed(&data(id, fid, chunk));
            }
        }
    }

    /// Every send path: the password bypass and a wrong password, a consent
    /// that is allowed, one that is denied and one that is cancelled; a file,
    /// a directory, symlinks, hard links, compressed data, an rsync delta,
    /// a refused path and error replies.
    fn drive_send(session: &mut Audited) {
        // A matching password skips the prompt.
        let pw = pw_for("IDBYPASSMARK", PASSWORD);
        session.feed(&format!("ac=send;id=IDBYPASSMARK;q=0;pw={pw}"));
        session.feed(&file("IDBYPASSMARK", "FIDBYPASSMARK", "NAMEBYPASSMARK.txt"));
        session.feed(&end_data(
            "IDBYPASSMARK",
            "FIDBYPASSMARK",
            b"DATABYPASSMARK",
        ));
        session.feed("ac=finish;id=IDBYPASSMARK");
        let _ = session.rig.replies();

        // A wrong password is refused, and does not start a session.
        let wrong = b64("sha256:PWWRONGMARK");
        session.feed(&format!("ac=send;id=IDWRONGPWMARK;q=0;pw={wrong}"));
        let _ = session.rig.replies();

        // A consent the user denies.
        session.feed(&send("IDDENYMARK", 0));
        let _ = session.answer_and_read(ConsentDecision::Denied);

        // A consent the user allows, with one of everything.
        session.open_send("IDSENDMARK");
        let id = "IDSENDMARK";
        session.feed(&file(id, "FIDFILEMARK", "NAMEFILEMARK.txt"));
        session.feed(&data(id, "FIDFILEMARK", b"DATAFILEMARK"));
        session.feed(&end_data(id, "FIDFILEMARK", b"DATAFILEMARK"));
        session.feed(&file_with(id, "FIDDIRMARK", "NAMEDIRMARK", "ft=directory"));
        session.feed(&file_with(
            id,
            "FIDSYMMARK",
            "NAMEDIRMARK/NAMESYMMARK",
            "ft=symlink",
        ));
        session.feed(&end_data(id, "FIDSYMMARK", b"path:TARGETSYMMARK"));
        session.feed(&file_with(
            id,
            "FIDHARDMARK",
            "NAMEDIRMARK/NAMEHARDMARK",
            "ft=link",
        ));
        session.feed(&end_data(id, "FIDHARDMARK", b"fid:FIDFILEMARK"));
        session.feed(&file_with(id, "FIDZIPMARK", "NAMEZIPMARK", "zip=zlib"));
        session.feed(&end_data(
            id,
            "FIDZIPMARK",
            &zlib(b"DATAZIPMARK DATAZIPMARK"),
        ));
        session.feed(&file_with(
            id,
            "FIDBADZIPMARK",
            "NAMEBADZIPMARK",
            "zip=zlib",
        ));
        session.feed(&end_data(id, "FIDBADZIPMARK", b"not zlib DATABADZIPMARK"));
        session.feed(&file(id, "FIDESCMARK", "../NAMEESCMARK"));
        session.feed(&data(id, "FIDGHOSTMARK", b"DATAGHOSTMARK"));
        session.feed(&file(id, "FIDFILEMARK", "NAMEFILEMARK.txt"));
        let _ = session.rig.replies();

        // An rsync update of a file that is already there.
        let old = noise_after(b"DATAOLDMARK", 70_000);
        fs::write(session.rig.home().join("NAMERSYNCMARK.bin"), &old)
            .unwrap_or_else(|error| panic!("write the old file: {error}"));
        session.feed(&file_with(
            id,
            "FIDRSYNCMARK",
            "NAMERSYNCMARK.bin",
            "tt=rsync",
        ));
        let signature = data_bytes(&session.rig.replies());
        assert!(!signature.is_empty(), "the client was offered a signature");
        let mut new = old;
        new.extend_from_slice(b"DATANEWMARK");
        let delta = delta_against(&signature, &new);
        for (n, chunk) in delta.chunks(4096).enumerate() {
            let last = (n + 1) * 4096 >= delta.len();
            session.feed(&if last {
                end_data(id, "FIDRSYNCMARK", chunk)
            } else {
                data(id, "FIDRSYNCMARK", chunk)
            });
        }
        let _ = session.rig.replies();
        session.feed("ac=finish;id=IDSENDMARK");
        let _ = session.rig.replies();

        // A session cancelled with a file half sent.
        session.open_send("IDCANCELMARK");
        session.feed(&file("IDCANCELMARK", "FIDCANCELMARK", "NAMECANCELMARK"));
        session.feed(&data("IDCANCELMARK", "FIDCANCELMARK", b"DATACANCELMARK"));
        session.feed("ac=cancel;id=IDCANCELMARK");
        let _ = session.rig.replies();
    }

    /// Receive: a listing, plain, compressed and rsync data, a path outside
    /// the allowed root, a missing path, and finish.
    fn drive_receive(session: &mut Audited) {
        let tree = session.rig.home().join("NAMETREEMARK");
        fs::create_dir(&tree).unwrap_or_else(|error| panic!("dir: {error}"));
        fs::write(tree.join("NAMERECVPLAINMARK"), b"DATARECVMARK")
            .unwrap_or_else(|error| panic!("write: {error}"));
        let old = noise_after(b"DATARECVOLDMARK", 30_000);
        let mut new = old.clone();
        new.extend_from_slice(b"DATARECVNEWMARK");
        fs::write(tree.join("NAMERECVRSYNCMARK"), &new)
            .unwrap_or_else(|error| panic!("write: {error}"));
        symlink("TARGETRECVMARK", tree.join("NAMERECVLINKMARK"))
            .unwrap_or_else(|error| panic!("symlink: {error}"));

        let id = "IDRECVMARK";
        session.feed(&receive(id, "2", 0));
        session.feed(&file(id, "FIDRECVSPEC1", "~/NAMETREEMARK"));
        session.feed(&file(id, "FIDRECVSPEC2", "~/NAMEMISSINGMARK"));
        let _ = session.answer_and_read(ConsentDecision::Allowed);

        let request = |session: &mut Audited, fid: &str, path: &Path, extra: &str| {
            let path = path
                .to_str()
                .unwrap_or_else(|| panic!("a UTF-8 path in the test"));
            session.feed(&format!("{}{extra}", file(id, fid, path)));
            let _ = session.rig.replies();
        };
        request(
            session,
            "FIDRECVPLAINMARK",
            &tree.join("NAMERECVPLAINMARK"),
            "",
        );
        request(
            session,
            "FIDRECVZIPMARK",
            &tree.join("NAMERECVPLAINMARK"),
            ";zip=zlib",
        );
        request(
            session,
            "FIDRECVRSYNCMARK",
            &tree.join("NAMERECVRSYNCMARK"),
            ";tt=rsync",
        );
        feed_signature(session, id, "FIDRECVRSYNCMARK", &signature_of(&old));
        let _ = session.rig.replies();
        request(
            session,
            "FIDRECVOUTSIDEMARK",
            Path::new("/NAMEOUTSIDEMARK"),
            "",
        );
        request(
            session,
            "FIDRECVMISSINGMARK",
            &tree.join("NAMEMISSINGMARK"),
            "",
        );
        session.feed("ac=finish;id=IDRECVMARK");
        let _ = session.rig.replies();
    }

    #[test]
    fn no_session_path_puts_a_name_data_id_or_password_in_a_log_or_the_trace_ring() {
        let mut session = Audited::new();
        let events = log_capture::capture(|| {
            drive_send(&mut session);
            drive_receive(&mut session);
        });

        assert!(
            events.iter().any(|(_, text)| text.contains("OSC 5113")),
            "the handler logs what it did: {events:?}"
        );
        assert!(
            session.ring.iter().any(|ring| ring.contains("redacted")),
            "the trace ring was observed holding redacted sequences: {:?}",
            session.ring
        );

        let home = session.rig.home().to_string_lossy().into_owned();
        let mut secrets: Vec<String> = MARKERS.iter().map(|marker| (*marker).to_owned()).collect();
        secrets.push(home);
        secrets.push(pw_for("IDBYPASSMARK", PASSWORD));
        for marker in MARKERS {
            secrets.extend(base64_forms(marker));
        }

        let lines = events
            .iter()
            .map(|(_, text)| text.as_str())
            .chain(session.ring.iter().map(String::as_str));
        for line in lines {
            for secret in &secrets {
                assert!(!line.contains(secret.as_str()), "{secret} in {line:?}");
            }
        }
        assert!(log_capture::warnings(&events).is_empty(), "{events:?}");
    }
}

// ── a packet the parser rejects ─────────────────────────────────────────────

#[test]
fn a_packet_the_parser_rejects_fails_the_open_file_and_the_destination_keeps_its_content() {
    let mut rig = Rig::accepted("s1", 2);
    std::fs::write(rig.home().join("out.txt"), b"old")
        .unwrap_or_else(|error| panic!("old: {error}"));

    rig.feed(&file("s1", "f1", "out.txt"));
    rig.feed(&data("s1", "f1", b"A"));
    // `gzip` is not a compression the protocol knows, so the whole command is
    // refused before any session sees it.
    rig.feed("ac=data;id=s1;fid=f1;zip=gzip;d=Qg");
    rig.feed(&end_data("s1", "f1", b"C"));
    rig.feed("ac=finish;id=s1");

    assert_eq!(
        std::fs::read(rig.home().join("out.txt")).unwrap_or_else(|error| panic!("read: {error}")),
        b"old",
        "nothing is completed from the packets that remain"
    );
    assert_eq!(entries(rig.home()), ["out.txt"], "no staged name remains");
}

#[test]
fn three_valid_packets_commit_over_an_existing_destination() {
    let mut rig = Rig::accepted("s1", 2);
    std::fs::write(rig.home().join("out.txt"), b"old")
        .unwrap_or_else(|error| panic!("old: {error}"));

    rig.feed(&file("s1", "f1", "out.txt"));
    rig.feed(&data("s1", "f1", b"A"));
    rig.feed(&data("s1", "f1", b"B"));
    rig.feed(&end_data("s1", "f1", b"C"));
    rig.feed("ac=finish;id=s1");

    assert_eq!(
        std::fs::read(rig.home().join("out.txt")).unwrap_or_else(|error| panic!("read: {error}")),
        b"ABC"
    );
    assert_eq!(entries(rig.home()), ["out.txt"]);
}

// ── commit order ────────────────────────────────────────────────────────────

#[test]
#[cfg(unix)]
fn directory_metadata_is_applied_deepest_first_by_where_the_directories_really_are() {
    use std::os::unix::fs::PermissionsExt;

    let mut rig = Rig::accepted("s1", 0);
    let home = rig.home().to_path_buf();
    // `long/path/alias` is a link inside home to `real`, so the name of the
    // parent below is longer than the name of its own child.
    std::fs::create_dir(home.join("real")).expect("seed");
    std::fs::create_dir_all(home.join("long/path")).expect("seed");
    std::os::unix::fs::symlink("../../real", home.join("long/path/alias")).expect("seed");
    put_directory(&mut rig, "p", "long/path/alias/p", "prm=0");
    put_directory(
        &mut rig,
        "c",
        "real/p/c",
        &format!("prm={};mod=1500000000000000000", 0o750),
    );
    let _ = rig.replies();

    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());

    let parent = home.join("real/p");
    let parent_mode = mode_of(&parent);
    // Restore search so the temporary home can be removed.
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).expect("restore");
    assert_eq!(parent_mode, 0, "the parent was set last");
    assert_eq!(mode_of(&parent.join("c")), 0o750, "the child was set");
    assert_eq!(mtime_secs_of(&parent.join("c")), 1_500_000_000);
    // The superuser can set the child under a mode-000 parent, so as root
    // these values are right in either order and the test does not prove the
    // order; for anyone else a parent set first would have blocked the child.
}

#[test]
#[cfg(unix)]
fn a_hard_link_to_a_missing_target_does_not_block_a_valid_one_to_the_same_destination() {
    let mut rig = Rig::accepted("s1", 0);
    put(&mut rig, "a", "a.txt", b"alpha");
    // Announced and never sent, so it is not renamed into place.
    rig.feed(&file("s1", "never", "never"));
    put_link(&mut rig, "h1", "dup", "link", "fid:never");
    put_link(&mut rig, "h2", "dup", "link", "fid:a");
    let _ = rig.replies();

    let _ = finish(&mut rig);

    assert_eq!(
        inode_of(&rig.home().join("dup")),
        inode_of(&rig.home().join("a.txt")),
        "the valid link was made"
    );
    assert_eq!(staged_names(rig.home()), Vec::<String>::new());
}

#[test]
#[cfg(unix)]
fn a_hard_link_keeps_the_file_its_target_landed_as_when_an_earlier_link_replaced_the_path() {
    let mut rig = Rig::accepted("s1", 0);
    put(&mut rig, "a", "a", b"content of a");
    put(&mut rig, "b", "b", b"content of b");
    // `h1` puts b's file over the name `a`; `h2` is to the file that landed
    // as `a`, which must still be that file and not whatever now has the name.
    put_link(&mut rig, "h1", "a", "link", "fid:b");
    put_link(&mut rig, "h2", "c", "link", "fid:a");
    let _ = rig.replies();

    let _ = finish(&mut rig);

    let home = rig.home();
    assert_eq!(
        std::fs::read(home.join("a")).expect("read"),
        b"content of b"
    );
    assert_eq!(
        std::fs::read(home.join("c")).expect("read"),
        b"content of a"
    );
    assert_eq!(inode_of(&home.join("a")), inode_of(&home.join("b")));
    assert_eq!(staged_names(home), Vec::<String>::new());
}

#[test]
#[cfg(unix)]
fn two_hard_links_that_swap_two_names_follow_identity_and_leave_no_staged_name() {
    let mut rig = Rig::accepted("s1", 0);
    put(&mut rig, "a", "a", b"content of a");
    put(&mut rig, "b", "b", b"content of b");
    put_link(&mut rig, "h1", "a", "link", "fid:b");
    put_link(&mut rig, "h2", "b", "link", "fid:a");
    let _ = rig.replies();

    let _ = finish(&mut rig);

    let home = rig.home();
    assert_eq!(
        std::fs::read(home.join("a")).expect("read"),
        b"content of b"
    );
    assert_eq!(
        std::fs::read(home.join("b")).expect("read"),
        b"content of a"
    );
    assert_eq!(staged_names(home), Vec::<String>::new());
}

#[test]
#[cfg(unix)]
fn a_hard_link_to_a_file_a_later_file_replaced_at_its_path_links_the_later_file() {
    // The spec is silent on this. kitty links whatever is at the target's path
    // when the link is made, and so does this: both files come from the same
    // sender in the same consented session, so nothing is gained by refusing.
    let mut rig = Rig::accepted("s1", 0);
    put(&mut rig, "a", "x", b"alpha");
    put(&mut rig, "b", "x", b"beta");
    put_link(&mut rig, "h", "y", "link", "fid:a");
    let _ = rig.replies();

    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());

    let home = rig.home();
    assert_eq!(std::fs::read(home.join("x")).expect("read"), b"beta");
    assert_eq!(std::fs::read(home.join("y")).expect("read"), b"beta");
    assert_eq!(inode_of(&home.join("y")), inode_of(&home.join("x")));
    assert_eq!(staged_names(home), Vec::<String>::new());
}

#[test]
#[cfg(unix)]
fn two_hard_links_to_one_destination_leave_no_staged_name() {
    let mut rig = Rig::accepted("s1", 0);
    put(&mut rig, "a", "a.txt", b"alpha");
    put_link(&mut rig, "h1", "dup", "link", "a");
    put_link(&mut rig, "h2", "dup", "link", "a");
    let _ = rig.replies();

    let _ = finish(&mut rig);

    assert_eq!(staged_names(rig.home()), Vec::<String>::new());
    assert_eq!(
        inode_of(&rig.home().join("dup")),
        inode_of(&rig.home().join("a.txt"))
    );
}
