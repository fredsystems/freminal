//! Fuzz the FREC v3 reader through a file built around the fuzz input.
//!
//! The input is decoded (`freminal_fuzz::frec_blocks`) into a complete version 3
//! recording: a header with a valid metadata blob, a sequence of zlib blocks
//! whose contents are either a script that becomes valid event records or raw
//! bytes, a seek index, and a footer. Byte-level input rarely forms a valid zlib
//! stream, so `frec_parse` seldom reaches the record parser inside a block; this
//! target reaches it on most executions, and also breaks the block framing on
//! purpose (declared length off by one, a byte after the stream, a truncated
//! stream, a flags field that is not 1).
//!
//! The file is parsed with a 16 MiB decompression budget. Invariants asserted:
//! a file with no broken framing yields exactly the records the input wrote
//! (or fails when a block is not whole records), with the footer totals and
//! seek index written; a file with broken framing never parses. The target
//! touches no files.

#![no_main]

use freminal_fuzz::frec_blocks::run;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    assert_eq!(run(data), Ok(()));
});
