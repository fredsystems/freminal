// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The model behind the `frec_blocks` fuzz target, and the oracle of
//! `frec_parse`.
//!
//! Random bytes almost never form a valid zlib stream that inflates to whole
//! event records, so `frec_parse` rarely gets past the block framing of a
//! version 3 recording. This module decodes the fuzz input into a complete
//! version 3 file built here (header, blocks, seek index, footer) so most
//! executions reach the record parser inside a block.
//!
//! # Input layout
//!
//! ```text
//! b0   low nibble: seek index mode (0 none; 1 one entry per block, as the
//!      writer writes them; 3 the same with the first entry's timestamp one
//!      off; else b4 arbitrary entries); high nibble 0xF: the header's flags
//!      field is not 1
//! b1   total duration in seconds       (footer)
//! b2   total events (footer); 255 writes the number of events the blocks hold
//! b3   dropped events                  (footer)
//! b4   seek index entry count          (arbitrary-entry modes)
//! then blocks, at most [`MAX_BLOCKS`], each:
//!   ctl     low nibble: framing perturbation (see [`Perturbation`]);
//!           bit 7: the segment is the block's raw bytes, otherwise it is a
//!           script of two-byte steps, each becoming one valid record
//!   level   zlib compression level, `level % 10`
//!   len     u16 little endian: segment length (clipped to what is left)
//!   segment `len` bytes
//! ```
//!
//! # Oracles
//!
//! - **No perturbation anywhere**: walking each block's raw bytes by their
//!   13-byte record headers must either end exactly on a record boundary
//!   (and then a successful parse yields exactly those records' timestamps,
//!   in order) or not (and then the parse must fail). Whatever the parse
//!   returns, the footer totals and the seek index must be the ones written.
//! - **Inconsistent footer or seek index**: a total that is not the number of
//!   events, a seek index that is not one entry per block (each at the block's
//!   header offset, with its first event's timestamp), or a block with no
//!   events: the parse must fail.
//! - **Everything valid**: no perturbation, every block a script (so every
//!   record is valid), and a consistent footer and seek index: the parse must
//!   succeed.
//! - **Any perturbation** (a declared raw length off by one, a byte after the
//!   zlib stream, a truncated stream, a flags field that is not 1): the parse
//!   must fail.
//! - **A limit only rejects**: when a parse under a small budget succeeds,
//!   the parse under the default budget must succeed with the identical
//!   result ([`limits_agree`]).

use flate2::Compression;
use flate2::write::ZlibEncoder;
use freminal_terminal_emulator::recording::{
    FrecVersion, MAX_BLOCK_RAW_LEN, ParseError, ParseLimits, ParsedRecording, SeekIndexEntry,
    parse_recording_from_bytes, parse_recording_from_bytes_with_limits,
};
use std::io::Write;

/// The decompressed-size budget the fuzz targets parse with.
pub const BUDGET: usize = 16 * 1024 * 1024;

/// Most blocks one input builds; each costs a zlib encoder.
pub const MAX_BLOCKS: usize = 32;

/// The footer-total byte that asks for the true number of events.
const TRUE_COUNT: u8 = 255;

/// The size of an event record header: timestamp, type byte, payload length.
const RECORD_HEADER: usize = 13;

/// A valid metadata blob: `MessagePack` for a `RecordingMetadata` as an array
/// of its five fields: version `"0"`, created at 0, term `"x"`, a topology
/// with no windows, scrollback limit 0.
const METADATA: [u8; 9] = [0x95, 0xa1, b'0', 0x00, 0xa1, b'x', 0x91, 0x90, 0x00];

/// How a block's framing is broken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Perturbation {
    /// The block is well formed.
    None,
    /// The declared raw length is one too big.
    RawLenPlusOne,
    /// The declared raw length is one too small (one too big for an empty block).
    RawLenMinusOne,
    /// One byte follows the zlib stream inside the stored length.
    TrailingByte,
    /// The last byte of the zlib stream is missing.
    TruncatedStream,
}

impl Perturbation {
    /// The perturbation a control byte selects; only 1 to 4 break a block.
    #[must_use]
    pub const fn from_control(ctl: u8) -> Self {
        match ctl & 0x0f {
            1 => Self::RawLenPlusOne,
            2 => Self::RawLenMinusOne,
            3 => Self::TrailingByte,
            4 => Self::TruncatedStream,
            _ => Self::None,
        }
    }
}

/// A file built from an input, and what the parse of it must give.
#[derive(Debug, Clone)]
pub struct BuiltFile {
    /// The whole file.
    pub bytes: Vec<u8>,
    /// Whether any framing, or the header flags, was broken on purpose.
    pub perturbed: bool,
    /// Whether the footer total, the seek index and the blocks agree: the total is
    /// the number of events, the seek index has one entry per block (at its header,
    /// with its first event's timestamp), and no block is empty.
    pub consistent: bool,
    /// Whether the parse is required to succeed: nothing is perturbed or
    /// inconsistent, and every block is a script, so every record is valid.
    pub must_parse: bool,
    /// Timestamps of every record in every block, or `None` when some block's
    /// raw bytes are not whole records (the parse must fail).
    pub expected_timestamps: Option<Vec<u64>>,
    /// The seek index written.
    pub expected_seek: Vec<SeekIndexEntry>,
    /// The footer's duration.
    pub total_duration_us: u64,
    /// The footer's event count.
    pub total_events: u64,
    /// The footer's dropped-event count.
    pub dropped_events: u64,
}

/// What an oracle found wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Violation {
    /// A broken file parsed.
    PerturbedAccepted,
    /// A file whose footer total, seek index or blocks disagree with each other
    /// parsed.
    InconsistentAccepted,
    /// A file with every part valid was rejected.
    ValidFileRejected,
    /// A block that is not whole records parsed.
    TornRecordsAccepted,
    /// Parsed events differ in number from the records written.
    EventCount {
        /// Records written.
        expected: usize,
        /// Events parsed.
        actual: usize,
    },
    /// Parsed event timestamps differ from the records written.
    Timestamps,
    /// The seek index parsed differs from the one written.
    SeekIndex,
    /// A footer field parsed differs from the one written.
    Footer,
    /// The file is not reported as version 3.
    Version,
    /// A parse under the small budget succeeded and the default one failed.
    LimitOnlyRejects,
    /// The two budgets parsed to different results.
    LimitAltersResult,
}

/// A script step becomes one valid record: `MessagePack` for a variant of
/// `EventPayload` made only of `u32` fields.
fn scripted_record(step: [u8; 2], ordinal: usize) -> Vec<u8> {
    let [a, b] = step;
    let (name, fields): (&str, Vec<u32>) = match a % 3 {
        0 => (
            "PaneResize",
            vec![u32::from(b), u32::from(a), u32::from(a ^ b)],
        ),
        1 => (
            "WindowResize",
            vec![u32::from(b), u32::from(a), u32::from(a) << 8],
        ),
        _ => ("TabClose", vec![u32::from(b), u32::from(a)]),
    };
    let mut payload = vec![0x81, 0xa0 | u8::try_from(name.len()).unwrap_or(0)];
    payload.extend_from_slice(name.as_bytes());
    payload.push(0x90 | u8::try_from(fields.len()).unwrap_or(0));
    for field in fields {
        payload.push(0xce);
        payload.extend_from_slice(&field.to_be_bytes());
    }
    let timestamp =
        (u64::try_from(ordinal).unwrap_or(0) << 16) | (u64::from(a) << 8) | u64::from(b);
    let mut record = Vec::with_capacity(RECORD_HEADER + payload.len());
    record.extend_from_slice(&timestamp.to_le_bytes());
    record.push(0x03);
    record.extend_from_slice(&u32::try_from(payload.len()).unwrap_or(0).to_le_bytes());
    record.extend_from_slice(&payload);
    record
}

/// The timestamps of the records `raw` holds if it is whole records, by their
/// headers alone (the payload is not decoded), else `None`.
#[must_use]
pub fn walk_records(raw: &[u8]) -> Option<Vec<u64>> {
    let mut timestamps = Vec::new();
    let mut rest = raw;
    while !rest.is_empty() {
        let header = rest.get(..RECORD_HEADER)?;
        let timestamp = u64::from_le_bytes(header.get(..8)?.try_into().ok()?);
        let payload_len =
            usize::try_from(u32::from_le_bytes(header.get(9..13)?.try_into().ok()?)).ok()?;
        rest = rest.get(RECORD_HEADER.checked_add(payload_len)?..)?;
        timestamps.push(timestamp);
    }
    Some(timestamps)
}

/// Compress `raw` as one zlib stream at `level % 10`.
fn deflate(raw: &[u8], level: u8) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::new(u32::from(level % 10)));
    if encoder.write_all(raw).is_err() {
        return Vec::new();
    }
    encoder.finish().unwrap_or_default()
}

/// Append one block (`stored_len`, `raw_len`, stream) to `out`, broken as
/// `perturbation` says.
fn push_block(out: &mut Vec<u8>, raw: &[u8], level: u8, perturbation: Perturbation) {
    let mut stream = deflate(raw, level);
    let mut raw_len = u32::try_from(raw.len()).unwrap_or(u32::MAX);
    match perturbation {
        Perturbation::None => {}
        Perturbation::RawLenPlusOne => raw_len = raw_len.wrapping_add(1),
        Perturbation::RawLenMinusOne => {
            raw_len = if raw_len == 0 { 1 } else { raw_len - 1 };
        }
        Perturbation::TrailingByte => stream.push(0),
        Perturbation::TruncatedStream => {
            stream.pop();
        }
    }
    out.extend_from_slice(
        &u32::try_from(stream.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    out.extend_from_slice(&raw_len.to_le_bytes());
    out.extend_from_slice(&stream);
}

/// The seek index the input asks for, and the one a writer would have written:
/// one entry per block, at its header, with the timestamp of its first record
/// (not defined when some block has no first record).
fn seek_index(
    seek_mode: u8,
    seek_count: u8,
    block_offsets: &[usize],
    block_firsts: &[Option<u64>],
) -> (Vec<SeekIndexEntry>, Option<Vec<SeekIndexEntry>>) {
    let entry = |offset: &usize, timestamp_us: u64| SeekIndexEntry {
        timestamp_us,
        file_offset: u64::try_from(*offset).unwrap_or(0),
    };
    let valid: Option<Vec<SeekIndexEntry>> = block_offsets
        .iter()
        .zip(block_firsts)
        .map(|(offset, first)| Some(entry(offset, (*first)?)))
        .collect();
    let per_block = |shift: u64| -> Vec<SeekIndexEntry> {
        block_offsets
            .iter()
            .zip(block_firsts)
            .enumerate()
            .map(|(index, (offset, first))| {
                let moved = if index == 0 { shift } else { 0 };
                entry(offset, first.unwrap_or(0).wrapping_add(moved))
            })
            .collect()
    };
    let written = match seek_mode {
        0 => Vec::new(),
        1 => per_block(0),
        3 => per_block(1),
        _ => (0..u64::from(seek_count))
            .map(|index| SeekIndexEntry {
                timestamp_us: index * 7,
                file_offset: index * 13,
            })
            .collect(),
    };
    (written, valid)
}

/// Build the file an input describes, for a parse under [`BUDGET`].
#[must_use]
pub fn build(data: &[u8]) -> BuiltFile {
    build_for_budget(data, BUDGET)
}

/// Build the file an input describes, for a parse that may inflate at most `budget`
/// bytes in total: a file over it is not promised to parse.
#[must_use]
pub fn build_for_budget(data: &[u8], budget: usize) -> BuiltFile {
    let byte = |index: usize| data.get(index).copied().unwrap_or(0);
    let seek_mode = byte(0) & 0x0f;
    let bad_flags = byte(0) >> 4 == 0x0f;
    let total_duration_us = u64::from(byte(1)) * 1_000_000;
    let declared_total_events = byte(2);
    let dropped_events = u64::from(byte(3));
    let seek_count = byte(4);

    let mut file = Vec::new();
    file.extend_from_slice(b"FREC");
    file.push(0x03);
    file.extend_from_slice(&u32::from(!bad_flags).to_le_bytes());
    file.extend_from_slice(&u32::try_from(METADATA.len()).unwrap_or(0).to_le_bytes());
    file.extend_from_slice(&METADATA);

    let mut perturbed = bad_flags;
    let mut timestamps = Some(Vec::new());
    let mut block_offsets = Vec::new();
    // The first record's timestamp of each block; `None` for a block with no whole
    // records (empty, or not records at all).
    let mut block_firsts: Vec<Option<u64>> = Vec::new();
    let mut every_block_scripted = true;
    let mut total_raw: usize = 0;
    let mut largest_block: usize = 0;
    let mut rest = data.get(5..).unwrap_or(&[]);
    for _ in 0..MAX_BLOCKS {
        let [ctl, level, len_lo, len_hi, tail @ ..] = rest else {
            break;
        };
        let len = usize::from(u16::from_le_bytes([*len_lo, *len_hi])).min(tail.len());
        let (segment, after) = tail.split_at(len);
        rest = after;

        let raw: Vec<u8> = if ctl & 0x80 == 0 {
            segment
                .as_chunks::<2>()
                .0
                .iter()
                .enumerate()
                .flat_map(|(ordinal, pair)| scripted_record(*pair, ordinal))
                .collect()
        } else {
            segment.to_vec()
        };
        let perturbation = Perturbation::from_control(*ctl);
        perturbed |= perturbation != Perturbation::None;
        every_block_scripted &= ctl & 0x80 == 0;
        total_raw = total_raw.saturating_add(raw.len());
        largest_block = largest_block.max(raw.len());
        let walked = walk_records(&raw);
        block_firsts.push(walked.as_ref().and_then(|ts| ts.first().copied()));
        timestamps = timestamps.and_then(|mut all| {
            all.extend(walked?);
            Some(all)
        });
        block_offsets.push(file.len());
        push_block(&mut file, &raw, *level, perturbation);
    }

    let (expected_seek, valid_seek) =
        seek_index(seek_mode, seek_count, &block_offsets, &block_firsts);
    let true_events = timestamps
        .as_ref()
        .map_or(0, |all| u64::try_from(all.len()).unwrap_or(0));
    let total_events = if declared_total_events == TRUE_COUNT {
        true_events
    } else {
        u64::from(declared_total_events)
    };
    let consistent = timestamps.is_some()
        && total_events == true_events
        && valid_seek.as_deref() == Some(expected_seek.as_slice());
    let seek_offset = u64::try_from(file.len()).unwrap_or(0);
    file.extend_from_slice(
        &u64::try_from(expected_seek.len())
            .unwrap_or(0)
            .to_le_bytes(),
    );
    for entry in &expected_seek {
        file.extend_from_slice(&entry.timestamp_us.to_le_bytes());
        file.extend_from_slice(&entry.file_offset.to_le_bytes());
    }
    for field in [seek_offset, total_duration_us, total_events, dropped_events] {
        file.extend_from_slice(&field.to_le_bytes());
    }
    file.extend_from_slice(b"FREC");

    BuiltFile {
        bytes: file,
        perturbed,
        consistent,
        must_parse: !perturbed
            && consistent
            && every_block_scripted
            && total_raw <= budget
            && largest_block <= MAX_BLOCK_RAW_LEN,
        expected_timestamps: timestamps,
        expected_seek,
        total_duration_us,
        total_events,
        dropped_events,
    }
}

/// Check a parse of `built.bytes` against what the input wrote.
///
/// # Errors
/// Returns the first thing the parse got wrong.
pub fn check(
    built: &BuiltFile,
    result: &Result<ParsedRecording, ParseError>,
) -> Result<(), Violation> {
    let Ok(parsed) = result else {
        return if built.must_parse {
            Err(Violation::ValidFileRejected)
        } else {
            Ok(())
        };
    };
    if built.perturbed {
        return Err(Violation::PerturbedAccepted);
    }
    let Some(expected) = &built.expected_timestamps else {
        return Err(Violation::TornRecordsAccepted);
    };
    if !built.consistent {
        return Err(Violation::InconsistentAccepted);
    }
    if parsed.version != FrecVersion::V3 {
        return Err(Violation::Version);
    }
    if parsed.events.len() != expected.len() {
        return Err(Violation::EventCount {
            expected: expected.len(),
            actual: parsed.events.len(),
        });
    }
    if parsed
        .events
        .iter()
        .zip(expected)
        .any(|(event, timestamp)| event.timestamp_us != *timestamp)
    {
        return Err(Violation::Timestamps);
    }
    if parsed.seek_index != built.expected_seek {
        return Err(Violation::SeekIndex);
    }
    if parsed.total_duration_us != built.total_duration_us
        || parsed.total_events != built.total_events
        || parsed.dropped_events != built.dropped_events
    {
        return Err(Violation::Footer);
    }
    Ok(())
}

/// Build the file `data` describes, parse it under [`BUDGET`], and check it.
///
/// # Errors
/// Returns the first oracle failure.
pub fn run(data: &[u8]) -> Result<(), Violation> {
    let built = build(data);
    let result = parse_recording_from_bytes_with_limits(
        &built.bytes,
        ParseLimits {
            max_total_raw_len: BUDGET,
        },
    );
    check(&built, &result)
}

/// Parse `data` under [`BUDGET`] and under the default budget. A limit may
/// only reject: if the small one accepts, the default must accept with the
/// same result.
///
/// # Errors
/// Returns the way the two disagree.
pub fn limits_agree(data: &[u8]) -> Result<(), Violation> {
    let Ok(limited) = parse_recording_from_bytes_with_limits(
        data,
        ParseLimits {
            max_total_raw_len: BUDGET,
        },
    ) else {
        return Ok(());
    };
    let Ok(full) = parse_recording_from_bytes(data) else {
        return Err(Violation::LimitOnlyRejects);
    };
    if results_differ(&limited, &full) {
        return Err(Violation::LimitAltersResult);
    }
    Ok(())
}

/// Whether two parses of one file differ in any field.
fn results_differ(left: &ParsedRecording, right: &ParsedRecording) -> bool {
    left.version != right.version
        || left.metadata != right.metadata
        || left.events != right.events
        || left.seek_index != right.seek_index
        || left.total_duration_us != right.total_duration_us
        || left.total_events != right.total_events
        || left.dropped_events != right.dropped_events
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// Input header: seek mode, duration, events, dropped, seek count.
    fn input(header: [u8; 5], blocks: &[(u8, u8, &[u8])]) -> Vec<u8> {
        let mut out = header.to_vec();
        for (ctl, level, segment) in blocks {
            out.extend_from_slice(&[*ctl, *level]);
            out.extend_from_slice(&u16::try_from(segment.len()).unwrap_or(0).to_le_bytes());
            out.extend_from_slice(segment);
        }
        out
    }

    fn parse(built: &BuiltFile) -> Result<ParsedRecording, ParseError> {
        parse_recording_from_bytes_with_limits(
            &built.bytes,
            ParseLimits {
                max_total_raw_len: BUDGET,
            },
        )
    }

    /// The parse of `built`, which the caller expects to succeed.
    fn parsed(built: &BuiltFile) -> ParsedRecording {
        parse(built).unwrap_or_else(|error| panic!("expected a parse: {error}"))
    }

    /// Two blocks of scripted records: three and one. The footer total is the true
    /// count (byte 2 is 255), and seek mode 1 is the consistent one.
    fn clean_input(seek_mode: u8) -> Vec<u8> {
        input(
            [seek_mode, 2, 255, 1, 4],
            &[(0, 1, &[0, 1, 1, 2, 2, 3]), (0, 9, &[5, 6])],
        )
    }

    fn corpus_dir(kind: &str, target: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(kind)
            .join(target)
    }

    #[test]
    fn a_clean_input_builds_a_file_that_parses_to_its_records() {
        let built = build(&clean_input(1));
        assert!(!built.perturbed);
        let parsed = parsed(&built);
        assert_eq!(parsed.version, FrecVersion::V3);
        assert_eq!(parsed.events.len(), 4);
        assert_eq!(parsed.seek_index.len(), 2);
        assert_eq!(parsed.total_duration_us, 2_000_000);
        assert_eq!(parsed.total_events, 4);
        assert_eq!(parsed.dropped_events, 1);
        assert!(built.consistent && built.must_parse);
        assert_eq!(check(&built, &Ok(parsed)), Ok(()));
        assert_eq!(run(&clean_input(1)), Ok(()));
    }

    #[test]
    fn only_the_writers_seek_index_parses_and_every_other_mode_is_rejected() {
        let built = build(&clean_input(1));
        assert_eq!(parsed(&built).seek_index, built.expected_seek);
        assert_eq!(built.expected_seek.len(), 2);

        for mode in [0, 2, 3, 4] {
            let built = build(&clean_input(mode));
            assert!(!built.consistent, "mode {mode}");
            assert!(!built.must_parse, "mode {mode}");
            assert!(parse(&built).is_err(), "mode {mode}");
            assert_eq!(run(&clean_input(mode)), Ok(()), "mode {mode}");
        }
        assert_eq!(build(&clean_input(0)).expected_seek.len(), 0);
        assert_eq!(build(&clean_input(2)).expected_seek.len(), 4);
        // Mode 3 is the writer's entries with the first timestamp moved.
        let shifted = build(&clean_input(3)).expected_seek;
        let right = build(&clean_input(1)).expected_seek;
        assert_eq!(shifted[0].timestamp_us, right[0].timestamp_us + 1);
        assert_eq!(shifted[1], right[1]);
    }

    #[test]
    fn a_footer_total_that_is_not_the_event_count_is_rejected() {
        // Byte 2 is the declared total; the blocks hold four events.
        for declared in [0u8, 1, 3, 5, 254] {
            let data = input(
                [1, 2, declared, 1, 4],
                &[(0, 1, &[0, 1, 1, 2, 2, 3]), (0, 9, &[5, 6])],
            );
            let built = build(&data);
            assert!(!built.consistent, "declared {declared}");
            assert!(parse(&built).is_err(), "declared {declared}");
            assert_eq!(run(&data), Ok(()));
        }
        let exact = input(
            [1, 2, 4, 1, 4],
            &[(0, 1, &[0, 1, 1, 2, 2, 3]), (0, 9, &[5, 6])],
        );
        assert!(build(&exact).must_parse);
        assert_eq!(parsed(&build(&exact)).total_events, 4);
    }

    #[test]
    fn a_declared_total_of_zero_with_events_is_a_reachable_inconsistency() {
        let data = input([1, 2, 0, 1, 4], &[(0, 1, &[0, 1])]);
        let built = build(&data);
        assert!(!built.consistent);
        assert_eq!(built.total_events, 0);
        assert!(parse(&built).is_err());
        assert_eq!(run(&data), Ok(()));
    }

    #[test]
    fn a_consistent_scripted_file_over_the_budget_is_not_promised_to_parse() {
        let data = clean_input(1);
        let built = build(&data);
        assert!(built.must_parse);
        // The same file against a budget of one byte: still consistent, but the
        // reader may refuse it, so the oracle must not demand a parse.
        let small = build_for_budget(&data, 1);
        assert!(small.consistent);
        assert!(!small.must_parse);
        let refused = parse_recording_from_bytes_with_limits(
            &small.bytes,
            ParseLimits {
                max_total_raw_len: 1,
            },
        );
        assert!(matches!(
            refused,
            Err(ParseError::DecompressBudgetExceeded { .. })
        ));
        assert_eq!(check(&small, &refused), Ok(()));
        // At exactly the total, a parse is required again.
        let total = scripted_total(&data);
        assert!(total > 0);
        assert!(build_for_budget(&data, total).must_parse);
        assert!(!build_for_budget(&data, total - 1).must_parse);
    }

    /// Bytes the blocks of a clean scripted input inflate to.
    fn scripted_total(data: &[u8]) -> usize {
        // Header is five bytes; each block is ctl, level, u16 length, then the script
        // of two-byte steps, each one record.
        let mut rest = &data[5..];
        let mut total = 0;
        while let [_, _, lo, hi, tail @ ..] = rest {
            let len = usize::from(u16::from_le_bytes([*lo, *hi]));
            let (segment, after) = tail.split_at(len);
            total += segment
                .as_chunks::<2>()
                .0
                .iter()
                .enumerate()
                .map(|(i, pair)| scripted_record(*pair, i).len())
                .sum::<usize>();
            rest = after;
        }
        total
    }

    #[test]
    fn a_block_with_no_events_is_inconsistent() {
        let data = input([1, 0, 0, 0, 0], &[(0, 1, &[1, 2]), (0, 1, &[])]);
        let built = build(&data);
        assert!(!built.consistent);
        assert!(!built.must_parse);
        assert!(parse(&built).is_err());
        assert_eq!(run(&data), Ok(()));
    }

    #[test]
    fn an_empty_input_builds_a_valid_file_and_an_empty_block_does_not() {
        let empty = build(&[]);
        assert!(empty.must_parse);
        assert_eq!(parsed(&empty).events.len(), 0);
        assert_eq!(run(&[]), Ok(()));
        let one_empty = input([0; 5], &[(0, 0, &[])]);
        assert!(parse(&build(&one_empty)).is_err());
    }

    #[test]
    fn every_compression_level_parses() {
        for level in 0..=9 {
            let data = input([1, 0, 255, 0, 0], &[(0, level, &[1, 2, 3, 4])]);
            assert_eq!(parsed(&build(&data)).events.len(), 2);
        }
    }

    #[test]
    fn a_raw_block_of_whole_records_parses_and_a_torn_one_is_rejected() {
        let record = scripted_record([0, 9], 0);
        let whole = input([1, 0, 255, 0, 0], &[(0x80, 1, &record)]);
        let whole_built = build(&whole);
        assert!(whole_built.consistent && !whole_built.must_parse);
        assert_eq!(parsed(&whole_built).events.len(), 1);
        let torn = input([1, 0, 255, 0, 0], &[(0x80, 1, &record[..record.len() - 1])]);
        let built = build(&torn);
        assert!(built.expected_timestamps.is_none());
        assert!(parse(&built).is_err());
        assert_eq!(run(&torn), Ok(()));
    }

    #[test]
    fn every_perturbation_is_rejected_by_the_reader() {
        for ctl in 1..=4u8 {
            for (level, segment) in [(1, &[0u8, 1][..]), (0, &[][..]), (9, &[1, 2, 3, 4][..])] {
                let data = input([0; 5], &[(0, 1, &[7, 7]), (ctl, level, segment)]);
                let built = build(&data);
                assert!(built.perturbed, "ctl {ctl}");
                assert!(parse(&built).is_err(), "ctl {ctl} level {level}");
                assert_eq!(run(&data), Ok(()));
            }
        }
        let mut flags = clean_input(0);
        flags[0] |= 0xf0;
        let built = build(&flags);
        assert!(built.perturbed);
        assert!(parse(&built).is_err());
    }

    #[test]
    fn control_nibbles_outside_one_to_four_leave_a_block_alone() {
        for ctl in [0u8, 5, 6, 15] {
            assert_eq!(Perturbation::from_control(ctl), Perturbation::None);
        }
    }

    #[test]
    fn the_oracle_fires_when_a_broken_file_is_reported_parsed() {
        let broken = input([0; 5], &[(1, 1, &[1, 2])]);
        let built = build(&broken);
        let honest = build(&clean_input(1));
        let parsed = parsed(&honest);
        assert_eq!(
            check(&built, &Ok(parsed)),
            Err(Violation::PerturbedAccepted)
        );
    }

    #[test]
    fn the_oracle_fires_on_a_torn_block_reported_parsed() {
        let record = scripted_record([0, 9], 0);
        let torn = build(&input([0; 5], &[(0x80, 1, &record[..5])]));
        let parsed = parsed(&build(&clean_input(1)));
        assert_eq!(
            check(&torn, &Ok(parsed)),
            Err(Violation::TornRecordsAccepted)
        );
    }

    #[test]
    fn the_oracle_fires_on_a_wrong_event_count_timestamp_seek_or_footer() {
        let built = build(&clean_input(1));
        let good = parsed(&built);

        let mut fewer = good.clone();
        fewer.events.pop();
        assert_eq!(
            check(&built, &Ok(fewer)),
            Err(Violation::EventCount {
                expected: 4,
                actual: 3
            })
        );

        let mut shifted = good.clone();
        shifted.events[0].timestamp_us += 1;
        assert_eq!(check(&built, &Ok(shifted)), Err(Violation::Timestamps));

        let mut seek = good.clone();
        seek.seek_index.pop();
        assert_eq!(check(&built, &Ok(seek)), Err(Violation::SeekIndex));

        let mut footer = good.clone();
        footer.dropped_events += 1;
        assert_eq!(check(&built, &Ok(footer)), Err(Violation::Footer));

        let mut version = good;
        version.version = FrecVersion::V2;
        assert_eq!(check(&built, &Ok(version)), Err(Violation::Version));
    }

    #[test]
    fn the_oracle_fires_when_an_inconsistent_file_is_reported_parsed() {
        // Mode 0 writes no seek index for two blocks.
        let inconsistent = build(&clean_input(0));
        assert!(!inconsistent.consistent);
        let parsed = parsed(&build(&clean_input(1)));
        assert_eq!(
            check(&inconsistent, &Ok(parsed)),
            Err(Violation::InconsistentAccepted)
        );
    }

    #[test]
    fn the_oracle_requires_a_valid_file_to_parse() {
        let valid = build(&clean_input(1));
        assert!(valid.must_parse);
        let error = Err(ParseError::InvalidFormat("x".to_string()));
        assert_eq!(check(&valid, &error), Err(Violation::ValidFileRejected));
        // The same error is fine for a file the model does not promise to parse.
        for data in [
            clean_input(0),
            input([1, 0, 0, 0, 0], &[(0x80, 1, &[])]),
            input([1, 0, 0, 0, 0], &[(1, 1, &[1, 2])]),
        ] {
            let built = build(&data);
            assert!(!built.must_parse);
            assert_eq!(check(&built, &error), Ok(()));
        }
    }

    #[test]
    fn a_parse_error_never_violates_the_oracle_for_an_unpromised_file() {
        let built = build(&clean_input(0));
        let error = Err(ParseError::InvalidFormat("x".to_string()));
        assert_eq!(check(&built, &error), Ok(()));
    }

    #[test]
    fn a_small_budget_only_rejects() {
        let built = build(&clean_input(1));
        assert_eq!(limits_agree(&built.bytes), Ok(()));
        // Over the small budget: a block declaring 17 MiB is refused by the
        // small budget (and fails to inflate under the default), which is
        // agreement.
        let mut big = built.bytes;
        let header_end = 13 + METADATA.len();
        big[header_end + 4..header_end + 8].copy_from_slice(&(17u32 << 20).to_le_bytes());
        assert_eq!(limits_agree(&big), Ok(()));
        assert_eq!(limits_agree(b"not a recording"), Ok(()));
    }

    #[test]
    fn the_limit_comparison_fires_on_every_differing_field() {
        let good = parsed(&build(&clean_input(1)));
        assert!(!results_differ(&good, &good.clone()));
        let mut events = good.clone();
        events.events.pop();
        let mut seek = good.clone();
        seek.seek_index.pop();
        let mut duration = good.clone();
        duration.total_duration_us += 1;
        let mut count = good.clone();
        count.total_events += 1;
        let mut dropped = good.clone();
        dropped.dropped_events += 1;
        let mut version = good.clone();
        version.version = FrecVersion::V2;
        let mut metadata = good.clone();
        metadata.metadata.scrollback_limit += 1;
        for changed in [events, seek, duration, count, dropped, version, metadata] {
            assert!(results_differ(&good, &changed));
        }
    }

    #[test]
    fn every_committed_input_passes_its_oracle() {
        let mut seen = 0;
        for kind in ["seeds", "regressions"] {
            for entry in crate::corpus_files::entries(&corpus_dir(kind, "frec_blocks")) {
                if entry.file_name() == ".gitkeep" {
                    continue;
                }
                let bytes = crate::corpus_files::read(&entry.path());
                assert_eq!(run(&bytes), Ok(()), "{}", entry.path().display());
                seen += 1;
            }
            for entry in crate::corpus_files::entries(&corpus_dir(kind, "frec_parse")) {
                if entry.file_name() == ".gitkeep" {
                    continue;
                }
                let bytes = crate::corpus_files::read(&entry.path());
                assert_eq!(limits_agree(&bytes), Ok(()), "{}", entry.path().display());
            }
        }
        assert!(seen >= 6, "{seen} frec_blocks inputs");
    }

    #[test]
    fn the_frec_blocks_seeds_cover_clean_and_every_perturbation() {
        let mut perturbed = 0;
        let mut clean = 0;
        let mut must_parse = 0;
        for entry in crate::corpus_files::entries(&corpus_dir("seeds", "frec_blocks")) {
            let built = build(&crate::corpus_files::read(&entry.path()));
            if built.perturbed {
                perturbed += 1;
            } else if parse(&built).is_ok() {
                clean += 1;
            }
            if built.must_parse {
                must_parse += 1;
                assert!(parse(&built).is_ok(), "{}", entry.path().display());
            }
        }
        assert!(perturbed >= 5, "{perturbed} perturbed seeds");
        assert!(clean >= 1, "{clean} clean seeds");
        assert!(must_parse >= 2, "{must_parse} seeds the reader must accept");
    }

    #[test]
    fn the_v3_frec_parse_seeds_parse() {
        let mut parsed_v3 = 0;
        for entry in crate::corpus_files::entries(&corpus_dir("seeds", "frec_parse")) {
            let bytes = crate::corpus_files::read(&entry.path());
            if let Ok(recording) = parse_recording_from_bytes(&bytes)
                && recording.version == FrecVersion::V3
            {
                parsed_v3 += 1;
            }
        }
        assert!(parsed_v3 >= 4, "{parsed_v3} v3 seeds");
    }
}
