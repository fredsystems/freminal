// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Idle expiry of file-transfer sessions, with the clock injected.
//!
//! A session that has seen no command for [`FT_IDLE_EXPIRY`] is dropped
//! without a reply (kitty's file-transfer specification leaves the duration
//! to the implementation; kitty uses ten minutes). These tests pass the
//! moment to the handler instead of sleeping.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, bounded, unbounded};
use freminal_common::{
    buffer_states::{
        consent::{ConsentAnswer, ConsentDecision},
        file_transfer::{FtAction, FtCommand, FtName, SafeString},
        window_manipulation::WindowManipulation,
    },
    host_capabilities::{FileTransferPolicy, HostCapabilities},
    pty_write::PtyWrite,
};

use super::{FT_IDLE_EXPIRY, TerminalHandler, fs_read::wire_path};
#[cfg(unix)]
use super::{
    InputHold,
    rsync::{DeltaGenerator, Progress, SignatureParser},
};
use crate::ansi_components::osc_file_transfer::parse_file_transfer;
use crate::terminal_handler::{PacedProgress, PumpTrigger};

const ONE_SECOND: Duration = Duration::from_secs(1);
/// One second short of [`FT_IDLE_EXPIRY`].
const JUST_UNDER_EXPIRY: Duration = Duration::from_secs(599);

fn handler() -> (TerminalHandler, Receiver<PtyWrite>) {
    let mut handler = TerminalHandler::new(80, 24);
    let (tx, rx) = unbounded();
    handler.set_write_tx(tx);
    handler.set_host_capabilities(HostCapabilities {
        file_transfer: FileTransferPolicy::Ask,
        ..HostCapabilities::default()
    });
    (handler, rx)
}

fn command(action: FtAction, id: &str) -> FtCommand {
    let mut command = FtCommand::new(action);
    command.id = SafeString::new(id);
    command
}

fn written(rx: &Receiver<PtyWrite>) -> usize {
    rx.try_iter().count()
}

fn withdrawals(handler: &TerminalHandler) -> usize {
    handler
        .window_commands
        .iter()
        .filter(|command| matches!(command, WindowManipulation::WithdrawConsent(_)))
        .count()
}

fn sessions(handler: &TerminalHandler) -> usize {
    handler.file_transfers.sessions.len()
}

#[test]
fn a_session_idle_past_the_limit_is_dropped_without_a_reply_and_its_prompt_withdrawn() {
    let (mut handler, rx) = handler();
    let start = Instant::now();
    handler.handle_file_transfer_at(&command(FtAction::Send, "s1"), start);
    assert_eq!(sessions(&handler), 1);

    handler.expire_file_transfers_at(start + FT_IDLE_EXPIRY + ONE_SECOND);

    assert_eq!(sessions(&handler), 0);
    assert_eq!(withdrawals(&handler), 1, "the prompt is taken back");
    handler.pump_paced_replies(PumpTrigger::Activity);
    assert_eq!(written(&rx), 0, "an expired session gets no reply");
}

#[test]
fn a_session_idle_for_exactly_the_limit_is_kept() {
    let (mut handler, _rx) = handler();
    let start = Instant::now();
    handler.handle_file_transfer_at(&command(FtAction::Send, "s1"), start);

    handler.expire_file_transfers_at(start + FT_IDLE_EXPIRY);

    assert_eq!(sessions(&handler), 1);
    assert_eq!(withdrawals(&handler), 0);
}

#[test]
fn a_command_for_the_session_restarts_the_idle_clock() {
    let (mut handler, _rx) = handler();
    let start = Instant::now();
    handler.handle_file_transfer_at(&command(FtAction::Send, "s1"), start);

    // A `status` from the client changes nothing else, so it isolates the
    // activity timestamp.
    let later = start + JUST_UNDER_EXPIRY;
    handler.handle_file_transfer_at(&command(FtAction::Status, "s1"), later);

    handler.expire_file_transfers_at(start + FT_IDLE_EXPIRY + ONE_SECOND);
    assert_eq!(sessions(&handler), 1, "the status reset the clock");

    handler.expire_file_transfers_at(later + FT_IDLE_EXPIRY + ONE_SECOND);
    assert_eq!(sessions(&handler), 0);
}

#[test]
fn a_command_for_another_session_does_not_keep_this_one_alive() {
    let (mut handler, _rx) = handler();
    let start = Instant::now();
    handler.handle_file_transfer_at(&command(FtAction::Send, "old"), start);
    let later = start + JUST_UNDER_EXPIRY;
    handler.handle_file_transfer_at(&command(FtAction::Send, "new"), later);
    assert_eq!(sessions(&handler), 2);

    handler.expire_file_transfers_at(start + FT_IDLE_EXPIRY + ONE_SECOND);

    assert_eq!(sessions(&handler), 1);
    assert!(handler.file_transfers.position_by_id(&id("new")).is_some());
}

#[test]
fn the_next_command_expires_idle_sessions_before_it_is_applied() {
    let (mut handler, _rx) = handler();
    let start = Instant::now();
    handler.handle_file_transfer_at(&command(FtAction::Send, "s1"), start);
    let after = start + FT_IDLE_EXPIRY + ONE_SECOND;

    // A start for the same id would abort a live session and start nothing;
    // because the old one expired first, it starts a fresh session instead.
    handler.handle_file_transfer_at(&command(FtAction::Send, "s1"), after);

    assert_eq!(sessions(&handler), 1);
    assert_eq!(withdrawals(&handler), 1, "the old prompt was withdrawn");
}

#[test]
fn the_pump_expires_idle_sessions_on_its_own() {
    let (mut handler, rx) = handler();
    let start = Instant::now();
    handler.handle_file_transfer_at(&command(FtAction::Send, "s1"), start);
    assert_eq!(sessions(&handler), 1);

    handler
        .pump_paced_replies_with_clock(PumpTrigger::Timer, || start + FT_IDLE_EXPIRY + ONE_SECOND);

    assert_eq!(sessions(&handler), 0);
    assert_eq!(withdrawals(&handler), 1);
    assert_eq!(written(&rx), 0);
}

#[test]
fn the_pump_does_not_read_the_clock_without_a_session() {
    let (mut handler, _rx) = handler();

    handler.pump_paced_replies_with_clock(PumpTrigger::Activity, || {
        panic!("the idle pump must not ask for the time")
    });
}

#[test]
fn the_pump_keeps_a_fresh_session() {
    let (mut handler, _rx) = handler();
    handler.handle_file_transfer(&command(FtAction::Send, "s1"));

    handler.pump_paced_replies(PumpTrigger::Activity);

    assert_eq!(sessions(&handler), 1);
}

#[test]
fn an_expired_send_session_deletes_the_files_it_was_staging() {
    let (mut handler, _rx) = handler();
    let home = freminal_common::test_temp::tempdir().expect("temporary home");
    handler.set_file_transfer_home(home.path());
    let start = Instant::now();
    handler.handle_file_transfer_at(&command(FtAction::Send, "s1"), start);
    let consent = handler
        .window_commands
        .iter()
        .find_map(|command| match command {
            WindowManipulation::RequestConsent { id, .. } => Some(*id),
            _ => None,
        })
        .expect("the user was asked");
    let _ = handler.deliver_consent(consent, ConsentAnswer::Decided(ConsentDecision::Allowed));
    let mut file = command(FtAction::File, "s1");
    file.file_id = SafeString::new("f1");
    file.name = FtName::from_text("a.txt".to_owned());
    handler.handle_file_transfer_at(&file, start);
    let mut data = command(FtAction::Data, "s1");
    data.file_id = SafeString::new("f1");
    handler.handle_file_transfer_at(&data, start);
    let staged = || std::fs::read_dir(home.path()).expect("read home").count();
    assert_eq!(staged(), 1, "a temporary file is being written");

    handler.expire_file_transfers_at(start + FT_IDLE_EXPIRY + ONE_SECOND);

    assert_eq!(sessions(&handler), 0);
    assert_eq!(staged(), 0, "the temporary file went with the session");
}

fn id(text: &str) -> SafeString {
    SafeString::new(text).unwrap_or_else(|| panic!("{text} is a valid id"))
}

// ── a session the terminal is working for is not idle ───────────────────────

/// Longer than the pump interval of a slow stream, shorter than the expiry.
const STEP: Duration = Duration::from_secs(240);

/// A handler behind a one-message reply channel, so a stream takes many
/// pumps, with a clock the test moves.
struct Streaming {
    handler: TerminalHandler,
    rx: Receiver<PtyWrite>,
    queued: Arc<AtomicUsize>,
    home: tempfile::TempDir,
    now: Instant,
}

impl Streaming {
    fn new() -> Self {
        let (tx, rx) = bounded(1);
        let queued = Arc::new(AtomicUsize::new(0));
        let mut handler = TerminalHandler::new(80, 24);
        handler.set_write_tx(tx);
        handler.set_reply_budget(Arc::clone(&queued));
        handler.set_host_capabilities(HostCapabilities {
            file_transfer: FileTransferPolicy::Ask,
            ..HostCapabilities::default()
        });
        let home = freminal_common::test_temp::tempdir().expect("temporary home");
        handler.set_file_transfer_home(home.path());
        Self {
            handler,
            rx,
            queued,
            home,
            now: Instant::now(),
        }
    }

    fn feed(&mut self, body: &str) {
        let command = parse_file_transfer(body.as_bytes()).expect("a well-formed command");
        self.handler.handle_file_transfer_at(&command, self.now);
    }

    fn pump(&mut self) -> PacedProgress {
        let now = self.now;
        self.handler
            .pump_paced_replies_with_clock(PumpTrigger::Timer, || now)
    }

    /// What the writer thread would read, releasing its bytes.
    fn drain(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Ok(PtyWrite::Write(bytes)) = self.rx.try_recv() {
            self.queued.fetch_sub(bytes.len(), Ordering::Relaxed);
            out.push(bytes);
        }
        out
    }

    /// Let the user agree to the one prompt that is open.
    fn allow(&mut self) {
        let consent = self
            .handler
            .window_commands
            .iter()
            .find_map(|command| match command {
                WindowManipulation::RequestConsent { id, .. } => Some(*id),
                _ => None,
            })
            .expect("the user was asked");
        let _ = self
            .handler
            .deliver_consent(consent, ConsentAnswer::Decided(ConsentDecision::Allowed));
    }

    /// Pump, a second at a time, until nothing more comes out; return what
    /// did.
    fn settle(&mut self) -> Vec<Vec<u8>> {
        let mut heard = Vec::new();
        for _ in 0..1000 {
            self.now += ONE_SECOND;
            let progress = self.pump();
            let got = self.drain();
            let quiet = got.is_empty() && progress == PacedProgress::Idle;
            heard.extend(got);
            if quiet {
                return heard;
            }
        }
        panic!("the session never went quiet");
    }

    /// Pump every [`STEP`], reading what comes out, until `done` says so,
    /// checking each time that the session is still there.
    fn run_while_live(&mut self, mut done: impl FnMut(&Self, &[Vec<u8>]) -> bool) -> Duration {
        let start = self.now;
        for _ in 0..200 {
            self.now += STEP;
            let _ = self.pump();
            let got = self.drain();
            assert_eq!(sessions(&self.handler), 1, "the session was dropped");
            if done(self, &got) {
                return self.now.saturating_duration_since(start);
            }
        }
        panic!("the work never finished");
    }

    fn write_home(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.home.path().join(name), bytes).expect("write");
    }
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

fn name_key(text: &str) -> String {
    freminal_common::base64::encode_unpadded(text.as_bytes())
}

fn has_end_data(replies: &[Vec<u8>]) -> bool {
    replies
        .iter()
        .any(|raw| String::from_utf8_lossy(raw).contains("ac=end_data"))
}

/// A receive session for `~/data.bin` (size `len`), agreed to and listed.
fn listed_file(len: usize) -> Streaming {
    let mut rig = Streaming::new();
    rig.write_home("data.bin", &noise(len));
    rig.feed("ac=receive;id=r1;sz=1");
    rig.feed(&format!(
        "ac=file;id=r1;fid=f1;n={}",
        name_key("~/data.bin")
    ));
    rig.allow();
    let _ = rig.settle();
    assert_eq!(sessions(&rig.handler), 1);
    rig
}

fn request_data(rig: &mut Streaming, extra: &str) {
    // The wire form of the path: on Windows a native `C:\...` path is not one.
    let path = rig.home.path().join("data.bin");
    let name = name_key(&wire_path(&path).expect("a path with a wire form"));
    rig.feed(&format!("ac=file;id=r1;fid=d1;n={name}{extra}"));
}

#[test]
fn a_file_streaming_to_the_client_past_the_limit_is_not_dropped() {
    let mut rig = listed_file(8 * 4096);
    request_data(&mut rig, "");

    let mut finished = has_end_data(&rig.drain());
    let elapsed = if finished {
        Duration::ZERO
    } else {
        rig.run_while_live(|_, got| {
            finished = has_end_data(got);
            finished
        })
    };

    assert!(finished, "the whole file arrived");
    assert!(
        elapsed > FT_IDLE_EXPIRY,
        "the stream outlasted the limit: {elapsed:?}"
    );
}

// A signature is only offered for a basis, which needs a link count: Windows
// has none, so no file there qualifies.
#[test]
#[cfg(unix)]
fn a_signature_streaming_to_the_client_past_the_limit_is_not_dropped() {
    let mut rig = Streaming::new();
    rig.feed("ac=send;id=s1");
    rig.allow();
    let _ = rig.settle();
    rig.write_home("big.bin", &noise(3 << 20));
    rig.feed(&format!(
        "ac=file;id=s1;fid=f1;n={};tt=rsync",
        name_key("big.bin")
    ));

    let mut finished = has_end_data(&rig.drain());
    let elapsed = if finished {
        Duration::ZERO
    } else {
        rig.run_while_live(|_, got| {
            finished = has_end_data(got);
            finished
        })
    };

    assert!(finished, "the whole signature arrived");
    assert!(
        elapsed > FT_IDLE_EXPIRY,
        "the stream outlasted the limit: {elapsed:?}"
    );
}

// Rsync is only offered on unix (see the signature test above).
#[test]
#[cfg(unix)]
fn a_delta_applied_over_many_steps_past_the_limit_is_not_dropped() {
    let old = noise(8 << 20);
    let mut rig = Streaming::new();
    rig.feed("ac=send;id=s1");
    rig.allow();
    let _ = rig.settle();
    rig.write_home("large.bin", &old);
    rig.feed(&format!(
        "ac=file;id=s1;fid=f1;n={};tt=rsync",
        name_key("large.bin")
    ));
    let signature: Vec<u8> = rig
        .settle()
        .iter()
        .filter_map(|raw| packet_payload(raw))
        .flatten()
        .collect();
    let delta = delta_against(&signature, &old);
    assert!(delta.len() < 4096, "one packet");

    rig.feed(&format!(
        "ac=end_data;id=s1;fid=f1;d={}",
        freminal_common::base64::encode_unpadded(&delta)
    ));
    assert_eq!(rig.handler.file_transfer_hold(), InputHold::Held);
    let mut steps = 0_usize;
    let elapsed = rig.run_while_live(|rig, _| {
        steps += 1;
        rig.handler.file_transfer_hold() == InputHold::Flowing
    });

    assert!(steps >= 3, "applying it took {steps} steps");
    assert!(
        elapsed > FT_IDLE_EXPIRY,
        "the work outlasted the limit: {elapsed:?}"
    );
}

// Only an rsync transfer waits for a signature, and that is unix only.
#[test]
#[cfg(unix)]
fn a_session_waiting_for_the_clients_signature_past_the_limit_is_dropped() {
    let mut rig = listed_file(4096);
    request_data(&mut rig, ";tt=rsync");
    let _ = rig.settle();
    assert_eq!(sessions(&rig.handler), 1, "it waits for the signature");

    // Each pump finds the job waiting, which is no activity.
    for _ in 0..2 {
        rig.now += STEP;
        let _ = rig.pump();
    }
    assert_eq!(sessions(&rig.handler), 1, "not yet past the limit");
    rig.now += STEP;
    let _ = rig.pump();

    assert_eq!(sessions(&rig.handler), 0);
}

#[test]
fn a_session_whose_reader_has_stopped_is_dropped_past_the_limit() {
    let mut rig = listed_file(8 * 4096);
    request_data(&mut rig, "");
    // Nothing is read: the first packet fills the channel and the next one
    // is staged with no room, so no later pump emits anything.

    for _ in 0..2 {
        rig.now += STEP;
        let _ = rig.pump();
    }
    assert_eq!(sessions(&rig.handler), 1, "not yet past the limit");
    rig.now += STEP;
    let _ = rig.pump();

    assert_eq!(sessions(&rig.handler), 0);
}

/// The bytes of a `data` or `end_data` reply.
#[cfg(unix)]
fn packet_payload(raw: &[u8]) -> Option<Vec<u8>> {
    let text = String::from_utf8_lossy(raw);
    let body = text.strip_prefix("\x1b]5113;")?.strip_suffix("\x1b\\")?;
    let mut items = body.split(';');
    if !matches!(items.next()?, "ac=data" | "ac=end_data") {
        return None;
    }
    let payload = items.find_map(|item| item.strip_prefix("d="))?;
    freminal_common::base64::decode(payload.as_bytes()).ok()
}

/// The delta that turns the file `signature` describes into `new`.
#[cfg(unix)]
fn delta_against(signature: &[u8], new: &[u8]) -> Vec<u8> {
    let mut parser = SignatureParser::new();
    parser.feed(signature).expect("feed the signature");
    let parsed = parser.finish().expect("finish the signature");
    let mut generator =
        DeltaGenerator::new(parsed, std::io::Cursor::new(new.to_vec())).expect("a generator");
    let mut delta = Vec::new();
    loop {
        match generator.fill(&mut delta, 1 << 20) {
            Ok(Progress::More) => {}
            Ok(Progress::Done) => return delta,
            Err(error) => panic!("delta: {error}"),
        }
    }
}
