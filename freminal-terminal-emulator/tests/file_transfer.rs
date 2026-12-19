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
    path::Path,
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
            SessionChoice,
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
const TOO_MANY_SPECS: &str = "EINVAL:Too many file specs";

/// A state wired to a bounded reply channel, with a byte counter standing in
/// for the writer thread.
struct Rig {
    state: TerminalState,
    rx: Receiver<PtyWrite>,
    queued: Arc<AtomicUsize>,
    /// Stands in for the user's home directory, so no test writes to the
    /// real one.
    home: tempfile::TempDir,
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
        state.handler.set_file_transfer_home(home.path());
        Self {
            state,
            rx,
            queued,
            home,
        }
    }

    /// The directory standing in for home.
    fn home(&self) -> &Path {
        self.home.path()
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

    fn pump_once(&mut self) -> PacedProgress {
        self.state.handler.pump_paced_replies(PumpTrigger::Activity)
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
        ConsentProtocol::file_receive(["/home/u/a", "/home/u/c"]),
        "the invalid name is not shown"
    );
    assert_silent(&mut rig, "");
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
            rig.feed(&file("r1", "f1", "/a"));
            let ids = rig.requested_ids();

            rig.answer(ids[0], decision);

            assert_eq!(
                rig.statuses(),
                heard(q, text, is_error),
                "q={q} {decision:?}"
            );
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
    rig.feed(&file("r1", "f1", "/tmp/a"));
    assert_silent(&mut rig, "OK waits for every announced path");

    rig.feed(&file("r1", "f2", "/tmp/b"));

    assert_nothing_queued(&mut rig, "a matching password asks nobody");
    assert_eq!(rig.statuses(), ["OK"]);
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
    use std::os::unix::fs::PermissionsExt;

    let mut rig = Rig::accepted("s1", 0);
    let home = rig.home().to_path_buf();
    std::fs::write(home.join("was-setuid"), b"old").expect("seed");
    std::fs::set_permissions(
        home.join("was-setuid"),
        std::fs::Permissions::from_mode(0o4755),
    )
    .expect("chmod");
    assert_eq!(mode_of(&home.join("was-setuid")), 0o4755, "seeded setuid");

    put_with(&mut rig, "f1", "setuid", b"x", &format!("prm={}", 0o4755));
    put_with(&mut rig, "f2", "setgid", b"x", &format!("prm={}", 0o2750));
    put_with(&mut rig, "f3", "all", b"x", &format!("prm={}", 0o7777));
    put_with(&mut rig, "f4", "was-setuid", b"new", "");
    put_directory(&mut rig, "d1", "shared", &format!("prm={}", 0o3775));
    let _ = rig.replies();

    assert_eq!(finish(&mut rig), Vec::<Vec<u8>>::new());

    assert_eq!(mode_of(&home.join("setuid")), 0o755);
    assert_eq!(mode_of(&home.join("setgid")), 0o750);
    assert_eq!(mode_of(&home.join("all")), 0o1777, "sticky is kept");
    assert_eq!(
        mode_of(&home.join("was-setuid")),
        0o755,
        "a replaced file's setuid bit is not carried over"
    );
    assert_eq!(
        std::fs::read(home.join("was-setuid")).expect("read"),
        b"new"
    );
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
