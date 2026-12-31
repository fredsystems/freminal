//! The `rsync_delta` target's two halves: delta application and signature
//! parsing, run on one input.

use std::io::Cursor;

use freminal_terminal_emulator::terminal_handler::rsync::{
    CopyProgress, DeltaApplier, DeltaGenerator, Progress, RsyncError, SignatureParser,
};

/// Where an input was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The input holds no selector byte.
    Empty,
    /// The delta stream was refused as it was fed.
    Delta(RsyncError),
    /// The delta stream was fed and is not complete.
    DeltaEnd(RsyncError),
    /// The signature was refused as it was fed.
    Signature(RsyncError),
    /// The signature was fed and is not complete.
    SignatureEnd(RsyncError),
    /// The stream was accepted and a later step on the fixed material failed.
    Setup,
}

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

fn apply_delta(stream: &[u8], piece: usize) -> Result<(), Refusal> {
    let Ok(mut applier) = DeltaApplier::new(u64::try_from(BASIS_LEN).unwrap_or(0), BLOCK_SIZE)
    else {
        return Err(Refusal::Setup);
    };
    let mut source = Cursor::new(basis());
    let mut sink = |_: &[u8]| Ok(());
    for chunk in stream.chunks(piece) {
        let mut rest = chunk;
        for _ in 0..MAX_CALLS {
            let fed = applier
                .feed(rest, &mut source, &mut sink)
                .map_err(Refusal::Delta)?;
            rest = rest.get(fed.consumed..).unwrap_or_default();
            if rest.is_empty() && fed.copy == CopyProgress::Idle {
                break;
            }
        }
    }
    applier.finish().map(drop).map_err(Refusal::DeltaEnd)
}

fn parse_signature(stream: &[u8], piece: usize) -> Result<(), Refusal> {
    let mut parser = SignatureParser::new();
    for chunk in stream.chunks(piece) {
        parser.feed(chunk).map_err(Refusal::Signature)?;
    }
    let signature = parser.finish().map_err(Refusal::SignatureEnd)?;
    let block_size = signature.block_size();
    let Ok(mut generator) = DeltaGenerator::new(signature, Cursor::new(basis())) else {
        return Err(Refusal::Setup);
    };
    let mut delta = Vec::new();
    for _ in 0..MAX_CALLS {
        match generator.fill(&mut delta, 256) {
            Ok(Progress::More) => {}
            Ok(Progress::Done) => break,
            Err(_) => return Err(Refusal::Setup),
        }
    }
    assert_eq!(
        delta.last().map(|_| ()),
        Some(()),
        "a finished delta is empty"
    );
    let Ok(mut applier) = DeltaApplier::new(u64::try_from(BASIS_LEN).unwrap_or(0), block_size)
    else {
        return Err(Refusal::Setup);
    };
    let mut source = Cursor::new(basis());
    let mut sink = |_: &[u8]| Ok(());
    for chunk in delta.chunks(piece) {
        let mut rest = chunk;
        for _ in 0..MAX_CALLS {
            let Ok(fed) = applier.feed(rest, &mut source, &mut sink) else {
                return Err(Refusal::Setup);
            };
            rest = rest.get(fed.consumed..).unwrap_or_default();
            if rest.is_empty() && fed.copy == CopyProgress::Idle {
                break;
            }
        }
    }
    applier.finish().map(drop).map_err(|_| Refusal::Setup)
}

/// Run one input: the selector byte picks the half and the piece size.
///
/// # Errors
/// Where the stream was refused.
pub fn run(data: &[u8]) -> Result<(), Refusal> {
    let Some((&selector, stream)) = data.split_first() else {
        return Err(Refusal::Empty);
    };
    let piece = usize::from(selector >> 1) % 33 + 1;
    if selector & 1 == 0 {
        apply_delta(stream, piece)
    } else {
        parse_signature(stream, piece)
    }
}

#[cfg(test)]
mod tests {
    use freminal_terminal_emulator::terminal_handler::rsync::RsyncError;

    use super::{Refusal, run};

    /// What a seed comes to.
    type Outcome = Result<(), Refusal>;

    const BAD_OP: Outcome = Err(Refusal::Delta(RsyncError::BadOp));
    const OUT_OF_RANGE: Outcome = Err(Refusal::Delta(RsyncError::BlockOutOfRange));
    const CUT_SHORT: Outcome = Err(Refusal::DeltaEnd(RsyncError::Truncated));
    const BAD_HEADER: Outcome = Err(Refusal::Signature(RsyncError::BadHeader));
    const SIGNATURE_CUT_SHORT: Outcome = Err(Refusal::SignatureEnd(RsyncError::Truncated));

    const MISMATCH: Outcome = Err(Refusal::Delta(RsyncError::HashMismatch));
    const NO_HASH: Outcome = Err(Refusal::DeltaEnd(RsyncError::MissingHash));
    const BAD_ENTRY: Outcome = Err(Refusal::Signature(RsyncError::BadEntry));

    /// Every seed and what it comes to. A delta that comes to `Ok` closed with
    /// the digest of what it wrote.
    const SEEDS: &[(&str, Outcome)] = &[
        ("block_range", Ok(())),
        ("delta_block_out_of_range", OUT_OF_RANGE),
        ("delta_copy_only_blocks", Ok(())),
        ("delta_copy_only_range", Ok(())),
        ("delta_copy_range_past_end", OUT_OF_RANGE),
        ("delta_data_after_hash", BAD_OP),
        ("delta_hash_bad_length", BAD_OP),
        ("delta_hash_empty_output", Ok(())),
        ("delta_hash_wrong_digest", MISMATCH),
        ("delta_literal_only", Ok(())),
        ("delta_mixed_bytewise", Ok(())),
        ("delta_no_closing_hash", NO_HASH),
        ("delta_truncated_header", CUT_SHORT),
        ("delta_truncated_op", CUT_SHORT),
        ("delta_unknown_op", BAD_OP),
        ("huge_data", CUT_SHORT),
        ("signature_bad_checksum_type", BAD_HEADER),
        ("signature_bad_hash_types", BAD_HEADER),
        ("signature_bad_index", BAD_ENTRY),
        ("signature_bad_version", BAD_HEADER),
        ("signature_block_size_16", Ok(())),
        ("signature_block_size_max", Ok(())),
        ("signature_block_size_one", Ok(())),
        ("signature_block_size_over_max", BAD_HEADER),
        ("signature_block_size_zero", BAD_HEADER),
        ("signature_bytewise", Ok(())),
        ("signature_duplicate_weak", Ok(())),
        ("signature_truncated_entry", SIGNATURE_CUT_SHORT),
        ("signature_truncated_header", SIGNATURE_CUT_SHORT),
        ("signature_zero_blocks", Ok(())),
        ("valid_delta", Ok(())),
        ("valid_delta_bytewise", Ok(())),
        ("valid_signature", Ok(())),
    ];

    #[test]
    fn every_seed_comes_to_what_it_is_there_for() {
        let actual: Vec<(String, Outcome)> = crate::corpus_files::seeds("rsync_delta")
            .into_iter()
            .map(|(name, bytes)| (name, run(&bytes)))
            .collect();
        let names: Vec<&str> = actual.iter().map(|(name, _)| name.as_str()).collect();
        let listed: Vec<&str> = SEEDS.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, listed, "the seed directory and the table agree");
        for ((name, outcome), (_, wanted)) in actual.iter().zip(SEEDS) {
            assert_eq!(outcome, wanted, "{name}");
        }
    }
}
