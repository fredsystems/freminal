// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! End-to-end tests for the Program Status Protocol (OSC 7501) records and
//! the query reply.
//!
//! Every test feeds raw bytes through `TerminalEmulator::handle_incoming_data`
//! and asserts on the records the handler holds and on the exact bytes written
//! to the PTY. Parsing is covered in the parser's own tests, and the
//! collection's rules (replacement, eviction, inheritance) in
//! `terminal_handler/program_status.rs`; this suite pins how they compose with
//! the wire, the resets, the screen switches, OSC 133 and reply ordering.

use crossbeam_channel::Receiver;
use freminal_common::buffer_states::ftcs::FtcsState;
use freminal_common::buffer_states::program_status::{
    MAX_PROGRAM_STATUS_RECORDS, ProgramStatusId, ReportedState,
};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::interface::TerminalEmulator;

const RIS: &[u8] = b"\x1bc";
const DECSTR: &[u8] = b"\x1b[!p";
const DA1: &[u8] = b"\x1b[c";
/// `ESC SP G`: S8C1T, answer with 8-bit C1 controls.
const S8C1T_ON: &[u8] = b"\x1b G";
/// `ESC SP F`: S7C1T, answer with 7-bit controls.
const S8C1T_OFF: &[u8] = b"\x1b F";

/// The reply to a query in 7-bit framing.
const REPLY_7BIT: &[u8] = b"\x1b]7501;?\x1b\\";
/// The reply to a query in 8-bit framing: `OSC` is 0x9D and `ST` is 0x9C.
const REPLY_8BIT: &[u8] = b"\x9d7501;?\x9c";

/// `base64("TITLETEXT")`.
const TITLE_B64: &str = "VElUTEVURVhU";
/// `base64("MESSAGEBODY")`.
const MSG_B64: &str = "TUVTU0FHRUJPRFk=";

struct Rig {
    emu: TerminalEmulator,
    rx: Receiver<PtyWrite>,
}

impl Rig {
    fn new() -> Self {
        let (emu, rx) = TerminalEmulator::new_headless(None);
        Self { emu, rx }
    }

    /// Feed `bytes` in one read and return everything written to the PTY
    /// meanwhile, concatenated.
    fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.emu.handle_incoming_data(bytes);
        self.rx
            .try_iter()
            .filter_map(|msg| match msg {
                PtyWrite::Write(bytes) => Some(bytes),
                PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => None,
            })
            .flatten()
            .collect()
    }

    /// Send one `OSC 7501` report (the text after `7501;`).
    fn report(&mut self, body: &str) {
        let written = self.feed(format!("\x1b]7501;{body}\x1b\\").as_bytes());
        assert!(written.is_empty(), "a report is never answered");
    }

    /// The state of the record with `id`, or `None` when there is none.
    fn state(&self, id: &str) -> Option<ReportedState> {
        let id = ProgramStatusId::parse(id.as_bytes())?;
        self.emu
            .internal
            .handler
            .program_status()
            .get(Some(&id))
            .map(|record| record.state)
    }

    const fn count(&self) -> usize {
        self.emu.internal.handler.program_status().len()
    }

    /// The ids held, in insertion order; the root record shows as `<root>`.
    fn ids(&self) -> Vec<String> {
        self.emu
            .internal
            .handler
            .program_status()
            .iter()
            .map(|record| {
                record
                    .id
                    .as_ref()
                    .map_or_else(|| "<root>".to_owned(), |id| id.as_str().to_owned())
            })
            .collect()
    }

    /// One record of each state, ids `w`, `b`, `i`, `d` and `e`.
    fn report_every_state(&mut self) {
        self.report("id=w:state=working");
        self.report("id=b:state=blocked:kind=question");
        self.report("id=i:state=idle");
        self.report("id=d:state=done");
        self.report("id=e:state=error");
        assert_eq!(self.count(), 5);
    }

    /// Assert only the records that survive a process exit or a prompt start.
    fn assert_only_resting_records_remain(&self, context: &str) {
        assert_eq!(self.ids(), ["i", "d", "e"], "{context}");
    }
}

/// `ESC ] 7501 ; ? ESC \`.
const QUERY: &[u8] = b"\x1b]7501;?\x1b\\";

// ── Lifetime ──────────────────────────────────────────────────────────────

#[test]
fn a_report_creates_and_a_later_one_replaces_the_record() {
    let mut rig = Rig::new();
    rig.report("id=job:state=working:progress=40:app=cargo");
    assert!(matches!(
        rig.state("job"),
        Some(ReportedState::Working { .. })
    ));

    rig.report("id=job:state=done");

    assert_eq!(rig.count(), 1);
    assert_eq!(rig.state("job"), Some(ReportedState::Done));
    let records = rig.emu.internal.handler.program_status();
    let id = ProgramStatusId::parse(b"job").expect("a valid id");
    assert_eq!(
        records.get(Some(&id)).expect("record").app,
        None,
        "the replacement carried no app, so none is kept"
    );
}

#[test]
fn a_malformed_report_changes_no_record() {
    let mut rig = Rig::new();
    rig.report("id=job:state=working");

    rig.report("id=job:state=bogus");
    // Interior padding is bad base64, so the whole report is discarded.
    rig.report("id=job:state=done:msg=YQ==Yg==");
    // The discarded report left the emulator able to take the next one.
    rig.report("id=other:state=idle");

    assert!(matches!(
        rig.state("job"),
        Some(ReportedState::Working { .. })
    ));
    assert_eq!(rig.ids(), ["job", "other"]);
}

#[test]
fn a_tagged_prompt_start_drops_working_and_blocked_only() {
    let mut rig = Rig::new();
    rig.report_every_state();

    rig.feed(b"\x1b]133;A;freminal=1;fid=p1\x1b\\");

    rig.assert_only_resting_records_remain("tagged OSC 133 A");
}

#[test]
fn an_untagged_prompt_start_drops_working_and_blocked_only() {
    let mut rig = Rig::new();
    rig.report_every_state();

    rig.feed(b"\x1b]133;A\x1b\\");

    rig.assert_only_resting_records_remain("bare OSC 133 A");
}

#[test]
fn a_foreign_prompt_start_with_extra_parameters_drops_working_and_blocked() {
    let mut rig = Rig::new();
    rig.report_every_state();

    rig.feed(b"\x1b]133;A;cl=m;aid=12345\x1b\\");

    rig.assert_only_resting_records_remain("foreign OSC 133 A");
}

#[test]
fn a_secondary_or_continuation_prompt_keeps_working_and_blocked_records() {
    for marker in [
        &b"\x1b]133;A;k=s\x1b\\"[..],
        b"\x1b]133;A;k=c\x1b\\",
        b"\x1b]133;N;k=s\x1b\\",
    ] {
        let mut rig = Rig::new();
        rig.report_every_state();

        rig.feed(marker);

        assert_eq!(rig.count(), 5, "{marker:?}");
    }
}

#[test]
fn a_new_command_marker_drops_working_and_blocked_only() {
    let mut rig = Rig::new();
    rig.report_every_state();

    rig.feed(b"\x1b]133;N\x1b\\");

    rig.assert_only_resting_records_remain("OSC 133 N");
}

#[test]
fn a_prompt_start_of_kind_initial_drops_working_and_blocked_only() {
    let mut rig = Rig::new();
    rig.report_every_state();

    rig.feed(b"\x1b]133;A;k=i\x1b\\");

    rig.assert_only_resting_records_remain("OSC 133 A with k=i");
}

#[test]
fn other_osc_133_markers_do_not_drop_anything() {
    let mut rig = Rig::new();
    rig.report_every_state();

    for marker in [
        &b"\x1b]133;B\x1b\\"[..],
        b"\x1b]133;C\x1b\\",
        b"\x1b]133;D;0\x1b\\",
        b"\x1b]133;B;freminal=1;fid=x\x1b\\",
        b"\x1b]133;P;k=i\x1b\\",
    ] {
        rig.feed(marker);
    }

    assert_eq!(rig.count(), 5);
}

#[test]
fn an_untagged_prompt_start_does_not_open_a_command_block() {
    let mut rig = Rig::new();
    let handler = &rig.emu.internal.handler;
    let ftcs_before = handler.ftcs_state();
    let blocks_before = handler.buffer().command_blocks().len();
    let prompts_before = handler.buffer().prompt_rows().len();
    let exit_before = handler.last_exit_code();

    rig.feed(b"\x1b]133;A\x1b\\");
    rig.feed(b"\x1b]133;A;cl=m;aid=1\x1b\\");

    let handler = &rig.emu.internal.handler;
    assert_eq!(handler.ftcs_state(), ftcs_before);
    assert_eq!(handler.buffer().command_blocks().len(), blocks_before);
    assert_eq!(handler.buffer().prompt_rows().len(), prompts_before);
    assert_eq!(handler.last_exit_code(), exit_before);
}

#[test]
fn a_tagged_prompt_start_still_opens_a_command_block() {
    let mut rig = Rig::new();

    rig.feed(b"\x1b]133;A;freminal=1;fid=p1\x1b\\");

    let handler = &rig.emu.internal.handler;
    assert_eq!(handler.ftcs_state(), FtcsState::InPrompt);
    assert_eq!(handler.buffer().command_blocks().len(), 1);
}

#[test]
fn child_exit_drops_working_and_blocked_only() {
    let mut rig = Rig::new();
    rig.report_every_state();

    rig.emu.note_child_exited();

    rig.assert_only_resting_records_remain("child exit");
}

#[test]
fn no_timer_drops_a_record() {
    let mut rig = Rig::new();
    rig.report_every_state();
    let before = rig.emu.internal.handler.program_status().generation();

    // Time passing, redraws and unrelated output change nothing.
    rig.feed(b"hello\r\nworld\r\n");
    rig.emu
        .backdate_time_driven_clocks(std::time::Duration::from_secs(3600));
    let _ = rig.emu.build_snapshot();

    assert_eq!(rig.count(), 5);
    assert_eq!(
        rig.emu.internal.handler.program_status().generation(),
        before
    );
}

// ── Clear, descendants, inheritance, eviction ─────────────────────────────

#[test]
fn clear_removes_the_record_and_its_descendants() {
    let mut rig = Rig::new();
    for id in ["a", "a/b", "a/b/c", "ab", "x/a"] {
        rig.report(&format!("id={id}:state=done"));
    }
    rig.report("state=done");

    rig.report("id=a:state=clear");

    assert_eq!(rig.ids(), ["ab", "x/a", "<root>"]);
}

#[test]
fn clear_without_an_id_removes_every_record() {
    let mut rig = Rig::new();
    rig.report("state=done");
    rig.report("id=a:state=done");
    rig.report("id=a/b:state=working");

    rig.report("state=clear");

    assert_eq!(rig.count(), 0);
}

#[test]
fn clear_of_an_unknown_id_is_harmless() {
    let mut rig = Rig::new();
    rig.report("id=a:state=done");

    rig.report("id=nothing/here:state=clear");

    assert_eq!(rig.ids(), ["a"]);
}

#[test]
fn a_child_inherits_the_app_of_its_nearest_ancestor_then_the_root() {
    let mut rig = Rig::new();
    rig.report("state=idle:app=root-app");
    rig.report("id=a:state=working:app=outer");
    rig.report("id=a/b:state=working");
    rig.report("id=z:state=working");

    let records = rig.emu.internal.handler.program_status();
    let effective = |text: &str| {
        let id = ProgramStatusId::parse(text.as_bytes()).expect("a valid id");
        let record = records.get(Some(&id)).expect("record");
        records
            .effective_app(record)
            .map(|app| app.as_str().to_owned())
    };

    assert_eq!(effective("a/b"), Some("outer".to_owned()));
    assert_eq!(effective("z"), Some("root-app".to_owned()));
}

#[test]
fn the_257th_record_evicts_the_least_recently_updated() {
    let mut rig = Rig::new();
    for n in 0..MAX_PROGRAM_STATUS_RECORDS {
        rig.report(&format!("id=r{n}:state=done"));
    }
    assert_eq!(rig.count(), MAX_PROGRAM_STATUS_RECORDS);
    // Refresh the oldest, so the next one is the least recently updated.
    rig.report("id=r0:state=idle");

    rig.report("id=extra:state=done");

    assert_eq!(rig.count(), MAX_PROGRAM_STATUS_RECORDS);
    assert_eq!(rig.state("r1"), None);
    assert_eq!(rig.state("r0"), Some(ReportedState::Idle));
    assert_eq!(rig.state("extra"), Some(ReportedState::Done));
}

// ── Resets and screens ────────────────────────────────────────────────────

#[test]
fn ris_removes_every_record() {
    let mut rig = Rig::new();
    rig.report_every_state();
    rig.report("state=done");

    rig.feed(RIS);

    assert_eq!(rig.count(), 0);
}

#[test]
fn decstr_keeps_every_record() {
    let mut rig = Rig::new();
    rig.report_every_state();

    rig.feed(DECSTR);

    assert_eq!(rig.count(), 5);
}

#[test]
fn switching_screens_leaves_every_record() {
    for (enter, leave) in [
        (&b"\x1b[?47h"[..], &b"\x1b[?47l"[..]),
        (b"\x1b[?1047h", b"\x1b[?1047l"),
        (b"\x1b[?1049h", b"\x1b[?1049l"),
    ] {
        let mut rig = Rig::new();
        rig.report_every_state();

        rig.feed(enter);
        assert_eq!(rig.count(), 5, "entering the alternate screen");
        rig.report("id=on-alt:state=done");
        rig.feed(leave);

        assert_eq!(rig.count(), 6, "leaving the alternate screen");
        assert_eq!(rig.state("on-alt"), Some(ReportedState::Done));
    }
}

// ── The query reply ───────────────────────────────────────────────────────

#[test]
fn a_query_is_answered_with_the_bare_question_mark() {
    let mut rig = Rig::new();

    assert_eq!(rig.feed(QUERY), REPLY_7BIT);
}

#[test]
fn a_query_with_a_bel_terminator_is_answered_too() {
    let mut rig = Rig::new();

    assert_eq!(rig.feed(b"\x1b]7501;?\x07"), REPLY_7BIT);
}

#[test]
fn a_query_follows_s8c1t() {
    let mut rig = Rig::new();
    rig.feed(S8C1T_ON);

    assert_eq!(rig.feed(QUERY), REPLY_8BIT);

    rig.feed(S8C1T_OFF);
    assert_eq!(rig.feed(QUERY), REPLY_7BIT);
}

#[test]
fn the_reply_precedes_a_following_da1() {
    let mut rig = Rig::new();

    let mut stream = QUERY.to_vec();
    stream.extend_from_slice(DA1);
    let written = rig.feed(&stream);

    assert!(written.starts_with(REPLY_7BIT), "got {written:?}");
    let rest = &written[REPLY_7BIT.len()..];
    assert!(
        rest.starts_with(b"\x1b[?") && rest.ends_with(b"c"),
        "the DA1 reply follows: {rest:?}"
    );
}

#[test]
fn the_reply_precedes_a_following_da1_in_8bit_mode() {
    let mut rig = Rig::new();
    rig.feed(S8C1T_ON);

    let mut stream = QUERY.to_vec();
    stream.extend_from_slice(DA1);
    let written = rig.feed(&stream);

    assert!(written.starts_with(REPLY_8BIT), "got {written:?}");
    let rest = &written[REPLY_8BIT.len()..];
    assert!(
        rest.starts_with(b"\x9b?") && rest.ends_with(b"c"),
        "the DA1 reply follows: {rest:?}"
    );
}

#[test]
fn a_query_split_across_reads_is_answered_once_complete() {
    let mut rig = Rig::new();

    assert_eq!(rig.feed(b"\x1b]7501;"), b"");
    assert_eq!(rig.feed(b"?"), b"");
    assert_eq!(rig.feed(b"\x1b\\"), REPLY_7BIT);
}

#[test]
fn the_reply_never_contains_anything_a_report_carried() {
    let mut rig = Rig::new();
    rig.report(&format!(
        "id=distinct-id/child:state=blocked:kind=auth:app=distinct-app:title={TITLE_B64}:msg={MSG_B64}"
    ));
    rig.report(&format!(
        "state=done:app=root-distinct:title={TITLE_B64}:msg={MSG_B64}"
    ));
    assert_eq!(rig.count(), 2);

    let reply = rig.feed(QUERY);

    assert_eq!(reply, REPLY_7BIT, "exactly the bare reply, nothing else");
}

#[test]
fn a_query_changes_no_record() {
    let mut rig = Rig::new();
    rig.report_every_state();
    let generation = rig.emu.internal.handler.program_status().generation();

    rig.feed(QUERY);

    assert_eq!(rig.count(), 5);
    assert_eq!(
        rig.emu.internal.handler.program_status().generation(),
        generation
    );
}
