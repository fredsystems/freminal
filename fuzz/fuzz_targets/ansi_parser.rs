//! Fuzz the ANSI escape-sequence parser in isolation.
//!
//! Drives `FreminalAnsiParser::push` with a single parser instance across
//! several chunks, so state carried between calls (a half-received CSI/OSC/DCS/
//! APC sequence, a split UTF-8 sequence) is exercised. The first input byte
//! seeds the chunk lengths and is not itself fed to the parser; see
//! `freminal_fuzz::split_chunks`.
//!
//! Every returned `TerminalOutput` is formatted with `Display`, which
//! exercises the formatting code reachable from untrusted bytes.
//!
//! Invariant asserted: the bulk string scan (runs of plain OSC body
//! bytes taken in one step) and the byte-at-a-time reference scan give
//! identical outputs for every push and the same state at the end. Outputs are
//! not compared across different chunkings, which the parser makes no promise
//! about. See `freminal_fuzz::ansi_parser`.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&seed, payload)) = data.split_first() else {
        return;
    };

    if let Err(mismatch) = freminal_fuzz::ansi_parser::run(seed, payload) {
        panic!("bulk and per-byte string scans disagree: {mismatch:?}");
    }
});
