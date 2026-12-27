// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! OSC 133 markers from every emitter, driven through raw bytes.
//!
//! Markers from other emitters drive command blocks in a pane until
//! freminal's own shell integration emits one there; from then on only
//! freminal's markers do.  Repeated `A`, `C` and `D` markers are no-ops, a `D`
//! closes the innermost open block with its key (and the blocks opened after
//! it), an `A` closes a block that reached `C` without a `D`, and every close
//! runs the input-reporting reset.

use freminal_common::buffer_states::command_block::CommandStatus;
use freminal_common::buffer_states::ftcs::ShellIntegrationPresence;
use freminal_common::buffer_states::modes::mouse::MouseTrack;
use freminal_common::host_capabilities::{CommandEndModeReset, HostCapabilities};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

/// `OSC 133 ; <body> ST`.
fn osc(body: &str) -> Vec<u8> {
    format!("\x1b]133;{body}\x1b\\").into_bytes()
}

/// Wrap `inner` exactly as tmux does: `ESC P tmux; <ESC-doubled inner> ESC \`.
fn tmux_wrap(inner: &[u8]) -> Vec<u8> {
    let mut out = b"\x1bPtmux;".to_vec();
    for &b in inner {
        if b == 0x1b {
            out.push(0x1b);
        }
        out.push(b);
    }
    out.extend_from_slice(b"\x1b\\");
    out
}

struct Rig {
    state: TerminalState,
    _rx: crossbeam_channel::Receiver<PtyWrite>,
}

impl Rig {
    fn new() -> Self {
        Self::with_scrollback(None)
    }

    fn with_scrollback(limit: Option<usize>) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut state = TerminalState::new(tx, limit);
        state.set_win_size(80, 24, 8, 16);
        state.handler.set_host_capabilities(HostCapabilities {
            command_end_mode_reset: CommandEndModeReset::Enabled,
            ..HostCapabilities::default()
        });
        Self { state, _rx: rx }
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.state.handle_incoming_data(bytes);
    }

    /// Feed each marker body as its own OSC 133.
    fn markers(&mut self, bodies: &[&str]) {
        for body in bodies {
            self.feed(&osc(body));
            self.feed(b"text\r\n");
        }
    }

    /// Turn on any-event mouse tracking, a mode the reset turns off.
    fn set_mouse(&mut self) {
        self.feed(b"\x1b[?1003h");
        assert_eq!(self.state.modes.mouse_tracking, MouseTrack::XtMseAny);
    }

    fn mouse_is_reset(&self) -> bool {
        self.state.modes.mouse_tracking == MouseTrack::NoTracking
    }

    fn statuses(&self) -> Vec<CommandStatus> {
        self.state
            .handler
            .buffer()
            .command_blocks()
            .iter()
            .map(freminal_common::buffer_states::command_block::CommandBlock::status)
            .collect()
    }

    const fn presence(&self) -> ShellIntegrationPresence {
        self.state.handler.shell_integration_presence()
    }
}

#[test]
fn kitty_minimal_a_closes_the_previous_block_that_reached_c() {
    let mut rig = Rig::new();
    rig.markers(&["A", "A;k=s", "C", "A"]);
    // `A;k=s` is a no-op; the second `A` closes the block that reached `C`.
    assert_eq!(
        rig.statuses(),
        vec![CommandStatus::Unknown, CommandStatus::Running]
    );
}

#[test]
fn the_implicit_close_by_a_new_prompt_runs_the_input_reporting_reset() {
    let mut rig = Rig::new();
    rig.markers(&["A", "C"]);
    rig.set_mouse();

    rig.markers(&["A"]);

    assert!(rig.mouse_is_reset());
}

#[test]
fn a_repeated_a_before_c_closes_nothing_and_resets_nothing() {
    let mut rig = Rig::new();
    rig.markers(&["A"]);
    rig.set_mouse();

    rig.markers(&["A"]);

    assert_eq!(rig.statuses(), vec![CommandStatus::Running]);
    assert!(!rig.mouse_is_reset());
}

#[test]
fn kitty_with_d_records_the_exit_code() {
    let mut rig = Rig::new();
    rig.markers(&["A", "C", "D;1", "A"]);
    assert_eq!(
        rig.statuses(),
        vec![CommandStatus::Failure(1), CommandStatus::Running]
    );
}

#[test]
fn fish_native_alone_records_one_successful_block() {
    let mut rig = Rig::new();
    rig.markers(&["A;click_events=1", "B", "C;cmdline_url=x", "D;0"]);
    assert_eq!(rig.statuses(), vec![CommandStatus::Success]);
    assert_eq!(rig.presence(), ShellIntegrationPresence::NotSeen);
}

#[test]
fn fish_with_freminal_records_only_freminals_block() {
    let mut rig = Rig::new();
    rig.markers(&[
        "A",
        "A;aid=freminal-42",
        "B;aid=freminal-42",
        "B",
        "C;aid=freminal-42",
        "C",
    ]);
    assert_eq!(rig.presence(), ShellIntegrationPresence::Active);
    rig.set_mouse();

    // Fish's own `D` does nothing; freminal's closes the block.
    rig.markers(&["D;0"]);
    assert_eq!(rig.statuses(), vec![CommandStatus::Running]);
    assert!(!rig.mouse_is_reset());
    rig.markers(&["D;0;aid=freminal-42"]);

    assert_eq!(rig.statuses(), vec![CommandStatus::Success]);
    assert!(rig.mouse_is_reset());
    let blocks = rig.state.handler.buffer().command_blocks();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].key.aid.as_deref(), Some("freminal-42"));
}

#[test]
fn an_aid_on_a_only_is_closed_by_an_aidless_foreign_d() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=123", "C", "D;0"]);
    assert_eq!(rig.statuses(), vec![CommandStatus::Success]);
}

#[test]
fn nested_repl_after_the_latch_ignores_the_foreign_markers() {
    let mut rig = Rig::new();
    rig.markers(&[
        "A;aid=freminal-1",
        "C;aid=freminal-1",
        "A;aid=py",
        "C;aid=py",
        "D;0;aid=py",
    ]);
    assert_eq!(rig.statuses(), vec![CommandStatus::Running]);

    rig.markers(&["D;0;aid=freminal-1"]);
    assert_eq!(rig.statuses(), vec![CommandStatus::Success]);
}

#[test]
fn latching_removes_the_open_foreign_blocks() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=py", "C;aid=py"]);
    assert_eq!(rig.statuses().len(), 1);

    rig.markers(&["A;aid=freminal-1"]);

    assert_eq!(rig.statuses(), vec![CommandStatus::Running]);
    assert_eq!(rig.presence(), ShellIntegrationPresence::Active);
}

#[test]
fn nested_foreign_blocks_close_together_while_freminal_is_not_seen() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=sh", "C;aid=sh", "A;aid=py", "D;0;aid=sh"]);
    assert_eq!(
        rig.statuses(),
        vec![CommandStatus::Success, CommandStatus::Unknown]
    );
}

#[test]
fn a_repeated_freminal_a_is_one_block() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=freminal-1", "A;aid=freminal-1"]);
    assert_eq!(rig.statuses(), vec![CommandStatus::Running]);
    assert_eq!(rig.state.handler.buffer().command_blocks().len(), 1);
}

#[test]
fn a_repeated_c_executes_once() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=freminal-1", "C;aid=freminal-1"]);
    let first = rig.state.handler.buffer().command_blocks()[0].output_start_row;
    rig.markers(&["C;aid=freminal-1"]);
    let second = rig.state.handler.buffer().command_blocks()[0].output_start_row;
    assert!(first.is_some());
    assert_eq!(first, second);
}

#[test]
fn a_repeated_d_leaves_the_last_exit_code_alone() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=freminal-1", "C;aid=freminal-1", "D;3;aid=freminal-1"]);
    assert_eq!(rig.state.handler.last_exit_code(), Some(3));

    rig.markers(&["D;9;aid=freminal-1"]);

    assert_eq!(rig.state.handler.last_exit_code(), Some(3));
    assert_eq!(rig.statuses(), vec![CommandStatus::Failure(3)]);
}

#[test]
fn a_foreign_d_mid_command_after_the_latch_changes_nothing() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=freminal-1", "C;aid=freminal-1"]);
    rig.set_mouse();

    rig.markers(&["D;0"]);

    assert_eq!(rig.statuses(), vec![CommandStatus::Running]);
    assert!(!rig.mouse_is_reset());
}

#[test]
fn ris_clears_the_latch_and_decstr_keeps_it() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=freminal-1"]);
    assert_eq!(rig.presence(), ShellIntegrationPresence::Active);

    rig.feed(b"\x1b[!p");
    assert_eq!(rig.presence(), ShellIntegrationPresence::Active);

    rig.feed(b"\x1bc");
    assert_eq!(rig.presence(), ShellIntegrationPresence::NotSeen);
}

#[test]
fn the_retired_tag_form_builds_a_foreign_block_and_does_not_latch() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b]133;A;freminal=1;fid=old1\x1b\\");
    rig.feed(b"\x1b]133;C;freminal=1;fid=old1\x1b\\");
    assert_eq!(rig.presence(), ShellIntegrationPresence::NotSeen);
    // The `fid=` names nothing, so a `D` with another one closes the block.
    rig.feed(b"\x1b]133;D;0;freminal=1;fid=old2\x1b\\");
    assert_eq!(rig.presence(), ShellIntegrationPresence::NotSeen);
    assert_eq!(rig.statuses(), vec![CommandStatus::Success]);
}

#[test]
fn the_retired_tag_form_is_ignored_once_freminal_is_active() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=freminal-1", "C;aid=freminal-1"]);

    rig.markers(&[
        "A;freminal=1;fid=old1",
        "C;freminal=1;fid=old1",
        "D;0;freminal=1;fid=old1",
    ]);
    assert_eq!(rig.statuses(), vec![CommandStatus::Running]);

    rig.markers(&["D;3;aid=freminal-1"]);
    assert_eq!(rig.statuses(), vec![CommandStatus::Failure(3)]);
}

#[test]
fn a_foreign_d_through_tmux_passthrough_closes_a_block_and_resets() {
    let mut rig = Rig::new();
    rig.markers(&["A", "C"]);
    rig.set_mouse();

    rig.feed(&tmux_wrap(&osc("D;0")));

    assert_eq!(rig.statuses(), vec![CommandStatus::Success]);
    assert!(rig.mouse_is_reset());
}

#[test]
fn n_closes_the_open_block_with_its_aid_before_c() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=x"]);

    rig.markers(&["N;aid=x"]);

    assert_eq!(
        rig.statuses(),
        vec![CommandStatus::Unknown, CommandStatus::Running]
    );
}

#[test]
fn n_after_c_closes_the_block_with_no_code_and_opens_a_new_one() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=x", "C;aid=x"]);

    rig.markers(&["N;aid=x"]);

    assert_eq!(
        rig.statuses(),
        vec![CommandStatus::Unknown, CommandStatus::Running]
    );
    let blocks = rig.state.handler.buffer().command_blocks();
    assert_eq!(blocks[0].exit_code, None);
    assert!(blocks[0].executed());
    assert!(!blocks[1].executed());
}

#[test]
fn the_implicit_close_by_n_runs_the_input_reporting_reset() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=x", "C;aid=x"]);
    rig.set_mouse();

    rig.markers(&["N;aid=x"]);

    assert!(rig.mouse_is_reset());
}

#[test]
fn i_marks_the_command_input_start_like_b() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=x"]);
    assert!(
        rig.state.handler.buffer().command_blocks()[0]
            .command_start_row
            .is_none()
    );

    rig.markers(&["I;aid=x"]);

    assert!(
        rig.state.handler.buffer().command_blocks()[0]
            .command_start_row
            .is_some()
    );
}

#[test]
fn an_aidless_foreign_b_and_c_act_on_the_innermost_open_foreign_block() {
    // The block is keyed by the `aid` its `A` carried; a foreign `B` or `C`
    // that names none acts on the innermost open foreign block.
    let mut rig = Rig::new();
    rig.markers(&["A;aid=123", "B", "C"]);
    let block = &rig.state.handler.buffer().command_blocks()[0];
    assert!(block.command_start_row.is_some());
    assert!(block.output_start_row.is_some());

    rig.markers(&["D;0"]);

    assert_eq!(rig.statuses(), vec![CommandStatus::Success]);
}

#[test]
fn an_aidless_foreign_c_makes_the_targeted_block_the_running_command() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=123", "C"]);
    rig.set_mouse();

    rig.markers(&["D;0"]);

    assert!(rig.mouse_is_reset());
}

#[test]
fn an_aidless_foreign_c_with_freminal_active_touches_nothing() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=freminal-1", "B", "C"]);
    assert_eq!(rig.presence(), ShellIntegrationPresence::Active);
    rig.markers(&["A;aid=freminal-2"]);
    let before = rig.state.handler.buffer().command_blocks()[1].clone();

    rig.markers(&["B", "C"]);

    let after = &rig.state.handler.buffer().command_blocks()[1];
    assert_eq!(after.command_start_row, before.command_start_row);
    assert_eq!(after.output_start_row, before.output_start_row);
}

#[test]
fn an_aidless_foreign_c_marks_only_the_innermost_foreign_block() {
    let mut rig = Rig::new();
    rig.markers(&["A;aid=sh", "A;aid=py", "C"]);
    let blocks = rig.state.handler.buffer().command_blocks();
    assert!(blocks[0].output_start_row.is_none());
    assert!(blocks[1].output_start_row.is_some());
}

#[test]
fn an_outer_d_that_closes_a_nested_block_ends_the_inner_running_command_too() {
    let mut rig = Rig::new();
    rig.markers(&[
        "A;aid=freminal-1",
        "C;aid=freminal-1",
        "A;aid=freminal-2",
        "C;aid=freminal-2",
    ]);

    // The outer `D` closes both blocks.
    rig.markers(&["D;0;aid=freminal-1"]);
    assert_eq!(
        rig.statuses(),
        vec![CommandStatus::Success, CommandStatus::Unknown]
    );
    rig.set_mouse();

    // The inner command ended with it: its own `D` later has nothing to end.
    rig.markers(&["D;0;aid=freminal-2"]);

    assert!(!rig.mouse_is_reset());
}

#[test]
fn err_with_a_non_numeric_value_fails_the_block_without_a_code() {
    let mut rig = Rig::new();
    rig.markers(&["A", "C", "D;0;err=CANCEL"]);
    assert_eq!(rig.statuses(), vec![CommandStatus::FailedWithoutCode]);
    assert_eq!(
        rig.state.handler.buffer().command_blocks()[0].exit_code,
        None
    );
}

#[test]
fn err_follows_the_semantic_prompts_rules_end_to_end() {
    let mut rig = Rig::new();
    rig.markers(&[
        "A;aid=a",
        "C;aid=a",
        "D;0;err=0;aid=a",
        "A;aid=b",
        "C;aid=b",
        "D;1;err=;aid=b",
        "A;aid=c",
        "C;aid=c",
        "D;0;err=2;aid=c",
        "A;aid=d",
        "C;aid=d",
        "D;3;aid=d",
    ]);
    assert_eq!(
        rig.statuses(),
        vec![
            CommandStatus::Failure(0),
            CommandStatus::Success,
            CommandStatus::Failure(2),
            CommandStatus::Failure(3),
        ]
    );
}

#[test]
fn a_secondary_prompt_with_no_open_block_creates_nothing() {
    let mut rig = Rig::new();
    rig.markers(&["A;k=s"]);
    assert_eq!(rig.statuses(), Vec::<CommandStatus>::new());
}

#[test]
fn n_closing_a_nested_running_block_ends_its_running_claim_too() {
    let mut rig = Rig::new();
    rig.markers(&[
        "A;aid=freminal-k1",
        "C;aid=freminal-k1",
        "A;aid=freminal-k2",
        "C;aid=freminal-k2",
    ]);

    // `N` for the outer key implicitly closes it and the nested block.
    rig.markers(&["N;aid=freminal-k1"]);
    assert_eq!(
        rig.statuses(),
        vec![
            CommandStatus::Unknown,
            CommandStatus::Unknown,
            CommandStatus::Running
        ]
    );
    rig.set_mouse();

    // The nested command ended with it: its own `D` has nothing to end.
    rig.markers(&["D;0;aid=freminal-k2"]);

    assert!(!rig.mouse_is_reset());
}

#[test]
fn an_aidless_foreign_c_records_the_targeted_blocks_key_as_the_running_command() {
    // Eviction prunes the block, so only the running-command claim is left to
    // tell that the next prompt with the block's own `aid` ends the command.
    let mut rig = Rig::with_scrollback(Some(10));
    rig.markers(&["A;aid=123", "C"]);
    rig.feed(&b"output\r\n".repeat(100));
    assert!(rig.state.handler.buffer().command_blocks().is_empty());
    rig.set_mouse();

    rig.markers(&["A;aid=123"]);

    assert!(rig.mouse_is_reset());
}

#[test]
fn an_aidless_foreign_d_closing_a_nested_prompt_keeps_the_outer_running_claim() {
    // `D;0` with no `aid` finishes only the innermost block (py), so the outer
    // command (sh) is still running.  Once eviction prunes sh's block, its own
    // `D` has only the running-command claim to find.
    let mut rig = Rig::with_scrollback(Some(10));
    rig.markers(&["A;aid=sh", "C;aid=sh", "A;aid=py", "D;0"]);
    rig.feed(&b"output\r\n".repeat(100));
    assert!(rig.state.handler.buffer().command_blocks().is_empty());
    rig.set_mouse();

    rig.markers(&["D;0;aid=sh"]);

    assert!(rig.mouse_is_reset());
}
