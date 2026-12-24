//! Fuzz the FREC recording parser (versions 2 and 3).
//!
//! Feeds arbitrary bytes to `parse_recording_from_bytes_with_limits`, which
//! decodes the header, `MessagePack` metadata, the event stream (raw records in
//! version 2, zlib-compressed blocks in version 3), the seek index and the
//! footer from an in-memory slice. Recordings are user-supplied files, so the
//! parser must reject malformed input with a `ParseError` rather than panic.
//!
//! The parse runs under a 16 MiB decompression budget, which keeps an input
//! that declares huge blocks cheap. Invariant asserted: when that parse
//! succeeds, the parse under the default (1 GiB) budget succeeds with an
//! identical result, since a limit may only reject and never alter. Otherwise
//! none beyond "does not panic, hang or run out of memory". The structured
//! `frec_blocks` target reaches the record parser inside compressed blocks.

#![no_main]

use freminal_fuzz::frec_blocks::limits_agree;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    assert_eq!(limits_agree(data), Ok(()));
});
