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
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut state = TerminalState::new(tx, None);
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
fn the_old_freminal_form_still_works_and_latches() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b]133;A;freminal=1;fid=old1\x1b\\");
    rig.feed(b"\x1b]133;C;freminal=1;fid=old1\x1b\\");
    assert_eq!(rig.presence(), ShellIntegrationPresence::Active);
    rig.feed(b"\x1b]133;D;0;freminal=1;fid=old1\x1b\\");
    assert_eq!(rig.statuses(), vec![CommandStatus::Success]);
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
fn a_secondary_prompt_with_no_open_block_creates_nothing() {
    let mut rig = Rig::new();
    rig.markers(&["A;k=s"]);
    assert_eq!(rig.statuses(), Vec::<CommandStatus>::new());
}
