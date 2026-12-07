// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Where the GUI's key path differs from the golden vectors, and what it sends
//! instead.
//!
//! Every key vector not named here must match its expected bytes when it is run
//! through the real key path. A vector named here is pinned to what the GUI
//! produces, so a change that moves it, even to another wrong answer, is seen. The
//! lists shrink as the GUI is fixed: a fix removes its entries, and the ratchet
//! fails until it does. The key encoder keeps lists of its own, in the emulator
//! crate's tests.

use freminal_terminal_emulator::test_support::kitty_key_vectors::ratchet::{
    AcceptedDivergence, KnownDeviation, OpenQuestion, UnrepresentableKey, known, open,
    unrepresentable,
};

pub const KNOWN_DEVIATIONS: &[KnownDeviation] = &[
    // The Caps Lock modifier bit is not reported; Caps Lock no longer acts as Shift.
    known("A46/f8", "LOCK-STATE", b"\x1b[97u"),
    known("A47/f8|16", "LOCK-STATE", b"\x1b[97;;65u"),
    known("A48/f8", "LOCK-STATE", b"\x1b[97;2u"),
    known("A49/f1", "LOCK-STATE", b"\x1b[97;5u"),
    known("P03/f1", "B11", b"\x1b[57404u"),
    known("P05/f8", "LOCK-STATE", b"\x1b[57404u"),
    known("P02/f0/kp", "B11", b"\x1bOu"),
    known("P17.C+KP5/f0/kp", "KEYPAD-MODIFIER", b"\x1bOu"),
    known("P17.S+KPEnter/f0/kp", "KEYPAD-MODIFIER", b"\x1bOM"),
    known("P18/f0", "B11", b"\x1bOu"),
    known("P18.Multiply/f0", "KEYPAD-MODIFIER", b"\x1bOj"),
    known("P04/f0", "B11", b"5"),
    known("P10/ansi/f0", "B11", b"8"),
    known("P10/dk/f0", "B11", b"8"),
    known("P11/f1", "B11", b"\x1b[57407u"),
    known("P11/f8", "B11", b"\x1b[57407u"),
    known("P12.Home/f1", "B11", b"\x1b[57406u"),
    known("P12.End/f1", "B11", b"\x1b[57400u"),
    known("P12.PageUp/f1", "B11", b"\x1b[57408u"),
    known("P12.PageDown/f1", "B11", b"\x1b[57402u"),
    known("P12.Insert/f1", "B11", b"\x1b[57399u"),
    known("P12.Delete/f1", "B11", b"\x1b[57409u"),
    known("P13/f0", "B11", b"."),
    known("P15.Decimal/f0", "B11", b"\x1bOn"),
    known("P16.Add.text/f1", "B11", b"\x1b[57413u"),
    known("P16.Subtract.text/f1", "B11", b"\x1b[57412u"),
    known("P16.Multiply.text/f1", "B11", b"\x1b[57411u"),
    known("P16.Divide.text/f1", "B11", b"\x1b[57410u"),
    known("P16.Decimal.text/f1", "B11", b"\x1b[57409u"),
    known("P16.Equal.text/f1", "B11", b"\x1b[57415u"),
    known("P16.Separator.text/f1", "B11", b"\x1b[57416u"),
    known("Y06.Menu/f0", "N4", b""),
    known("Y06.S+Menu/f0", "N4", b""),
    known("Y02.PlayPause/f0", "LEGACY-CSI-U", b""),
    known("Y02.Stop/f0", "LEGACY-CSI-U", b""),
    known("Y02.TrackNext/f0", "LEGACY-CSI-U", b""),
    known("Y02.TrackPrevious/f0", "LEGACY-CSI-U", b""),
    known("Y02.VolumeUp/f0", "LEGACY-CSI-U", b""),
    known("Y02.VolumeDown/f0", "LEGACY-CSI-U", b""),
    known("Y02.Mute/f0", "LEGACY-CSI-U", b""),
    // winit and egui report no Hyper or Meta modifier, so the key is sent as if the
    // modifier were not held.
    known("A42/H/f1", "MISSING-KEYS", b"a"),
    known("A42/M/f1", "MISSING-KEYS", b"a"),
    // egui has no key for Hyper or Meta: the windowing layer records the event but
    // egui-winit emits nothing, so the GUI never sees a key event.
    known("M09.LHyper/f8", "MISSING-KEYS", b""),
    known("M09.LMeta/f8", "MISSING-KEYS", b""),
    known("M09.RHyper/f8", "MISSING-KEYS", b""),
    known("M09.RMeta/f8", "MISSING-KEYS", b""),
    // AltGraph arrives as egui `Key::AltRight`, so the right-Alt code is sent.
    // No egui key and no blocked-key physical code: nothing is sent.
    known("Y03.Play/f1", "MISSING-KEYS", b""),
    known("Y03.Play/f8", "MISSING-KEYS", b""),
    known("Y03.Pause/f1", "MISSING-KEYS", b""),
    known("Y03.Pause/f8", "MISSING-KEYS", b""),
    known("Y03.FastForward/f1", "MISSING-KEYS", b""),
    known("Y03.FastForward/f8", "MISSING-KEYS", b""),
    known("Y03.Rewind/f1", "MISSING-KEYS", b""),
    known("Y03.Rewind/f8", "MISSING-KEYS", b""),
    known("Y03.Record/f1", "MISSING-KEYS", b""),
    known("Y03.Record/f8", "MISSING-KEYS", b""),
];

pub const OPEN: &[OpenQuestion] = &[
    open(
        "L01/CapsLock/f8",
        "Q12",
        "`CSI 57358;65 u` (the lock bit set) or `CSI 57358 u`",
        b"\x1b[57358u",
    ),
    open(
        "C01.v/f0",
        "Q15",
        "the paste shortcut consumes Ctrl+V (today) or the key reaches the application as Ctrl+V under the active encoding",
        b"",
    ),
    open(
        "C01.v/f1",
        "Q15",
        "the paste shortcut consumes Ctrl+V (today) or the key reaches the application as Ctrl+V under the active encoding",
        b"",
    ),
    open(
        "C01.v/f8",
        "Q15",
        "the paste shortcut consumes Ctrl+V (today) or the key reaches the application as Ctrl+V under the active encoding",
        b"",
    ),
];

pub const ACCEPTED_DIVERGENCES: &[AcceptedDivergence] = &[];

pub const UNREPRESENTABLE: &[UnrepresentableKey] = &[
    unrepresentable("M10.Level5/f8", "MISSING-KEYS"),
    unrepresentable("Y03.Reverse/f1", "MISSING-KEYS"),
    unrepresentable("Y03.Reverse/f8", "MISSING-KEYS"),
];
