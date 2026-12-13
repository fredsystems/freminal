// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A trusted OSC 133 `D` that closes an open command block turns off the
//! input-reporting modes a program that died left on, driven through raw
//! bytes with the host capability the GUI derives from
//! `[shell_integration] reset_input_modes_on_command_end`.
//!
//! The reset set is mouse tracking and encoding, focus reporting (`?1004`),
//! both kitty keyboard stacks, modifyOtherKeys, in-band resize (`?2048`) and
//! the application escape key (`?7727`).  Bracketed paste and DECCKM stand in
//! for every mode outside that set.

use freminal_common::buffer_states::modes::{
    application_escape_key::ApplicationEscapeKey,
    decckm::Decckm,
    mouse::{MouseEncoding, MouseTrack},
    rl_bracket::RlBracket,
    xtmsewin::XtMseWin,
};
use freminal_common::host_capabilities::{CommandEndModeReset, HostCapabilities};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

/// The `fid` of the block the shell integration opens.
const FID: &str = "blk1";

/// Every mode of the reset set, then two outside it.
const SET_MODES: &[u8] =
    b"\x1b[?1003h\x1b[?1006h\x1b[?1004h\x1b[>1u\x1b[>4;2m\x1b[?2048h\x1b[?7727h\x1b[?2004h\x1b[?1h";

/// `OSC 133 ; <marker> ; freminal=1 ; fid=<fid> ST`, the way the shell
/// integration emits it.
fn marker(letter: &str, fid: &str) -> Vec<u8> {
    format!("\x1b]133;{letter};freminal=1;fid={fid}\x1b\\").into_bytes()
}

/// A trusted `D` carrying exit code 0.
fn trusted_d(fid: &str) -> Vec<u8> {
    format!("\x1b]133;D;0;freminal=1;fid={fid}\x1b\\").into_bytes()
}

/// A `D` without freminal's tag, as a foreign shell integration emits it.
const UNTAGGED_D: &[u8] = b"\x1b]133;D;0\x1b\\";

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

/// A terminal state plus the PTY channel it writes to.
struct Rig {
    state: TerminalState,
    rx: crossbeam_channel::Receiver<PtyWrite>,
}

impl Rig {
    fn new(capability: CommandEndModeReset) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut state = TerminalState::new(tx, None);
        state.set_win_size(80, 24, 8, 16);
        state.handler.set_host_capabilities(HostCapabilities {
            command_end_mode_reset: capability,
            ..HostCapabilities::default()
        });
        Self { state, rx }
    }

    /// A rig with the reset enabled, a block open under [`FID`] and the modes
    /// set, with the setup replies drained.
    fn ready() -> Self {
        let mut rig = Self::new(CommandEndModeReset::Enabled);
        rig.open_block();
        rig.set_modes();
        rig
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.state.handle_incoming_data(bytes);
    }

    /// Prompt, command input and command output: the block is open.
    fn open_block(&mut self) {
        for letter in ["A", "B", "C"] {
            self.feed(&marker(letter, FID));
        }
    }

    /// Turn the reset set on, on both screens' kitty stacks, then drain the
    /// replies the setup produced (`?2048h` reports the size at once).
    fn set_modes(&mut self) {
        self.feed(SET_MODES);
        self.feed(b"\x1b[?1049h\x1b[>1u\x1b[?1049l");
        assert!(self.all_set(), "the setup must turn every mode on");
        self.drain();
    }

    /// Everything written to the PTY since the last drain.
    fn drain(&self) -> Vec<PtyWrite> {
        self.rx.try_iter().collect()
    }

    /// The DECRPM status digit of a DEC private mode (`1` set, `2` reset).
    fn private_mode_status(&mut self, mode: u16) -> u8 {
        self.feed(format!("\x1b[?{mode}$p").as_bytes());
        let reply: Vec<u8> = self
            .drain()
            .into_iter()
            .filter_map(|msg| match msg {
                PtyWrite::Write(bytes) => Some(bytes),
                PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => None,
            })
            .flatten()
            .collect();
        let text = String::from_utf8_lossy(&reply).into_owned();
        text.strip_suffix("$y")
            .and_then(|head| head.rsplit(';').next())
            .and_then(|digits| digits.parse::<u8>().ok())
            .unwrap_or_else(|| panic!("no DECRPM reply for ?{mode}: {text:?}"))
    }

    /// The kitty flags of the screen that is not showing, found by switching
    /// to it and back.
    fn other_screen_kitty_flags(&mut self) -> u32 {
        self.feed(b"\x1b[?1049h");
        let flags = self.state.handler.kitty_keyboard_flags();
        self.feed(b"\x1b[?1049l");
        self.drain();
        flags
    }

    fn all_set(&mut self) -> bool {
        self.state.modes.mouse_tracking == MouseTrack::XtMseAny
            && self.state.modes.mouse_encoding == MouseEncoding::Sgr
            && self.state.modes.focus_reporting == XtMseWin::Enabled
            && self.state.handler.kitty_keyboard_flags() == 1
            && self.other_screen_kitty_flags() == 1
            && self.state.handler.modify_other_keys_level() == 2
            && self.private_mode_status(2048) == 1
            && self.state.handler.application_escape_key() == ApplicationEscapeKey::Set
    }

    fn all_reset(&mut self) -> bool {
        self.state.modes.mouse_tracking == MouseTrack::NoTracking
            && self.state.modes.mouse_encoding == MouseEncoding::X11
            && self.state.modes.focus_reporting == XtMseWin::Disabled
            && self.state.handler.kitty_keyboard_flags() == 0
            && self.other_screen_kitty_flags() == 0
            && self.state.handler.modify_other_keys_level() == 0
            && self.private_mode_status(2048) == 2
            && self.state.handler.application_escape_key() == ApplicationEscapeKey::Reset
    }

    /// The modes outside the reset set the setup turned on.
    fn outside_modes_survive(&self) -> bool {
        self.state.modes.bracketed_paste == RlBracket::Enabled
            && self.state.modes.cursor_key == Decckm::Application
    }
}

#[test]
fn a_trusted_d_that_closes_a_block_resets_the_input_reporting_set() {
    let mut rig = Rig::ready();

    rig.feed(&trusted_d(FID));

    assert!(rig.all_reset(), "every mode of the set must be off");
    assert!(
        rig.outside_modes_survive(),
        "bracketed paste and DECCKM are not in the set"
    );
}

#[test]
fn the_reset_writes_nothing_to_the_pty() {
    let mut rig = Rig::ready();

    rig.feed(&trusted_d(FID));

    assert!(
        rig.drain().is_empty(),
        "the reset must not send anything to the application"
    );
}

#[test]
fn an_untagged_d_resets_nothing() {
    let mut rig = Rig::ready();

    rig.feed(UNTAGGED_D);

    assert!(rig.all_set());
    assert!(rig.outside_modes_survive());
}

#[test]
fn a_d_with_an_unknown_fid_resets_nothing_and_leaves_the_block_open() {
    let mut rig = Rig::ready();

    rig.feed(&trusted_d("someone-else"));
    assert!(rig.all_set(), "a D for a block that is not open is ignored");

    rig.feed(&trusted_d(FID));
    assert!(
        rig.all_reset(),
        "the block is still open: its own D still resets"
    );
}

#[test]
fn a_d_with_no_open_block_resets_nothing() {
    // The first prompt of a session: a D arrives before any A.
    let mut rig = Rig::new(CommandEndModeReset::Enabled);
    rig.set_modes();

    rig.feed(&trusted_d(FID));

    assert!(rig.all_set());
}

#[test]
fn a_second_d_for_a_closed_block_resets_nothing() {
    let mut rig = Rig::ready();
    rig.feed(&trusted_d(FID));
    assert!(rig.all_reset());

    // A program that starts afterwards turns the modes on again; the shell
    // repeating the D for the already-closed block must not undo that.
    rig.set_modes();
    rig.feed(&trusted_d(FID));

    assert!(rig.all_set());
}

#[test]
fn with_the_capability_disabled_nothing_resets() {
    let mut rig = Rig::new(CommandEndModeReset::Disabled);
    rig.open_block();
    rig.set_modes();

    rig.feed(&trusted_d(FID));

    assert!(rig.all_set());
    assert!(rig.outside_modes_survive());
}

#[test]
fn a_d_through_tmux_passthrough_resets_the_set() {
    let mut rig = Rig::ready();

    rig.feed(&tmux_wrap(&trusted_d(FID)));

    assert!(rig.all_reset());
    assert!(rig.outside_modes_survive());
}

#[test]
fn a_block_opened_and_closed_through_nested_tmux_passthrough_resets_the_set() {
    let mut rig = Rig::new(CommandEndModeReset::Enabled);
    for letter in ["A", "B", "C"] {
        rig.feed(&tmux_wrap(&tmux_wrap(&marker(letter, FID))));
    }
    rig.set_modes();

    rig.feed(&tmux_wrap(&tmux_wrap(&trusted_d(FID))));

    assert!(rig.all_reset());
}

#[test]
fn a_d_through_tmux_passthrough_that_is_untagged_resets_nothing() {
    let mut rig = Rig::ready();

    rig.feed(&tmux_wrap(UNTAGGED_D));

    assert!(rig.all_set());
}

#[test]
fn a_d_does_not_undo_a_mode_set_after_it_in_the_same_read() {
    let mut rig = Rig::ready();

    let mut read = trusted_d(FID);
    read.extend_from_slice(b"\x1b[?1000h\x1b[?1004h");
    rig.feed(&read);

    assert_eq!(
        rig.state.modes.mouse_tracking,
        MouseTrack::XtMseX11,
        "the ?1000h after the D is what the program asked for"
    );
    assert_eq!(rig.state.modes.focus_reporting, XtMseWin::Enabled);
    assert_eq!(
        rig.state.modes.mouse_encoding,
        MouseEncoding::X11,
        "the D reset the encoding the program had set before it"
    );
    assert_eq!(rig.state.handler.modify_other_keys_level(), 0);
}

#[test]
fn a_mode_set_before_the_d_in_the_same_read_is_reset() {
    let mut rig = Rig::new(CommandEndModeReset::Enabled);
    rig.open_block();
    rig.drain();

    let mut read = SET_MODES.to_vec();
    read.extend_from_slice(&trusted_d(FID));
    rig.feed(&read);

    assert_eq!(rig.state.modes.mouse_tracking, MouseTrack::NoTracking);
    assert_eq!(rig.state.handler.modify_other_keys_level(), 0);
    assert!(rig.outside_modes_survive());
}
