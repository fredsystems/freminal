// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! End-to-end tests for the kitty multiple-cursors protocol
//! (`CSI > SHAPE ; TYPE:COORDS ... SP q`).
//!
//! Every test feeds raw bytes through `TerminalEmulator::handle_incoming_data`
//! and observes the extra cursors only through their replies: the exact bytes
//! the terminal writes to the PTY for `CSI > 100 SP q` (the cursors) and
//! `CSI > 101 SP q` (the colour pair). The screen is 80 x 24 unless a test
//! resizes it.

use std::fmt::Write;

use crossbeam_channel::Receiver;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::interface::TerminalEmulator;

const RIS: &[u8] = b"\x1bc";
const DECSTR: &[u8] = b"\x1b[!p";
const QUERY_CURSORS: &[u8] = b"\x1b[>100 q";
const QUERY_COLORS: &[u8] = b"\x1b[>101 q";
const QUERY_SUPPORT: &[u8] = b"\x1b[> q";
const CLEAR_ALL: &[u8] = b"\x1b[>0;4 q";
const FULL_SCREEN_BLOCK: &[u8] = b"\x1b[>1;4 q";
const ED2: &[u8] = b"\x1b[2J";
const ED3: &[u8] = b"\x1b[3J";
const ED22: &[u8] = b"\x1b[22J";

const WIDTH: usize = 80;
const HEIGHT: usize = 24;

/// The 7-bit reply `ESC [ <body> `.
fn reply(body: &str) -> Vec<u8> {
    format!("\x1b[{body}").into_bytes()
}

/// A colour pair reply for the given wire forms.
fn colors(text: &str, cursor: &str) -> Vec<u8> {
    reply(&format!(">101;30:{text};40:{cursor} q"))
}

fn empty_cursors() -> Vec<u8> {
    reply(">100 q")
}

/// The `100` reply for the given `SHAPE:4:ROW:LEFT:ROW:RIGHT` groups.
fn cursors(groups: &[&str]) -> Vec<u8> {
    let mut body = String::from(">100");
    for group in groups {
        body.push(';');
        body.push_str(group);
    }
    body.push_str(" q");
    reply(&body)
}

/// The `100` reply when every cell of the screen holds `shape`: one run per row.
fn full_screen_reply(shape: usize) -> Vec<u8> {
    let rows: Vec<String> = (1..=HEIGHT)
        .map(|row| format!("{shape}:4:{row}:1:{row}:{WIDTH}"))
        .collect();
    let groups: Vec<&str> = rows.iter().map(String::as_str).collect();
    cursors(&groups)
}

/// Which escape pair switches to and from the alternate screen.
#[derive(Clone, Copy, Debug)]
enum AltMode {
    Mode47,
    Mode1047,
    Mode1049,
}

impl AltMode {
    const ALL: [Self; 3] = [Self::Mode47, Self::Mode1047, Self::Mode1049];

    const fn enter(self) -> &'static [u8] {
        match self {
            Self::Mode47 => b"\x1b[?47h",
            Self::Mode1047 => b"\x1b[?1047h",
            Self::Mode1049 => b"\x1b[?1049h",
        }
    }

    const fn leave(self) -> &'static [u8] {
        match self {
            Self::Mode47 => b"\x1b[?47l",
            Self::Mode1047 => b"\x1b[?1047l",
            Self::Mode1049 => b"\x1b[?1049l",
        }
    }
}

struct Rig {
    emu: TerminalEmulator,
    rx: Receiver<PtyWrite>,
}

impl Rig {
    fn new() -> Self {
        let (mut emu, rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(WIDTH, HEIGHT, 8, 16);
        let rig = Self { emu, rx };
        rig.drain();
        rig
    }

    fn drain(&self) -> Vec<u8> {
        self.rx
            .try_iter()
            .filter_map(|msg| match msg {
                PtyWrite::Write(bytes) => Some(bytes),
                PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => None,
            })
            .flatten()
            .collect()
    }

    /// Feed `bytes` in one read and return everything written to the PTY.
    fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.emu.handle_incoming_data(bytes);
        self.drain()
    }

    fn cursors(&mut self) -> Vec<u8> {
        self.feed(QUERY_CURSORS)
    }

    fn colors(&mut self) -> Vec<u8> {
        self.feed(QUERY_COLORS)
    }

    fn resize(&mut self, width: usize, height: usize) {
        self.emu.handle_resize_event(width, height, 8, 16);
        self.drain();
    }
}

#[test]
fn support_query_lists_every_capability() {
    let mut rig = Rig::new();
    assert_eq!(rig.feed(QUERY_SUPPORT), reply(">1;2;3;29;30;40;100;101 q"));
}

#[test]
fn nothing_set_gives_the_empty_reply() {
    let mut rig = Rig::new();
    assert_eq!(rig.cursors(), empty_cursors());
    assert_eq!(rig.colors(), colors("0", "0"));
}

#[test]
fn spec_quickstart_follow_main_example() {
    let mut rig = Rig::new();
    assert_eq!(rig.feed(b"\x1b[>29;2:4:5 q").len(), 0);
    assert_eq!(rig.cursors(), cursors(&["29:4:4:5:4:5"]));
}

#[test]
fn spec_quickstart_mixed_shapes_on_one_line() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[>1;2:7:1 q\x1b[>2;2:7:3 q\x1b[>3;2:7:5;2:7:7 q");
    assert_eq!(
        rig.cursors(),
        cursors(&["1:4:7:1:7:1", "2:4:7:3:7:3", "3:4:7:5:7:5", "3:4:7:7:7:7"])
    );
}

#[test]
fn spec_point_and_rectangle_example() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[>1;2:3:4;4:5:6:7:8 q");
    assert_eq!(
        rig.cursors(),
        cursors(&["1:4:3:4:3:4", "1:4:5:6:5:8", "1:4:6:6:6:8", "1:4:7:6:7:8",])
    );
}

#[test]
fn clear_all_with_the_empty_rectangle() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[>1;2:3:4;2:9:9 q");
    rig.feed(CLEAR_ALL);
    assert_eq!(rig.cursors(), empty_cursors());
}

#[test]
fn clear_by_point_removes_only_that_cell() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[>1;4:2:2:2:4 q");
    rig.feed(b"\x1b[>0;2:2:3 q");
    assert_eq!(rig.cursors(), cursors(&["1:4:2:2:2:2", "1:4:2:4:2:4"]));
}

#[test]
fn clear_by_rectangle_removes_the_rectangle() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[>2;4:1:1:2:3 q");
    rig.feed(b"\x1b[>0;4:1:2:2:2 q");
    assert_eq!(
        rig.cursors(),
        cursors(&["2:4:1:1:1:1", "2:4:1:3:1:3", "2:4:2:1:2:1", "2:4:2:3:2:3"])
    );
}

#[test]
fn full_screen_sets_every_row_and_clears_back_to_empty() {
    let mut rig = Rig::new();
    rig.feed(FULL_SCREEN_BLOCK);
    assert_eq!(rig.cursors(), full_screen_reply(1));
    rig.feed(CLEAR_ALL);
    assert_eq!(rig.cursors(), empty_cursors());
}

#[test]
fn cells_outside_the_screen_are_ignored_and_rectangles_clipped() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[>1;2:0:5;2:5:0;2:25:1;2:1:81;2:200:200 q");
    assert_eq!(rig.cursors(), empty_cursors());
    rig.feed(b"\x1b[>2;4:23:79:99:99 q");
    assert_eq!(
        rig.cursors(),
        cursors(&["2:4:23:79:23:80", "2:4:24:79:24:80"])
    );
    rig.feed(CLEAR_ALL);
    rig.feed(b"\x1b[>3;4:0:0:1:2 q");
    assert_eq!(rig.cursors(), cursors(&["3:4:1:1:1:2"]));
}

#[test]
fn odd_trailing_coordinate_and_short_rectangle() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[>1;2:2:3:9 q");
    assert_eq!(rig.cursors(), cursors(&["1:4:2:3:2:3"]));
    rig.feed(CLEAR_ALL);
    // One to three numbers after a type-4 are the full screen.
    rig.feed(b"\x1b[>1;4:1:2 q");
    assert_eq!(rig.cursors(), full_screen_reply(1));
}

#[test]
fn a_type_zero_extra_stays_put_when_the_cursor_moves() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[3;7H\x1b[>1;0 q\x1b[10;10H");
    assert_eq!(rig.cursors(), cursors(&["1:4:3:7:3:7"]));
    rig.feed(b"\x1b[1;1H");
    assert_eq!(rig.cursors(), cursors(&["1:4:3:7:3:7"]));
}

#[test]
fn coordinates_ignore_origin_mode_and_margins() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?6h\x1b[5;10r\x1b[?69h\x1b[10;40s");
    rig.feed(b"\x1b[>1;2:1:1;2:24:80 q");
    assert_eq!(rig.cursors(), cursors(&["1:4:1:1:1:1", "1:4:24:80:24:80"]));
}

#[test]
fn colors_are_stored_and_reported_per_space() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[>30;2:1:2:3 q\x1b[>40;5:9 q");
    assert_eq!(rig.colors(), colors("2:1:2:3", "5:9"));
    rig.feed(b"\x1b[>30;1 q\x1b[>40;0 q");
    assert_eq!(rig.colors(), colors("1", "0"));
}

#[test]
fn colors_survive_ed_and_a_screen_switch_but_cells_do_not() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[>30;1 q\x1b[>40;2:9:8:7 q");
    for erase in [ED2, ED3, ED22] {
        rig.feed(FULL_SCREEN_BLOCK);
        rig.feed(erase);
        assert_eq!(rig.cursors(), empty_cursors());
        assert_eq!(rig.colors(), colors("1", "2:9:8:7"));
    }
    for mode in AltMode::ALL {
        rig.feed(FULL_SCREEN_BLOCK);
        rig.feed(mode.enter());
        assert_eq!(rig.cursors(), empty_cursors(), "{mode:?}");
        assert_eq!(rig.colors(), colors("1", "2:9:8:7"), "{mode:?}");
        rig.feed(mode.leave());
    }
}

#[test]
fn ed22_removes_the_extras_on_both_screens() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[>40;5:3 q");
    // Primary screen: ED 22 pushes the screen into scrollback.
    rig.feed(b"\x1b[>1;2:2:3;4:5:1:5:4 q");
    rig.feed(ED22);
    assert_eq!(rig.cursors(), empty_cursors());
    // Alternate screen: ED 22 is a plain ED 2 there, and still removes them.
    rig.feed(b"\x1b[?1049h");
    rig.feed(FULL_SCREEN_BLOCK);
    rig.feed(ED22);
    assert_eq!(rig.cursors(), empty_cursors());
    assert_eq!(rig.colors(), colors("0", "5:3"));
}

#[test]
fn ris_and_decstr_remove_cursors_and_colors() {
    for reset in [RIS, DECSTR] {
        let mut rig = Rig::new();
        rig.feed(b"\x1b[>1;2:5:5 q\x1b[>30;1 q\x1b[>40;5:3 q");
        rig.feed(reset);
        assert_eq!(rig.cursors(), empty_cursors());
        assert_eq!(rig.colors(), colors("0", "0"));
    }
}

#[test]
fn ed0_ed1_and_el_leave_the_extras() {
    for erase in [
        &b"\x1b[J"[..],
        b"\x1b[1J",
        b"\x1b[K",
        b"\x1b[1K",
        b"\x1b[2K",
    ] {
        let mut rig = Rig::new();
        rig.feed(b"\x1b[>1;2:5:5 q");
        rig.feed(erase);
        assert_eq!(rig.cursors(), cursors(&["1:4:5:5:5:5"]), "{erase:?}");
    }
}

#[test]
fn scrolling_and_line_editing_leave_the_extras() {
    let controls: [&[u8]; 9] = [
        b"\x1b[3S", b"\x1b[3T", b"\x1b[2L", b"\x1b[2M", b"\x1b[2@", b"\x1b[2P", b"\x1bD", b"\x1bM",
        b"\n\n\n",
    ];
    for control in controls {
        let mut rig = Rig::new();
        rig.feed(b"\x1b[>1;2:5:5 q");
        // Put the cursor on the bottom row and the top row in turn so that
        // IND and RI really scroll.
        rig.feed(b"\x1b[24;1H");
        rig.feed(control);
        rig.feed(b"\x1b[1;1H");
        rig.feed(control);
        assert_eq!(rig.cursors(), cursors(&["1:4:5:5:5:5"]), "{control:?}");
    }
}

#[test]
fn alternate_screen_switch_clears_in_every_mode() {
    for mode in AltMode::ALL {
        let mut rig = Rig::new();
        rig.feed(b"\x1b[>1;2:5:5 q");
        rig.feed(mode.enter());
        assert_eq!(rig.cursors(), empty_cursors(), "enter {mode:?}");
        rig.feed(b"\x1b[>2;2:6:6 q");
        rig.feed(mode.leave());
        assert_eq!(rig.cursors(), empty_cursors(), "leave {mode:?}");
    }
}

#[test]
fn re_entering_the_current_screen_keeps_the_extras() {
    for mode in AltMode::ALL {
        let mut rig = Rig::new();
        // Already on the primary screen: leaving it is not a switch.
        rig.feed(b"\x1b[>1;2:5:5 q");
        rig.feed(mode.leave());
        assert_eq!(rig.cursors(), cursors(&["1:4:5:5:5:5"]), "leave {mode:?}");

        // Already on the alternate screen: entering it again is not a switch
        // for `?47` and `?1047`.
        if !matches!(mode, AltMode::Mode1049) {
            rig.feed(mode.enter());
            rig.feed(b"\x1b[>2;2:6:6 q");
            rig.feed(mode.enter());
            assert_eq!(rig.cursors(), cursors(&["2:4:6:6:6:6"]), "enter {mode:?}");
        }
    }
}

#[test]
fn resize_drops_cells_outside_the_screen_and_keeps_the_rest() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[>1;2:2:5;2:2:70;2:20:5;2:20:70 q");
    rig.resize(60, 10);
    assert_eq!(rig.cursors(), cursors(&["1:4:2:5:2:5"]));
    rig.resize(100, 40);
    assert_eq!(rig.cursors(), cursors(&["1:4:2:5:2:5"]));
    rig.feed(b"\x1b[>2;2:30:90 q");
    assert_eq!(rig.cursors(), cursors(&["1:4:2:5:2:5", "2:4:30:90:30:90"]));
}

#[test]
fn deccolm_narrowing_drops_cells_beyond_the_new_width() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?40h\x1b[?3h");
    rig.feed(b"\x1b[>1;2:3:5;2:3:100 q");
    assert_eq!(rig.cursors(), cursors(&["1:4:3:5:3:5", "1:4:3:100:3:100"]));
    rig.feed(b"\x1b[?3l");
    assert_eq!(rig.cursors(), cursors(&["1:4:3:5:3:5"]));
}

#[test]
fn replies_use_eight_bit_framing_after_s8c1t() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b G");
    rig.feed(b"\x1b[>3;2:1:1 q");
    let mut expected = vec![0x9b];
    expected.extend_from_slice(b">100;3:4:1:1:1:1 q");
    assert_eq!(rig.cursors(), expected);

    let mut support = vec![0x9b];
    support.extend_from_slice(b">1;2;3;29;30;40;100;101 q");
    assert_eq!(rig.feed(QUERY_SUPPORT), support);

    let mut colors_reply = vec![0x9b];
    colors_reply.extend_from_slice(b">101;30:0;40:0 q");
    assert_eq!(rig.colors(), colors_reply);
}

#[test]
fn the_support_reply_comes_before_a_following_da1() {
    let mut rig = Rig::new();
    let out = rig.feed(b"\x1b[> q\x1b[c");
    let support = reply(">1;2;3;29;30;40;100;101 q");
    assert!(out.starts_with(&support), "{out:?}");
    let rest = &out[support.len()..];
    assert!(rest.starts_with(b"\x1b[?"), "{rest:?}");
    assert!(rest.ends_with(b"c"), "{rest:?}");
}

#[test]
fn queries_are_answered_in_order() {
    let mut rig = Rig::new();
    let out = rig.feed(b"\x1b[>1;2:1:1 q\x1b[>100 q\x1b[>101 q\x1b[> q");
    let mut expected = cursors(&["1:4:1:1:1:1"]);
    expected.extend(colors("0", "0"));
    expected.extend(reply(">1;2;3;29;30;40;100;101 q"));
    assert_eq!(out, expected);
}

/// A screen painted cell by cell in two alternating shapes has one run per
/// cell, far more than the reply cap holds: the reply stops at a whole group,
/// stays within the cap plus its framing and still ends in ` q`.
#[test]
fn a_reply_for_an_alternating_pattern_is_capped_at_a_group_boundary() {
    const COLS: usize = 400;
    const ROWS: usize = 100;
    // The body cap of the reply (`MAX_MULTI_CURSOR_REPLY_BYTES`).
    const CAP: usize = 64 * 1024;
    let mut rig = Rig::new();
    rig.resize(COLS, ROWS);
    rig.feed(FULL_SCREEN_BLOCK);
    for row in 1..=ROWS {
        let mut line = String::from("\x1b[>2");
        for col in (2..=COLS).step_by(2) {
            write!(line, ";2:{row}:{col}").expect("writing to a String cannot fail");
        }
        line.push_str(" q");
        assert!(line.len() < 64 * 1024);
        rig.feed(line.as_bytes());
    }

    let out = rig.cursors();
    assert!(
        out.len() <= CAP + b"\x1b[".len() + b" q".len(),
        "{}",
        out.len()
    );
    assert!(out.starts_with(b"\x1b[>100;1:4:1:1:1:1;2:4:1:2:1:2;"));
    let text = String::from_utf8(out).expect("the reply is ASCII");
    let body = text
        .strip_prefix("\x1b[")
        .and_then(|rest| rest.strip_suffix(" q"))
        .expect("one framed escape ending in ` q`");
    let groups: Vec<&str> = body.split(';').skip(1).collect();
    assert!(groups.len() < COLS * ROWS, "the reply is truncated");
    assert!(
        groups.iter().all(|g| g.split(':').count() == 6),
        "every group, the last included, is whole"
    );
}

#[test]
fn a_sequence_full_of_full_screen_targets_completes() {
    let mut rig = Rig::new();
    let mut input = b"\x1b[>1".to_vec();
    for _ in 0..30_000 {
        input.extend_from_slice(b";4");
    }
    input.extend_from_slice(b" q");
    assert!(input.len() < 64 * 1024);
    rig.feed(&input);
    assert_eq!(rig.cursors(), full_screen_reply(1));
}
