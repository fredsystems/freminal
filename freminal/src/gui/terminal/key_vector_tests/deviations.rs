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
    known("P05/f8", "LOCK-STATE", b"\x1b[57404u"),
    // winit reports no lock state, so a lock key's own event cannot carry the bit
    // for the state it sets.
    known("L01/CapsLock/f8", "LOCK-STATE", b"\x1b[57358u"),
];

pub const OPEN: &[OpenQuestion] = &[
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

// winit 0.30 has no key for either of these, so they are never delivered. Their
// vectors carry the bytes the spec defines, which is why they are not accepted
// divergences: an accepted divergence is a vector with no single right answer.
pub const UNREPRESENTABLE: &[UnrepresentableKey] = &[
    // The ISO level-5 shift.
    unrepresentable("M10.Level5/f8", "MISSING-KEYS"),
    // The media reverse key.
    unrepresentable("Y03.Reverse/f1", "MISSING-KEYS"),
    unrepresentable("Y03.Reverse/f8", "MISSING-KEYS"),
];
