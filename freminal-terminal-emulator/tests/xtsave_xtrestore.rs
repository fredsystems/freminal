// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! XTSAVE (`CSI ? Pm s`) and XTRESTORE (`CSI ? Pm r`), end to end through
//! `TerminalState`: the bare form kitty defines (every side-effect-free mode)
//! and the explicit list xterm defines, over one global slot.

use crossbeam_channel::Receiver;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const SAVE: &[u8] = b"\x1b[?s";
const RESTORE: &[u8] = b"\x1b[?r";

struct Rig {
    state: TerminalState,
    rx: Receiver<PtyWrite>,
}

impl Rig {
    fn new() -> Self {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut state = TerminalState::new(tx, None);
        state.set_win_size(100, 24, 8, 16);
        let rig = Self { state, rx };
        rig.drain();
        rig
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.state.handle_incoming_data(bytes);
    }

    /// The `PtyWrite::Write` payloads since the last drain, concatenated.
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

    /// DECRQM for `mode` (`"20"` for ANSI, `"?45"` for DEC private); the
    /// status digit reported: `1` set, `2` reset.
    fn status(&mut self, mode: &str) -> u8 {
        self.drain();
        self.feed(format!("\x1b[{mode}$p").as_bytes());
        let reply = self.drain();
        let text = String::from_utf8_lossy(&reply).into_owned();
        text.strip_suffix("$y")
            .and_then(|head| head.rsplit(';').next())
            .and_then(|digits| digits.parse::<u8>().ok())
            .unwrap_or_else(|| panic!("no DECRPM reply for {mode}: {text:?}"))
    }

    const fn width(&self) -> usize {
        self.state.handler.buffer().terminal_width()
    }

    fn cursor(&self) -> (usize, usize) {
        let pos = self.state.handler.cursor_pos();
        (pos.x, pos.y)
    }
}

/// One mode in the bare set: how to query it and how to flip it.
struct Mode {
    name: &'static str,
    query: &'static str,
    set: &'static [u8],
    reset: &'static [u8],
    /// The DEC private number for the list form; `None` for the ANSI modes
    /// and DECARM, which only the bare form reaches.
    code: Option<&'static str>,
}

const BARE_SET: &[Mode] = &[
    Mode {
        name: "LNM",
        query: "20",
        set: b"\x1b[20h",
        reset: b"\x1b[20l",
        code: None,
    },
    Mode {
        name: "IRM",
        query: "4",
        set: b"\x1b[4h",
        reset: b"\x1b[4l",
        code: None,
    },
    Mode {
        name: "DECARM",
        query: "?8",
        set: b"\x1b[?8h",
        reset: b"\x1b[?8l",
        code: None,
    },
    Mode {
        name: "bracketed paste",
        query: "?2004",
        set: b"\x1b[?2004h",
        reset: b"\x1b[?2004l",
        code: Some("2004"),
    },
    Mode {
        name: "focus reporting",
        query: "?1004",
        set: b"\x1b[?1004h",
        reset: b"\x1b[?1004l",
        code: Some("1004"),
    },
    Mode {
        name: "colour-scheme reports",
        query: "?2031",
        set: b"\x1b[?2031h",
        reset: b"\x1b[?2031l",
        code: Some("2031"),
    },
    Mode {
        name: "paste events",
        query: "?5522",
        set: b"\x1b[?5522h",
        reset: b"\x1b[?5522l",
        code: Some("5522"),
    },
    Mode {
        name: "in-band resize",
        query: "?2048",
        set: b"\x1b[?2048h",
        reset: b"\x1b[?2048l",
        code: Some("2048"),
    },
    Mode {
        name: "DECCKM",
        query: "?1",
        set: b"\x1b[?1h",
        reset: b"\x1b[?1l",
        code: Some("1"),
    },
    Mode {
        name: "DECTCEM",
        query: "?25",
        set: b"\x1b[?25h",
        reset: b"\x1b[?25l",
        code: Some("25"),
    },
    Mode {
        name: "DECAWM",
        query: "?7",
        set: b"\x1b[?7h",
        reset: b"\x1b[?7l",
        code: Some("7"),
    },
    Mode {
        name: "mouse X10",
        query: "?9",
        set: b"\x1b[?9h",
        reset: b"\x1b[?9l",
        code: Some("9"),
    },
    Mode {
        name: "mouse normal",
        query: "?1000",
        set: b"\x1b[?1000h",
        reset: b"\x1b[?1000l",
        code: Some("1000"),
    },
    Mode {
        name: "mouse button",
        query: "?1002",
        set: b"\x1b[?1002h",
        reset: b"\x1b[?1002l",
        code: Some("1002"),
    },
    Mode {
        name: "mouse any",
        query: "?1003",
        set: b"\x1b[?1003h",
        reset: b"\x1b[?1003l",
        code: Some("1003"),
    },
    Mode {
        name: "encoding UTF-8",
        query: "?1005",
        set: b"\x1b[?1005h",
        reset: b"\x1b[?1005l",
        code: Some("1005"),
    },
    Mode {
        name: "encoding SGR",
        query: "?1006",
        set: b"\x1b[?1006h",
        reset: b"\x1b[?1006l",
        code: Some("1006"),
    },
    Mode {
        name: "encoding SGR pixels",
        query: "?1016",
        set: b"\x1b[?1016h",
        reset: b"\x1b[?1016l",
        code: Some("1016"),
    },
    Mode {
        name: "DECSCNM",
        query: "?5",
        set: b"\x1b[?5h",
        reset: b"\x1b[?5l",
        code: Some("5"),
    },
];

/// Which way a mode is put.
#[derive(Clone, Copy, Debug)]
enum Level {
    On,
    Off,
}

impl Level {
    const BOTH: [Self; 2] = [Self::On, Self::Off];

    const fn flipped(self) -> Self {
        match self {
            Self::On => Self::Off,
            Self::Off => Self::On,
        }
    }

    /// The DECRQM status digit for a mode at this level.
    const fn status(self) -> u8 {
        match self {
            Self::On => 1,
            Self::Off => 2,
        }
    }
}

/// Put `mode` at `level` and drop the replies.
fn put(rig: &mut Rig, mode: &Mode, level: Level) {
    rig.feed(match level {
        Level::On => mode.set,
        Level::Off => mode.reset,
    });
    rig.drain();
}

/// Save with `save`, flip the one mode, restore with `restore`; the mode must
/// be back to what it was at the save.
fn round_trip(mode: &Mode, was: Level, save: &[u8], restore: &[u8]) {
    let mut rig = Rig::new();
    put(&mut rig, mode, was);
    assert_eq!(rig.status(mode.query), was.status(), "{}", mode.name);

    rig.feed(save);
    put(&mut rig, mode, was.flipped());
    assert_eq!(
        rig.status(mode.query),
        was.flipped().status(),
        "{}",
        mode.name
    );

    rig.feed(restore);
    assert_eq!(
        rig.status(mode.query),
        was.status(),
        "{} was not restored (was {was:?})",
        mode.name
    );
}

#[test]
fn bare_form_round_trips_every_mode_both_ways() {
    for mode in BARE_SET {
        for was in Level::BOTH {
            round_trip(mode, was, SAVE, RESTORE);
        }
    }
}

#[test]
fn list_form_round_trips_every_mode_with_a_dec_number() {
    for mode in BARE_SET {
        let Some(code) = mode.code else { continue };
        let save = format!("\x1b[?{code}s").into_bytes();
        let restore = format!("\x1b[?{code}r").into_bytes();
        for was in Level::BOTH {
            round_trip(mode, was, &save, &restore);
        }
    }
}

#[test]
fn list_form_with_several_modes_round_trips_them_together() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?1004h\x1b[?2004h\x1b[?25l");
    rig.feed(b"\x1b[?1004;2004;25s");
    rig.feed(b"\x1b[?1004l\x1b[?2004l\x1b[?25h");
    rig.feed(b"\x1b[?1004;2004;25r");
    assert_eq!(rig.status("?1004"), 1);
    assert_eq!(rig.status("?2004"), 1);
    assert_eq!(rig.status("?25"), 2);
}

#[test]
fn a_list_saves_only_what_it_lists() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?1004h\x1b[?2004h");
    rig.feed(b"\x1b[?1004s"); // only focus reporting is saved
    rig.feed(b"\x1b[?1004l\x1b[?2004l");
    rig.feed(b"\x1b[?2004h"); // bracketed paste is now set again, unsaved
    rig.feed(b"\x1b[?1004r");
    assert_eq!(rig.status("?1004"), 1, "the listed mode is restored");
    assert_eq!(
        rig.status("?2004"),
        1,
        "a mode the restore does not list is left alone"
    );
}

#[test]
fn a_list_restore_of_an_unsaved_mode_applies_its_reset_value() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?1004h\x1b[?2004h");
    rig.feed(b"\x1b[?1004s"); // bracketed paste was never saved
    rig.feed(b"\x1b[?1004;2004r");
    assert_eq!(rig.status("?1004"), 1);
    assert_eq!(rig.status("?2004"), 2, "never saved: restored to reset");
}

#[test]
fn a_bare_restore_after_a_list_save_restores_listed_and_defaults_the_rest() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?1004h\x1b[?2004h");
    rig.feed(b"\x1b[?1004s");
    rig.feed(b"\x1b[?1004l\x1b[?7l"); // listed, then changed; autowrap changed
    rig.feed(RESTORE);
    assert_eq!(rig.status("?1004"), 1, "saved by the list");
    assert_eq!(rig.status("?2004"), 2, "never saved: default (off)");
    assert_eq!(rig.status("?7"), 1, "never saved: default (on), not reset");
}

#[test]
fn restoring_without_a_save_applies_power_on_defaults() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?25l\x1b[?7l\x1b[?8l\x1b[?2004h\x1b[?1h\x1b[4h");
    rig.feed(RESTORE);
    assert_eq!(rig.status("?25"), 1, "the cursor is visible");
    assert_eq!(rig.status("?7"), 1, "autowrap is on");
    assert_eq!(rig.status("?8"), 1, "auto-repeat is on");
    assert_eq!(rig.status("?2004"), 2);
    assert_eq!(rig.status("?1"), 2);
    assert_eq!(rig.status("4"), 2);
    assert!(rig.state.handler.show_cursor());
}

#[test]
fn a_list_restore_without_a_save_applies_reset_values() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?25;7r");
    assert_eq!(rig.status("?25"), 2);
    assert_eq!(rig.status("?7"), 2);
}

#[test]
fn a_later_save_replaces_the_earlier_one() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?2004h\x1b[?2004s\x1b[?2004l\x1b[?2004s\x1b[?2004h\x1b[?2004r");
    assert_eq!(rig.status("?2004"), 2);
}

#[test]
fn mouse_codes_share_one_tracking_slot() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?1003h");
    rig.feed(b"\x1b[?1000s"); // saves the level, which is 1003
    rig.feed(b"\x1b[?1000l");
    assert_eq!(rig.status("?1003"), 2);
    rig.feed(b"\x1b[?1002r"); // any tracking code restores that level
    assert_eq!(rig.status("?1003"), 1, "the saved level comes back");
    assert_eq!(rig.status("?1002"), 2);
}

#[test]
fn x10_mouse_has_its_own_slot_holding_the_level() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?1002h");
    rig.feed(b"\x1b[?9s"); // its own slot, holding level 1002
    rig.feed(b"\x1b[?1000s"); // the shared slot, also 1002
    rig.feed(b"\x1b[?1003h");
    rig.feed(b"\x1b[?9r");
    assert_eq!(rig.status("?1002"), 1, "the ?9 slot holds the whole level");
    rig.feed(b"\x1b[?1003h\x1b[?1000r");
    assert_eq!(rig.status("?1002"), 1);
}

#[test]
fn the_encoding_codes_share_one_slot() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?1006h\x1b[?1005s\x1b[?1006l");
    rig.feed(b"\x1b[?1016r");
    assert_eq!(rig.status("?1006"), 1, "the saved encoding comes back");
}

// ── ?3 and ?6 ──────────────────────────────────────────────────────────────

#[test]
fn deccolm_is_restored_through_the_normal_resize_path() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?40h\x1b[?3h");
    assert_eq!(rig.width(), 132);
    rig.feed(b"\x1b[?3s");
    rig.feed(b"\x1b[?3l");
    assert_eq!(rig.width(), 100, "?3l returns to the width before ?3h");
    rig.feed(b"\x1b[?3r");
    assert_eq!(rig.width(), 132, "restoring ?3 switches back to 132");
}

#[test]
fn deccolm_is_not_saved_while_column_switching_is_off() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?40h\x1b[?3h\x1b[?3s"); // slot holds 132
    rig.feed(b"\x1b[?3l"); // back to the original width
    rig.feed(b"\x1b[?40l\x1b[?3s"); // not saved: switching is off
    rig.feed(b"\x1b[?40h\x1b[?3r");
    assert_eq!(rig.width(), 132, "the earlier save is still in the slot");
}

#[test]
fn deccolm_is_not_restored_while_column_switching_is_off() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?40h\x1b[?3h\x1b[?3s\x1b[?3l");
    assert_eq!(rig.width(), 100, "?3l returns to the width before ?3h");
    rig.feed(b"\x1b[?40l\x1b[?3r");
    assert_eq!(rig.width(), 100, "the restore is ignored without ?40");
}

#[test]
fn origin_mode_is_restored_and_homes_the_cursor() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?6h\x1b[?6s");
    rig.feed(b"\x1b[?6l\x1b[10;10H");
    assert_eq!(rig.status("?6"), 2);
    assert_ne!(rig.cursor(), (0, 0));
    rig.feed(b"\x1b[?6r");
    assert_eq!(rig.status("?6"), 1, "origin mode is back on");
    assert_eq!(rig.cursor(), (0, 0), "restoring it homes the cursor");
}

#[test]
fn origin_mode_is_not_in_the_bare_form() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?6h");
    rig.feed(SAVE);
    rig.feed(b"\x1b[?6l\x1b[10;10H");
    rig.feed(RESTORE);
    assert_eq!(rig.status("?6"), 2, "the bare form does not touch ?6");
    assert_eq!(rig.cursor(), (9, 9), "and does not home the cursor");
}

#[test]
fn deccolm_is_not_in_the_bare_form() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?40h\x1b[?3h");
    rig.feed(SAVE);
    rig.feed(b"\x1b[?3l");
    rig.feed(RESTORE);
    assert_eq!(rig.width(), 100, "the bare form does not touch ?3");
}

// ── ?1048 ──────────────────────────────────────────────────────────────────

#[test]
fn the_cursor_is_saved_and_restored_as_decsc_and_decrc() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[5;7H");
    assert!(!rig.state.handler.has_saved_cursor());
    rig.feed(b"\x1b[?1048s");
    assert!(rig.state.handler.has_saved_cursor());
    rig.feed(b"\x1b[12;20H");
    assert_eq!(rig.cursor(), (19, 11));
    rig.feed(b"\x1b[?1048r");
    assert_eq!(
        rig.cursor(),
        (6, 4),
        "the cursor is back where it was saved"
    );
}

#[test]
fn the_cursor_list_form_is_ignored_while_the_alternate_screen_is_disallowed() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?1046l");
    rig.feed(b"\x1b[5;7H");
    rig.feed(b"\x1b[?1048s");
    assert!(
        !rig.state.handler.has_saved_cursor(),
        "?1046l stops XTSAVE from saving the cursor"
    );
    rig.feed(b"\x1b[12;20H");
    rig.feed(b"\x1b[?1048r");
    assert_eq!(rig.cursor(), (19, 11), "XTRESTORE does not move the cursor");
}

#[test]
fn the_cursor_modes_are_ignored_while_the_alternate_screen_is_disallowed() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?1046l");
    rig.feed(b"\x1b[5;7H\x1b[?1048h");
    rig.feed(b"\x1b[12;20H");
    rig.feed(b"\x1b[?1048l");
    assert_eq!(
        rig.cursor(),
        (19, 11),
        "?1048 does nothing while ?1046 is reset"
    );
}

#[test]
fn the_cursor_modes_work_again_when_the_alternate_screen_is_allowed() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?1046l\x1b[?1046h");
    rig.feed(b"\x1b[5;7H\x1b[?1048h");
    rig.feed(b"\x1b[12;20H");
    rig.feed(b"\x1b[?1048l");
    assert_eq!(rig.cursor(), (6, 4));
}

#[test]
fn the_cursor_is_not_in_the_bare_form() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[5;7H");
    rig.feed(SAVE);
    assert!(!rig.state.handler.has_saved_cursor());
    rig.feed(b"\x1b[12;20H");
    rig.feed(RESTORE);
    assert_eq!(rig.cursor(), (19, 11));
}

// ── ?2048 ──────────────────────────────────────────────────────────────────

#[test]
fn restoring_in_band_resize_on_sends_the_size_report() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?2048h");
    assert_eq!(rig.drain(), b"\x1b[48;24;100;384;800t");
    rig.feed(b"\x1b[?2048s");
    rig.feed(b"\x1b[?2048l");
    rig.drain();

    rig.feed(b"\x1b[?2048r");
    assert_eq!(
        rig.drain(),
        b"\x1b[48;24;100;384;800t",
        "restoring the mode on reports the size as setting it does"
    );
    assert_eq!(rig.status("?2048"), 1);
}

#[test]
fn restoring_in_band_resize_off_sends_nothing() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?2048s\x1b[?2048h");
    rig.drain();
    rig.feed(b"\x1b[?2048r");
    assert_eq!(rig.drain(), b"");
    assert_eq!(rig.status("?2048"), 2);
}

// ── Resets and screens ─────────────────────────────────────────────────────

#[test]
fn ris_returns_the_bare_set_to_its_defaults() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?2004h\x1b[?1004h\x1b[?25l");
    rig.feed(SAVE);
    rig.feed(b"\x1bc");
    rig.feed(b"\x1b[?2004h\x1b[?1004h\x1b[?25l");
    rig.feed(RESTORE);
    assert_eq!(
        rig.status("?2004"),
        2,
        "the saved value did not survive RIS"
    );
    assert_eq!(rig.status("?1004"), 2);
    assert_eq!(
        rig.status("?25"),
        1,
        "back at the default, not the saved one"
    );
}

#[test]
fn decstr_returns_the_bare_set_to_its_defaults() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?1h\x1b[?2004h\x1b[?7l");
    rig.feed(SAVE);
    rig.feed(b"\x1b[!p");
    rig.feed(b"\x1b[?1h\x1b[?2004h\x1b[?7l");
    rig.feed(RESTORE);
    assert_eq!(
        rig.status("?1"),
        2,
        "the saved value did not survive DECSTR"
    );
    assert_eq!(rig.status("?2004"), 2);
    assert_eq!(rig.status("?7"), 1);
}

#[test]
fn a_list_save_of_a_bare_set_mode_is_cleared_by_ris_and_decstr() {
    for reset in [&b"\x1bc"[..], b"\x1b[!p"] {
        let mut rig = Rig::new();
        rig.feed(b"\x1b[?2004h\x1b[?2004s");
        rig.feed(reset);
        rig.feed(b"\x1b[?2004h\x1b[?2004r");
        assert_eq!(rig.status("?2004"), 2, "one saved set, as in kitty");
    }
}

#[test]
fn a_save_outside_the_bare_set_survives_ris_and_decstr() {
    for reset in [&b"\x1bc"[..], b"\x1b[!p"] {
        let mut rig = Rig::new();
        rig.feed(b"\x1b[?45h\x1b[?45s");
        rig.feed(reset);
        rig.feed(b"\x1b[?45l");
        rig.feed(b"\x1b[?45r");
        assert_eq!(rig.status("?45"), 1, "xterm keeps it across a reset");
    }
}

#[test]
fn the_slot_is_global_across_a_screen_switch() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?2004h\x1b[?7h");
    rig.feed(SAVE);
    rig.feed(b"\x1b[?1049h"); // alternate screen
    rig.feed(b"\x1b[?2004l\x1b[?7l");
    rig.feed(RESTORE);
    assert_eq!(rig.status("?2004"), 1, "saved on the primary screen");
    assert_eq!(rig.status("?7"), 1);
    rig.feed(b"\x1b[?1049l");
    assert_eq!(rig.status("?2004"), 1);
}

#[test]
fn a_save_made_on_the_alternate_screen_restores_on_the_primary() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?1049h\x1b[?2004h");
    rig.feed(SAVE);
    rig.feed(b"\x1b[?1049l\x1b[?2004l");
    rig.feed(RESTORE);
    assert_eq!(rig.status("?2004"), 1);
}

#[test]
fn the_alternate_screen_slot_switches_screens_when_restored() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?47h");
    assert!(rig.state.handler.is_alternate_screen());
    rig.feed(b"\x1b[?1049s"); // saves "alternate" in the shared screen slot
    rig.feed(b"\x1b[?47l");
    assert!(!rig.state.handler.is_alternate_screen());
    rig.feed(b"\x1b[?47r");
    assert!(
        rig.state.handler.is_alternate_screen(),
        "restoring the screen slot switches screens"
    );
    rig.feed(b"\x1b[?1047r");
    assert!(rig.state.handler.is_alternate_screen());
}

#[test]
fn unknown_and_ignored_codes_in_a_list_change_nothing() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?2004h");
    rig.feed(b"\x1b[?2;8;4;9999;2026s");
    rig.feed(b"\x1b[?2004l");
    rig.feed(b"\x1b[?2;8;4;9999;2026r");
    assert_eq!(rig.status("?2004"), 2);
}

// ── tmux passthrough ───────────────────────────────────────────────────────

/// Wrap `inner` in one `ESC P tmux; ... ESC \` envelope, doubling every ESC in
/// it as tmux does.
fn tmux_wrap(inner: &[u8]) -> Vec<u8> {
    let mut wrapped = b"\x1bPtmux;".to_vec();
    for &byte in inner {
        wrapped.push(byte);
        if byte == 0x1b {
            wrapped.push(0x1b);
        }
    }
    wrapped.extend_from_slice(b"\x1b\\");
    wrapped
}

#[test]
fn xtsave_and_xtrestore_work_through_tmux_passthrough() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?25h\x1b[?2004h");
    rig.feed(&tmux_wrap(b"\x1b[?25;2004s"));
    rig.feed(b"\x1b[?25l\x1b[?2004l");
    assert_eq!(rig.status("?25"), 2);
    assert_eq!(rig.status("?2004"), 2);
    rig.feed(&tmux_wrap(b"\x1b[?25;2004r"));
    assert_eq!(rig.status("?25"), 1, "restored through passthrough");
    assert_eq!(rig.status("?2004"), 1, "restored through passthrough");
}

#[test]
fn the_bare_forms_work_through_tmux_passthrough() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?2004h");
    rig.feed(&tmux_wrap(SAVE));
    rig.feed(b"\x1b[?2004l");
    rig.feed(&tmux_wrap(RESTORE));
    assert_eq!(rig.status("?2004"), 1);
}

#[test]
fn a_save_made_through_passthrough_is_restored_outside_it() {
    let mut rig = Rig::new();
    rig.feed(b"\x1b[?2004h");
    rig.feed(&tmux_wrap(b"\x1b[?2004s"));
    rig.feed(b"\x1b[?2004l");
    rig.feed(b"\x1b[?2004r");
    assert_eq!(rig.status("?2004"), 1, "one slot, however it was reached");
}
