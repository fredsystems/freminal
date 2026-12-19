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

use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, unbounded};
use freminal_common::{
    buffer_states::{
        consent::{ConsentAnswer, ConsentDecision},
        file_transfer::{FtAction, FtCommand, FtName, SafeString},
        window_manipulation::WindowManipulation,
    },
    host_capabilities::{FileTransferPolicy, HostCapabilities},
    pty_write::PtyWrite,
};

use super::{FT_IDLE_EXPIRY, TerminalHandler};
use crate::terminal_handler::PumpTrigger;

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
