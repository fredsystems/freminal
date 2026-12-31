//! Fuzz the kitty file-transfer rsync core: delta application and signature
//! parsing, both fed untrusted bytes.
//!
//! Byte 0 picks the half and the piece size (its low bit is the half, the rest
//! sets how many bytes each call is fed), and the remaining bytes are the
//! stream.
//!
//! - **Delta.** The stream is applied, piece by piece, to a small fixed basis.
//!   Block indices and ranges are bounded by that basis, so the output is
//!   bounded by the number of operations times the basis size.
//! - **Signature.** The stream is parsed. A signature that parses is used to
//!   generate a delta for a fixed source, and that delta is applied to the
//!   basis.
//!
//! Invariants asserted: none beyond "does not panic, hang or run out of
//! memory"; the caps and the range checks are what keep it that way.
//!
//! The target touches no files: the basis and the source are in memory.

#![no_main]

use freminal_fuzz::rsync_delta::run;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // A refused stream is the expected answer to most inputs.
    let _ = run(data);
});
