//! Which cap each committed OSC 52 `string_caps` seed reaches.
//!
//! The `string_caps` target expands a short spec into a long OSC 52 string.
//! A seed named for a cap is only worth having if its expansion lands on that
//! cap and not on a neighbouring rule (a base64 error, the sequence cap), so
//! these tests rebuild the exact bytes the target feeds, run them through the
//! emulator with the log captured, and assert the outcome.
//!
//! The bytes come from `crate::string_caps::Spec`, the same decoding the
//! target runs, so the seeds cannot drift from what they are tested for.

use crate::string_caps::Spec;
use freminal_common::buffer_states::window_manipulation::WindowManipulation;
use freminal_terminal_emulator::ansi_components::osc_clipboard::MAX_OSC52_WRITE_BYTES;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::log_capture::capture;

/// The message the decoded-size cap logs when it drops a write.
const DECODED_CAP_LOG: &str = "decoded bytes exceeds";

/// The message a base64 decode failure logs.
const BASE64_ERROR_LOG: &str = "invalid base64";

/// What a seed's sequence did.
struct Outcome {
    /// The length of the clipboard write that reached the window commands.
    written: Option<usize>,
    /// Every captured log message.
    logs: Vec<String>,
}

impl Outcome {
    fn logged(&self, needle: &str) -> bool {
        self.logs.iter().any(|line| line.contains(needle))
    }
}

/// Feed the seed the way `string_caps` does and report what happened.
fn run_seed(seed: &[u8]) -> Outcome {
    let spec = Spec::decode(seed).expect("the seed is long enough");
    assert_eq!(
        spec.kind.open, b"\x1b]52;c;",
        "the seed is not an OSC 52 seed"
    );
    let piece = spec.piece();
    let mut bytes = spec.kind.open.to_vec();
    for take in spec.takes() {
        bytes.extend_from_slice(&piece[..take]);
    }
    bytes.extend_from_slice(spec.terminator_bytes());

    let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
    assert!(emulator.set_win_size(80, 24, 8, 16).is_ok());
    let logs = capture(|| emulator.handle_incoming_data(&bytes));
    write_rx.try_iter().for_each(drop);
    let written = emulator
        .internal
        .window_commands
        .iter()
        .find_map(|command| match command {
            WindowManipulation::SetClipboard(_, payload) => Some(payload.len()),
            _ => None,
        });
    Outcome {
        written,
        logs: logs.into_iter().map(|(_, message)| message).collect(),
    }
}

#[test]
fn decoded_just_over_the_write_cap_is_dropped_by_the_decoded_size_cap() {
    let outcome = run_seed(include_bytes!(
        "../seeds/string_caps/osc52_decoded_just_over_write_cap"
    ));
    assert_eq!(outcome.written, None);
    assert!(outcome.logged(DECODED_CAP_LOG), "{:?}", outcome.logs);
    assert!(!outcome.logged(BASE64_ERROR_LOG), "{:?}", outcome.logs);
}

#[test]
fn decoded_just_under_the_write_cap_is_accepted() {
    let outcome = run_seed(include_bytes!(
        "../seeds/string_caps/osc52_decoded_just_under_write_cap"
    ));
    let written = outcome.written.expect("the write is accepted");
    assert!(written <= MAX_OSC52_WRITE_BYTES, "{written} bytes");
    assert!(written > MAX_OSC52_WRITE_BYTES - 1024, "{written} bytes");
    assert!(!outcome.logged(DECODED_CAP_LOG), "{:?}", outcome.logs);
    assert!(!outcome.logged(BASE64_ERROR_LOG), "{:?}", outcome.logs);
}

#[test]
fn the_older_osc52_seeds_reach_the_rules_their_payloads_imply() {
    // A payload that is one character past a multiple of four is not base64.
    let at_cap = run_seed(include_bytes!("../seeds/string_caps/osc52_at_cap"));
    assert_eq!(at_cap.written, None);
    assert!(at_cap.logged(BASE64_ERROR_LOG), "{:?}", at_cap.logs);

    let within = run_seed(include_bytes!(
        "../seeds/string_caps/osc52_base64_within_cap"
    ));
    assert!(within.written.is_some());

    // Past the sequence cap the parser drops the string before any handler
    // sees it, so neither the decode nor the decoded-size rule logs.
    let over = run_seed(include_bytes!("../seeds/string_caps/osc52_over_cap"));
    assert_eq!(over.written, None);
    assert!(!over.logged(BASE64_ERROR_LOG) && !over.logged(DECODED_CAP_LOG));
}
