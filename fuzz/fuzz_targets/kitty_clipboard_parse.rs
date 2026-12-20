//! Fuzz the kitty clipboard (OSC 5522) packet parser.
//!
//! `parse_kitty_clipboard` takes the text after the OSC number and its `;`:
//! `metadata [ ; payload ]`. The input is handed over as is. Parsing only: no
//! handler, no clipboard, no filesystem.
//!
//! The outcome is `Debug`-formatted to exercise those derives, and the
//! caps are checked on it.
//!
//! Invariants asserted: a packet's `id` is at most 256 bytes of
//! `[a-zA-Z0-9-_+.]`; the payload is a suffix of the input (it is never
//! decoded or grown); decoded `mime`, `name` and `pw` are never longer than the
//! input; `Debug` output never holds more of the input than its lengths (it is
//! bounded by a fixed size, whatever the input).

#![no_main]

use freminal_common::buffer_states::kitty_clipboard::{KittyClipboardParse, MAX_REQUEST_TAG_BYTES};
use freminal_terminal_emulator::ansi_components::osc_kitty_clipboard::parse_kitty_clipboard;
use libfuzzer_sys::fuzz_target;

/// A generous bound on the `Debug` text of any outcome: lengths and names only.
const DEBUG_BOUND: usize = 1024;

fuzz_target!(|data: &[u8]| {
    let parse = parse_kitty_clipboard(data);
    let shown = format!("{parse:?}");
    assert!(shown.len() <= DEBUG_BOUND, "Debug grew with the input");

    let KittyClipboardParse::Packet(packet) = parse else {
        return;
    };
    if let Some(id) = &packet.id {
        let id = id.as_str();
        assert!(!id.is_empty() && id.len() <= MAX_REQUEST_TAG_BYTES);
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+' | b'.')),
            "id holds a character outside the allowed set"
        );
    }
    assert!(data.ends_with(packet.payload.as_slice()));
    for decoded in [&packet.mime, &packet.name, &packet.pw]
        .into_iter()
        .flatten()
    {
        assert!(decoded.len() <= data.len());
    }
});
