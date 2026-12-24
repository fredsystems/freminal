//! Fuzz the packed cell attribute word against a per-field model.
//!
//! Each input byte selects one SGR step (a code, or `CSI 4 : n m`); the steps
//! run through the real handler. After every step each field of the stored
//! format (weight, blink, underline style, italic, faint, strikethrough,
//! overline, framing, the three ideogram parts, superscript, subscript, reverse
//! video) must equal an independent model in which only the code's own fields
//! change, and then the packed word as a whole must equal the word the model
//! builds. One character is written per step on a three-row screen, so cells
//! with changing attributes scroll into scrollback; at the end the surviving
//! cells must hold the attributes written, idle compaction and compression
//! must change none, and every row must survive the scrollback byte encoding.
//! Every few steps `DECRQSS m` is asked too, and replaying the answer on a
//! second handler must give the same attributes and colours.
//!
//! The model and the oracle live in `freminal_fuzz::sgr_attributes` and
//! `freminal_terminal_emulator::test_support::sgr_model`. The target touches no
//! files. A failure prints the oracle failure.

#![no_main]

use freminal_fuzz::sgr_attributes::run;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    assert_eq!(run(data), Ok(()));
});
