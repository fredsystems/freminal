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

use std::io::Cursor;

use freminal_terminal_emulator::terminal_handler::rsync::{
    CopyProgress, DeltaApplier, DeltaGenerator, Progress, SignatureParser,
};
use libfuzzer_sys::fuzz_target;

/// The block size the basis is divided into.
const BLOCK_SIZE: u32 = 16;

/// The length of the fixed basis: five blocks, the last one short.
const BASIS_LEN: usize = 70;

/// The most `feed` calls one piece may take, so a harness bug cannot hang.
const MAX_CALLS: usize = 4096;

/// A fixed, non-repeating basis.
fn basis() -> Vec<u8> {
    (0..BASIS_LEN)
        .map(|i| u8::try_from((i * 7 + 3) % 251).unwrap_or(0))
        .collect()
}

fn apply_delta(stream: &[u8], piece: usize) {
    let Ok(mut applier) = DeltaApplier::new(u64::try_from(BASIS_LEN).unwrap_or(0), BLOCK_SIZE)
    else {
        return;
    };
    let mut source = Cursor::new(basis());
    let mut sink = |_: &[u8]| Ok(());
    for chunk in stream.chunks(piece) {
        let mut rest = chunk;
        for _ in 0..MAX_CALLS {
            let Ok(fed) = applier.feed(rest, &mut source, &mut sink) else {
                return;
            };
            rest = rest.get(fed.consumed..).unwrap_or_default();
            if rest.is_empty() && fed.copy == CopyProgress::Idle {
                break;
            }
        }
    }
    let _ = applier.finish();
}

fn parse_signature(stream: &[u8], piece: usize) {
    let mut parser = SignatureParser::new();
    for chunk in stream.chunks(piece) {
        if parser.feed(chunk).is_err() {
            return;
        }
    }
    let Ok(signature) = parser.finish() else {
        return;
    };
    let block_size = signature.block_size();
    let Ok(mut generator) = DeltaGenerator::new(signature, Cursor::new(basis())) else {
        return;
    };
    let mut delta = Vec::new();
    for _ in 0..MAX_CALLS {
        match generator.fill(&mut delta, 256) {
            Ok(Progress::More) => {}
            Ok(Progress::Done) => break,
            Err(_) => return,
        }
    }
    assert_eq!(
        delta.last().map(|_| ()),
        Some(()),
        "a finished delta is empty"
    );
    let Ok(mut applier) = DeltaApplier::new(u64::try_from(BASIS_LEN).unwrap_or(0), block_size)
    else {
        return;
    };
    let mut source = Cursor::new(basis());
    let mut sink = |_: &[u8]| Ok(());
    for chunk in delta.chunks(piece) {
        let mut rest = chunk;
        for _ in 0..MAX_CALLS {
            let Ok(fed) = applier.feed(rest, &mut source, &mut sink) else {
                return;
            };
            rest = rest.get(fed.consumed..).unwrap_or_default();
            if rest.is_empty() && fed.copy == CopyProgress::Idle {
                break;
            }
        }
    }
    let _ = applier.finish();
}

fuzz_target!(|data: &[u8]| {
    let Some((&selector, stream)) = data.split_first() else {
        return;
    };
    let piece = usize::from(selector >> 1) % 33 + 1;
    if selector & 1 == 0 {
        apply_delta(stream, piece);
    } else {
        parse_signature(stream, piece);
    }
});
