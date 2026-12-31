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
//!      field is not 1; high nibble 0xE: one byte sits between the seek index
//!      and the footer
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
//! - **Type byte**: a record whose header names a different type from its
//!   payload's variant must not parse (a successful parse is checked record by
//!   record).
//! - **Inconsistent footer or seek index**: a total that is not the number of
//!   events, a seek index that is not one entry per block (each at the block's
//!   header offset, with its first event's timestamp), or a block with no
//!   events: the parse must fail.
//! - **Everything valid**: no perturbation, every block a script (so every
//!   record is valid), and a consistent footer and seek index: the parse must
//!   succeed.
//! - **Any perturbation** (a declared raw length off by one, a byte after the
//!   zlib stream, a truncated stream, a flags field that is not 1, a byte
//!   between the seek index and the footer): the parse must fail.
//! - **A limit only rejects**: when a parse under a small budget succeeds,
//!   the parse under the default budget must succeed with the identical
//!   result ([`limits_agree`]).

use flate2::Compression;
use flate2::write::ZlibEncoder;
use freminal_terminal_emulator::recording::{
    EventPayload, EventType, FrecVersion, MAX_BLOCK_RAW_LEN, PaneNodeSnapshot, ParseError,
    ParseLimits, ParsedRecording, RecordingMetadata, SeekIndexEntry, TabSnapshot, TopologySnapshot,
    WindowSnapshot, parse_recording_from_bytes, parse_recording_from_bytes_with_limits,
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

/// The byte the footer-gap perturbation puts between the seek index and the footer.
const FOOTER_GAP_BYTE: u8 = 0xab;

/// Whether a stray byte sits between the seek index and the footer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FooterGap {
    /// The footer directly follows the seek index.
    None,
    /// One byte sits between them.
    StrayByte,
}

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

/// Whether the parse of a built file is required to succeed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseExpectation {
    /// Nothing is perturbed or inconsistent, and every block is a script, so every
    /// record is valid and the file fits the budget and the block cap: a rejection
    /// is a violation.
    MustSucceed,
    /// The reader may accept or reject; a rejection is not a violation.
    MayReject,
}

/// Whether the framing of a built file, or its header flags, was broken on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    /// Nothing was broken.
    Intact,
    /// A block, the header flags or the footer position was broken: the parse must
    /// fail.
    Perturbed,
}

/// Whether a built file's footer total, seek index and blocks agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consistency {
    /// They agree.
    Consistent,
    /// They disagree somewhere, so a parse may reject the file.
    Inconsistent,
}

/// A file built from an input, and what the parse of it must give.
#[derive(Debug, Clone)]
pub struct BuiltFile {
    /// The whole file.
    pub bytes: Vec<u8>,
    /// Whether any framing, or the header flags, was broken on purpose.
    pub framing: Framing,
    /// Whether the footer total, the seek index and the blocks agree: the total is
    /// the number of events, the seek index has one entry per block (at its header,
    /// with its first event's timestamp), and no block is empty.
    pub consistency: Consistency,
    /// Whether the parse is required to succeed.
    pub expectation: ParseExpectation,
    /// Timestamps of every record in every block, or `None` when some block's
    /// raw bytes are not whole records (the parse must fail).
    pub expected_timestamps: Option<Vec<u64>>,
    /// The type byte each of those records declares: a successful parse must give
    /// every event the payload type its record header names.
    pub expected_type_bytes: Option<Vec<u8>>,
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
    /// A record parsed although its type byte is not its payload's type.
    TypeByte,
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
/// `EventPayload` made only of `u32` fields, under the type byte of that variant.
fn scripted_record(step: [u8; 2], ordinal: usize) -> Vec<u8> {
    let [a, b] = step;
    let (event_type, name, fields): (EventType, &str, Vec<u32>) = match a % 3 {
        0 => (
            EventType::PaneResize,
            "PaneResize",
            vec![u32::from(b), u32::from(a), u32::from(a ^ b)],
        ),
        1 => (
            EventType::WindowResize,
            "WindowResize",
            vec![u32::from(b), u32::from(a), u32::from(a) << 8],
        ),
        _ => (
            EventType::TerminalReset,
            "TerminalReset",
            vec![u32::from(b)],
        ),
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
    record.push(event_type.to_u8());
    record.extend_from_slice(&u32::try_from(payload.len()).unwrap_or(0).to_le_bytes());
    record.extend_from_slice(&payload);
    record
}

/// The timestamps of the records `raw` holds if it is whole records, by their
/// headers alone (the payload is not decoded), else `None`.
#[must_use]
pub fn walk_records(raw: &[u8]) -> Option<Vec<u64>> {
    Some(walk_headers(raw)?.into_iter().map(|(ts, _)| ts).collect())
}

/// The timestamp and type byte of each record `raw` holds, by their headers alone,
/// or `None` when `raw` is not whole records.
#[must_use]
pub fn walk_headers(raw: &[u8]) -> Option<Vec<(u64, u8)>> {
    let mut timestamps = Vec::new();
    let mut rest = raw;
    while !rest.is_empty() {
        let header = rest.get(..RECORD_HEADER)?;
        let timestamp = u64::from_le_bytes(header.get(..8)?.try_into().ok()?);
        let payload_len =
            usize::try_from(u32::from_le_bytes(header.get(9..13)?.try_into().ok()?)).ok()?;
        let type_byte = *header.get(8)?;
        rest = rest.get(RECORD_HEADER.checked_add(payload_len)?..)?;
        timestamps.push((timestamp, type_byte));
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

/// Append the seek index and the footer to `file`, with the stray byte between
/// them that `footer_gap` asks for. `totals` are the footer's duration, event and dropped counts.
fn push_tail(file: &mut Vec<u8>, seek: &[SeekIndexEntry], footer_gap: FooterGap, totals: [u64; 3]) {
    let seek_offset = u64::try_from(file.len()).unwrap_or(0);
    file.extend_from_slice(&u64::try_from(seek.len()).unwrap_or(0).to_le_bytes());
    for entry in seek {
        file.extend_from_slice(&entry.timestamp_us.to_le_bytes());
        file.extend_from_slice(&entry.file_offset.to_le_bytes());
    }
    if footer_gap == FooterGap::StrayByte {
        file.push(FOOTER_GAP_BYTE);
    }
    file.extend_from_slice(&seek_offset.to_le_bytes());
    for field in totals {
        file.extend_from_slice(&field.to_le_bytes());
    }
    file.extend_from_slice(b"FREC");
}

/// A block's segment, as far as the input reaches.
enum Segment<'a> {
    /// As many bytes as the block's header asks for.
    Whole(&'a [u8]),
    /// What is left of an input that ends first.
    CutShort(&'a [u8]),
}

impl<'a> Segment<'a> {
    const fn bytes(&self) -> &'a [u8] {
        match self {
            Self::Whole(bytes) | Self::CutShort(bytes) => bytes,
        }
    }
}

/// One block as an input describes it.
struct InputBlock<'a> {
    ctl: u8,
    level: u8,
    segment: Segment<'a>,
}

/// Read the block `rest` starts with, and the bytes after it; `None` when too
/// few are left for a block header.
fn next_block(rest: &[u8]) -> Option<(InputBlock<'_>, &[u8])> {
    let [ctl, level, len_lo, len_hi, tail @ ..] = rest else {
        return None;
    };
    let declared = usize::from(u16::from_le_bytes([*len_lo, *len_hi]));
    let (bytes, after) = tail.split_at(declared.min(tail.len()));
    let segment = if bytes.len() == declared {
        Segment::Whole(bytes)
    } else {
        Segment::CutShort(bytes)
    };
    let block = InputBlock {
        ctl: *ctl,
        level: *level,
        segment,
    };
    Some((block, after))
}

/// The raw bytes of a block: the segment itself when bit 7 of `ctl` is set, else
/// the records its two-byte script steps become.
fn block_raw(ctl: u8, segment: &[u8]) -> Vec<u8> {
    if ctl & 0x80 == 0 {
        segment
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .flat_map(|(ordinal, pair)| scripted_record(*pair, ordinal))
            .collect()
    } else {
        segment.to_vec()
    }
}

/// The timestamps and the type bytes of record headers, each `None` when some block
/// was not whole records.
fn split_headers(headers: Option<Vec<(u64, u8)>>) -> (Option<Vec<u64>>, Option<Vec<u8>>) {
    headers.map_or((None, None), |all| {
        (
            Some(all.iter().map(|(timestamp, _)| *timestamp).collect()),
            Some(all.iter().map(|(_, type_byte)| *type_byte).collect()),
        )
    })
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
    let footer_gap = if byte(0) >> 4 == 0x0e {
        FooterGap::StrayByte
    } else {
        FooterGap::None
    };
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

    let mut perturbed = bad_flags || footer_gap == FooterGap::StrayByte;
    let mut headers: Option<Vec<(u64, u8)>> = Some(Vec::new());
    let mut block_offsets = Vec::new();
    // The first record's timestamp of each block; `None` for a block with no whole
    // records (empty, or not records at all).
    let mut block_firsts: Vec<Option<u64>> = Vec::new();
    let mut every_block_scripted = true;
    let mut total_raw: usize = 0;
    let mut largest_block: usize = 0;
    let mut rest = data.get(5..).unwrap_or(&[]);
    for _ in 0..MAX_BLOCKS {
        let Some((block, after)) = next_block(rest) else {
            break;
        };
        rest = after;

        let raw = block_raw(block.ctl, block.segment.bytes());
        let perturbation = Perturbation::from_control(block.ctl);
        perturbed |= perturbation != Perturbation::None;
        every_block_scripted &= block.ctl & 0x80 == 0;
        total_raw = total_raw.saturating_add(raw.len());
        largest_block = largest_block.max(raw.len());
        let walked = walk_headers(&raw);
        block_firsts.push(walked.as_ref().and_then(|ts| ts.first().map(|(ts, _)| *ts)));
        headers = headers.and_then(|mut all| {
            all.extend(walked?);
            Some(all)
        });
        block_offsets.push(file.len());
        push_block(&mut file, &raw, block.level, perturbation);
    }

    let (expected_seek, valid_seek) =
        seek_index(seek_mode, seek_count, &block_offsets, &block_firsts);
    let (timestamps, type_bytes) = split_headers(headers);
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
    push_tail(
        &mut file,
        &expected_seek,
        footer_gap,
        [total_duration_us, total_events, dropped_events],
    );

    BuiltFile {
        bytes: file,
        framing: if perturbed {
            Framing::Perturbed
        } else {
            Framing::Intact
        },
        consistency: if consistent {
            Consistency::Consistent
        } else {
            Consistency::Inconsistent
        },
        expectation: if !perturbed
            && consistent
            && every_block_scripted
            && total_raw <= budget
            && largest_block <= MAX_BLOCK_RAW_LEN
        {
            ParseExpectation::MustSucceed
        } else {
            ParseExpectation::MayReject
        },
        expected_timestamps: timestamps,
        expected_type_bytes: type_bytes,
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
        return match built.expectation {
            ParseExpectation::MustSucceed => Err(Violation::ValidFileRejected),
            ParseExpectation::MayReject => Ok(()),
        };
    };
    if built.framing == Framing::Perturbed {
        return Err(Violation::PerturbedAccepted);
    }
    let Some(expected) = &built.expected_timestamps else {
        return Err(Violation::TornRecordsAccepted);
    };
    if built.consistency == Consistency::Inconsistent {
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
    if let Some(types) = &built.expected_type_bytes
        && parsed
            .events
            .iter()
            .zip(types)
            .any(|(event, declared)| event.payload.event_type().to_u8() != *declared)
    {
        return Err(Violation::TypeByte);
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
///
/// Floats (a split ratio in the metadata or in a `WindowLayout` event, the deltas of a
/// `MouseScroll` event) are compared by their bits: a file can carry a NaN, and two
/// parses of it must not be called different because `NaN != NaN`.
fn results_differ(left: &ParsedRecording, right: &ParsedRecording) -> bool {
    left.version != right.version
        || !metadata_eq(&left.metadata, &right.metadata)
        || left.events.len() != right.events.len()
        || left
            .events
            .iter()
            .zip(&right.events)
            .any(|(l, r)| l.timestamp_us != r.timestamp_us || !payload_eq(&l.payload, &r.payload))
        || left.seek_index != right.seek_index
        || left.total_duration_us != right.total_duration_us
        || left.total_events != right.total_events
        || left.dropped_events != right.dropped_events
}

fn metadata_eq(left: &RecordingMetadata, right: &RecordingMetadata) -> bool {
    left.freminal_version == right.freminal_version
        && left.created_at == right.created_at
        && left.term == right.term
        && left.scrollback_limit == right.scrollback_limit
        && topology_eq(&left.initial_topology, &right.initial_topology)
}

fn topology_eq(left: &TopologySnapshot, right: &TopologySnapshot) -> bool {
    left.windows.len() == right.windows.len()
        && left
            .windows
            .iter()
            .zip(&right.windows)
            .all(|(l, r)| window_eq(l, r))
}

fn window_eq(left: &WindowSnapshot, right: &WindowSnapshot) -> bool {
    left.window_id == right.window_id
        && left.position == right.position
        && left.size == right.size
        && left.active_tab == right.active_tab
        && left.tabs.len() == right.tabs.len()
        && left.tabs.iter().zip(&right.tabs).all(|(l, r)| tab_eq(l, r))
}

fn tab_eq(left: &TabSnapshot, right: &TabSnapshot) -> bool {
    left.tab_id == right.tab_id
        && left.window_id == right.window_id
        && left.active_pane == right.active_pane
        && left.zoomed_pane == right.zoomed_pane
        && node_eq(&left.pane_tree.node, &right.pane_tree.node)
}

fn node_eq(left: &PaneNodeSnapshot, right: &PaneNodeSnapshot) -> bool {
    match (left, right) {
        (
            PaneNodeSnapshot::Split {
                direction: left_direction,
                ratio: left_ratio,
                first: left_first,
                second: left_second,
            },
            PaneNodeSnapshot::Split {
                direction: right_direction,
                ratio: right_ratio,
                first: right_first,
                second: right_second,
            },
        ) => {
            left_direction == right_direction
                && left_ratio.to_bits() == right_ratio.to_bits()
                && node_eq(left_first, right_first)
                && node_eq(left_second, right_second)
        }
        (PaneNodeSnapshot::Leaf { .. }, PaneNodeSnapshot::Leaf { .. }) => left == right,
        _ => false,
    }
}

fn payload_eq(left: &EventPayload, right: &EventPayload) -> bool {
    match (left, right) {
        (
            EventPayload::WindowLayout {
                window: left_window,
            },
            EventPayload::WindowLayout {
                window: right_window,
            },
        ) => window_eq(left_window, right_window),
        (
            EventPayload::MouseScroll {
                window_id: left_window,
                pane_id: left_pane,
                delta_x: left_x,
                delta_y: left_y,
            },
            EventPayload::MouseScroll {
                window_id: right_window,
                pane_id: right_pane,
                delta_x: right_x,
                delta_y: right_y,
            },
        ) => {
            left_window == right_window
                && left_pane == right_pane
                && left_x.to_bits() == right_x.to_bits()
                && left_y.to_bits() == right_y.to_bits()
        }
        _ => left == right,
    }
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

    fn is_perturbed(built: &BuiltFile) -> bool {
        built.framing == Framing::Perturbed
    }

    fn is_consistent(built: &BuiltFile) -> bool {
        built.consistency == Consistency::Consistent
    }

    fn must_succeed(built: &BuiltFile) -> bool {
        built.expectation == ParseExpectation::MustSucceed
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
        assert!(!is_perturbed(&built));
        let parsed = parsed(&built);
        assert_eq!(parsed.version, FrecVersion::V3);
        assert_eq!(parsed.events.len(), 4);
        assert_eq!(parsed.seek_index.len(), 2);
        assert_eq!(parsed.total_duration_us, 2_000_000);
        assert_eq!(parsed.total_events, 4);
        assert_eq!(parsed.dropped_events, 1);
        assert!(is_consistent(&built) && must_succeed(&built));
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
            assert!(!is_consistent(&built), "mode {mode}");
            assert!(!must_succeed(&built), "mode {mode}");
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
            assert!(!is_consistent(&built), "declared {declared}");
            assert!(parse(&built).is_err(), "declared {declared}");
            assert_eq!(run(&data), Ok(()));
        }
        let exact = input(
            [1, 2, 4, 1, 4],
            &[(0, 1, &[0, 1, 1, 2, 2, 3]), (0, 9, &[5, 6])],
        );
        assert!(must_succeed(&build(&exact)));
        assert_eq!(parsed(&build(&exact)).total_events, 4);
    }

    #[test]
    fn a_declared_total_of_zero_with_events_is_a_reachable_inconsistency() {
        let data = input([1, 2, 0, 1, 4], &[(0, 1, &[0, 1])]);
        let built = build(&data);
        assert!(!is_consistent(&built));
        assert_eq!(built.total_events, 0);
        assert!(parse(&built).is_err());
        assert_eq!(run(&data), Ok(()));
    }

    #[test]
    fn a_consistent_scripted_file_over_the_budget_is_not_promised_to_parse() {
        let data = clean_input(1);
        let built = build(&data);
        assert!(must_succeed(&built));
        // The same file against a budget of one byte: still consistent, but the
        // reader may refuse it, so the oracle must not demand a parse.
        let small = build_for_budget(&data, 1);
        assert!(is_consistent(&small));
        assert!(!must_succeed(&small));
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
        assert!(must_succeed(&build_for_budget(&data, total)));
        assert!(!must_succeed(&build_for_budget(&data, total - 1)));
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
        assert!(!is_consistent(&built));
        assert!(!must_succeed(&built));
        assert!(parse(&built).is_err());
        assert_eq!(run(&data), Ok(()));
    }

    #[test]
    fn an_empty_input_builds_a_valid_file_and_an_empty_block_does_not() {
        let empty = build(&[]);
        assert!(must_succeed(&empty));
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
        assert!(is_consistent(&whole_built) && !must_succeed(&whole_built));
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
                assert!(is_perturbed(&built), "ctl {ctl}");
                assert!(parse(&built).is_err(), "ctl {ctl} level {level}");
                assert_eq!(run(&data), Ok(()));
            }
        }
        let mut flags = clean_input(0);
        flags[0] |= 0xf0;
        let built = build(&flags);
        assert!(is_perturbed(&built));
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
        assert!(!is_consistent(&inconsistent));
        let parsed = parsed(&build(&clean_input(1)));
        assert_eq!(
            check(&inconsistent, &Ok(parsed)),
            Err(Violation::InconsistentAccepted)
        );
    }

    #[test]
    fn the_oracle_requires_a_valid_file_to_parse() {
        let valid = build(&clean_input(1));
        assert!(must_succeed(&valid));
        let error = Err(ParseError::InvalidFormat("x".to_string()));
        assert_eq!(check(&valid, &error), Err(Violation::ValidFileRejected));
        // The same error is fine for a file the model does not promise to parse.
        for data in [
            clean_input(0),
            input([1, 0, 0, 0, 0], &[(0x80, 1, &[])]),
            input([1, 0, 0, 0, 0], &[(1, 1, &[1, 2])]),
        ] {
            let built = build(&data);
            assert!(!must_succeed(&built));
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

    /// The header, timestamp and payload length of a record, split from its payload.
    fn record_header(record: &[u8]) -> (u64, u8, usize) {
        let timestamp = u64::from_le_bytes(record[..8].try_into().unwrap_or_default());
        let length = u32::from_le_bytes(record[9..13].try_into().unwrap_or_default());
        (
            timestamp,
            record[8],
            usize::try_from(length).unwrap_or(usize::MAX),
        )
    }

    #[test]
    fn every_scripted_step_writes_the_type_byte_of_its_payload() {
        // `a % 3` picks the variant; each branch is exercised with a few steps.
        let branches = [
            (0u8, EventType::PaneResize),
            (1, EventType::WindowResize),
            (2, EventType::TerminalReset),
        ];
        for (a, expected) in branches {
            for (round, b) in [0u8, 7, 255].into_iter().enumerate() {
                let step_a = a + 3 * u8::try_from(round).unwrap_or(0);
                let record = scripted_record([step_a, b], round + 4);
                let (timestamp, type_byte, length) = record_header(&record);
                let ordinal = u64::try_from(round + 4).unwrap_or(0);
                assert_eq!(
                    timestamp,
                    (ordinal << 16) | (u64::from(step_a) << 8) | u64::from(b)
                );
                assert_eq!(type_byte, expected.to_u8(), "step {step_a}");
                assert_eq!(length, record.len() - RECORD_HEADER, "step {step_a}");
                assert_eq!(EventType::from_u8(type_byte), Some(expected));
            }
        }
    }

    #[test]
    fn a_parsed_scripted_record_has_the_type_its_header_declares() {
        let data = input(
            [1, 0, 255, 0, 0],
            &[(0, 1, &[0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6])],
        );
        let parsed = parsed(&build(&data));
        let expected = [
            EventType::PaneResize,
            EventType::WindowResize,
            EventType::TerminalReset,
            EventType::PaneResize,
            EventType::WindowResize,
            EventType::TerminalReset,
        ];
        assert_eq!(parsed.events.len(), expected.len());
        for (event, expected) in parsed.events.iter().zip(expected) {
            assert_eq!(event.payload.event_type(), expected);
        }
    }

    #[test]
    fn a_byte_between_the_seek_index_and_the_footer_is_rejected() {
        let mut gapped = clean_input(1);
        gapped[0] |= 0xe0;
        let built = build(&gapped);
        assert!(is_perturbed(&built));
        assert!(is_consistent(&built));
        let clean = build(&clean_input(1));
        assert_eq!(built.bytes.len(), clean.bytes.len() + 1);
        assert!(matches!(
            parse(&built),
            Err(ParseError::SeekIndexNotAdjacentToFooter { gap: 1, .. })
        ));
        assert_eq!(run(&gapped), Ok(()));
        // Also with no seek index at all.
        gapped[0] = 0xe0;
        assert!(parse(&build(&gapped)).is_err());
    }

    /// One `WindowLayout` record holding a split whose ratio is a quiet NaN, with
    /// every struct and variant body written as an array.
    fn nan_layout_record() -> Vec<u8> {
        fn leaf(payload: &mut Vec<u8>, pane_id: u8) {
            payload.extend_from_slice(&[0x81, 0xa4]);
            payload.extend_from_slice(b"Leaf");
            // Pane id, 80 columns, 24 rows, no cwd, no shell, an empty title.
            payload.extend_from_slice(&[0x96, pane_id, 80, 24, 0xc0, 0xc0, 0xa0]);
        }
        let mut payload = vec![0x81, 0xac];
        payload.extend_from_slice(b"WindowLayout");
        // The event body (one field), then the window: id, no position, size,
        // one tab, and after the tabs the active tab.
        payload.extend_from_slice(&[0x91, 0x95, 0x00, 0xc0, 0x92, 0x01, 0x01, 0x91]);
        // The tab: id, window id, then the pane tree (one field, its root node).
        payload.extend_from_slice(&[0x95, 0x00, 0x00, 0x91, 0x81, 0xa5]);
        payload.extend_from_slice(b"Split");
        payload.extend_from_slice(&[0x94, 0xaa]);
        payload.extend_from_slice(b"Horizontal");
        payload.push(0xca);
        payload.extend_from_slice(&f32::NAN.to_be_bytes());
        leaf(&mut payload, 0);
        leaf(&mut payload, 1);
        // The rest of the tab (active pane, no zoomed pane) and the active tab.
        payload.extend_from_slice(&[0x00, 0xc0, 0x00]);
        let mut record = 1000u64.to_le_bytes().to_vec();
        record.push(EventType::WindowLayout.to_u8());
        record.extend_from_slice(&u32::try_from(payload.len()).unwrap_or(0).to_le_bytes());
        record.extend_from_slice(&payload);
        record
    }

    /// Whether `payload` is a layout with a split whose ratio is NaN.
    fn holds_a_nan_ratio(payload: &EventPayload) -> bool {
        let EventPayload::WindowLayout { window } = payload else {
            return false;
        };
        window.tabs.iter().any(|tab| {
            matches!(
                tab.pane_tree.node,
                PaneNodeSnapshot::Split { ratio, .. } if ratio.is_nan()
            )
        })
    }

    #[test]
    fn a_nan_float_in_a_file_does_not_make_two_identical_parses_differ() {
        let data = input([1, 0, 255, 0, 0], &[(0x80, 1, &nan_layout_record())]);
        let built = build(&data);
        let limited = parsed(&built);
        let full = parse_recording_from_bytes(&built.bytes)
            .unwrap_or_else(|error| panic!("expected a parse: {error}"));

        assert!(holds_a_nan_ratio(&limited.events[0].payload));
        // The derived comparison the oracle used to make reports two parses of one
        // file as different.
        assert_ne!(limited.events, full.events);
        assert!(!results_differ(&limited, &full));
        assert_eq!(limits_agree(&built.bytes), Ok(()));
    }

    fn topology_with_ratio(ratio: f32) -> TopologySnapshot {
        let leaf = || PaneNodeSnapshot::Leaf {
            pane_id: 0,
            cols: 80,
            rows: 24,
            cwd: None,
            shell: None,
            title: String::new(),
        };
        TopologySnapshot {
            windows: vec![WindowSnapshot {
                window_id: 0,
                position: None,
                size: (1, 1),
                tabs: vec![TabSnapshot {
                    tab_id: 0,
                    window_id: 0,
                    pane_tree: freminal_terminal_emulator::recording::PaneTreeSnapshot {
                        node: PaneNodeSnapshot::Split {
                            direction: freminal_terminal_emulator::recording::RecordingSplitDirection::Horizontal,
                            ratio,
                            first: Box::new(leaf()),
                            second: Box::new(leaf()),
                        },
                    },
                    active_pane: 0,
                    zoomed_pane: None,
                }],
                active_tab: 0,
            }],
        }
    }

    #[test]
    fn floats_are_compared_by_their_bits() {
        let base = parsed(&build(&clean_input(1)));
        let with = |ratio: f32, delta: f32| {
            let mut file = base.clone();
            file.metadata.initial_topology = topology_with_ratio(ratio);
            file.events[0].payload = EventPayload::MouseScroll {
                window_id: 0,
                pane_id: 0,
                delta_x: delta,
                delta_y: delta,
            };
            file
        };
        let other_nan = f32::from_bits(f32::NAN.to_bits() ^ 1);
        assert!(other_nan.is_nan());

        // The same NaN twice: identical.
        assert!(!results_differ(
            &with(f32::NAN, f32::NAN),
            &with(f32::NAN, f32::NAN)
        ));
        // Real differences are still found, in the metadata and in the event.
        assert!(results_differ(&with(0.5, 1.0), &with(0.25, 1.0)));
        assert!(results_differ(&with(0.5, 1.0), &with(0.5, 2.0)));
        assert!(results_differ(&with(f32::NAN, 1.0), &with(0.5, 1.0)));
        assert!(results_differ(&with(0.5, f32::NAN), &with(0.5, 1.0)));
        // Different NaNs and signed zeros have different bits.
        assert!(results_differ(&with(f32::NAN, 1.0), &with(other_nan, 1.0)));
        assert!(results_differ(&with(0.5, 0.0), &with(0.5, -0.0)));
    }

    #[test]
    fn a_frec_parse_seed_holds_a_nan_float_event() {
        let mut found = false;
        for entry in crate::corpus_files::entries(&corpus_dir("seeds", "frec_parse")) {
            let bytes = crate::corpus_files::read(&entry.path());
            if let Ok(recording) = parse_recording_from_bytes(&bytes) {
                found |= recording
                    .events
                    .iter()
                    .any(|event| holds_a_nan_ratio(&event.payload));
            }
        }
        assert!(found, "no frec_parse seed parses to a NaN float");
    }

    #[test]
    fn the_split_topology_seed_holds_the_layout_reset_and_clear_events() {
        let bytes = crate::corpus_files::read(
            &corpus_dir("seeds", "frec_parse").join("split_topology_and_input_events"),
        );
        let recording = parse_recording_from_bytes(&bytes)
            .unwrap_or_else(|error| panic!("expected a parse: {error}"));
        for wanted in [
            EventType::WindowLayout,
            EventType::TerminalReset,
            EventType::ScrollbackClear,
        ] {
            assert!(
                recording
                    .events
                    .iter()
                    .any(|event| event.payload.event_type() == wanted),
                "no {wanted:?} event"
            );
        }
    }

    /// The scripted record of step `[0, 9]` with its type byte replaced.
    fn record_with_type_byte(type_byte: u8) -> Vec<u8> {
        let mut record = scripted_record([0, 9], 0);
        record[8] = type_byte;
        record
    }

    #[test]
    fn a_raw_record_with_the_wrong_type_byte_is_rejected_by_the_reader() {
        let right = EventType::PaneResize.to_u8();
        let whole = input(
            [1, 2, 255, 0, 0],
            &[(0x80, 1, &record_with_type_byte(right))],
        );
        assert_eq!(parsed(&build(&whole)).events.len(), 1);

        for wrong in [0x00, 0x01, right + 1, 0xff] {
            let data = input(
                [1, 2, 255, 0, 0],
                &[(0x80, 1, &record_with_type_byte(wrong))],
            );
            let built = build(&data);
            assert!(is_consistent(&built));
            assert_eq!(built.expected_type_bytes, Some(vec![wrong]));
            assert!(matches!(
                parse(&built),
                Err(ParseError::EventTypeMismatch { expected, found, .. })
                    if expected == right && found == wrong
            ));
            assert_eq!(run(&data), Ok(()));
        }
    }

    #[test]
    fn the_oracle_fires_when_a_record_with_the_wrong_type_byte_is_reported_parsed() {
        let wrong = build(&input(
            [1, 2, 255, 0, 0],
            &[(0x80, 1, &record_with_type_byte(0x01))],
        ));
        let right = parsed(&build(&input(
            [1, 2, 255, 0, 0],
            &[(
                0x80,
                1,
                &record_with_type_byte(EventType::PaneResize.to_u8()),
            )],
        )));
        assert_eq!(check(&wrong, &Ok(right)), Err(Violation::TypeByte));
    }

    #[test]
    fn the_wrong_type_byte_seed_is_rejected() {
        let bytes = crate::corpus_files::read(
            &corpus_dir("seeds", "frec_blocks").join("raw_wrong_type_byte"),
        );
        assert!(matches!(
            parse(&build(&bytes)),
            Err(ParseError::EventTypeMismatch { .. })
        ));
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
        let mut must_succeed_seeds = 0;
        for entry in crate::corpus_files::entries(&corpus_dir("seeds", "frec_blocks")) {
            let built = build(&crate::corpus_files::read(&entry.path()));
            if is_perturbed(&built) {
                perturbed += 1;
            } else if parse(&built).is_ok() {
                clean += 1;
            }
            if must_succeed(&built) {
                must_succeed_seeds += 1;
                assert!(parse(&built).is_ok(), "{}", entry.path().display());
            }
        }
        assert!(perturbed >= 5, "{perturbed} perturbed seeds");
        assert!(clean >= 1, "{clean} clean seeds");
        assert!(
            must_succeed_seeds >= 2,
            "{must_succeed_seeds} seeds the reader must accept"
        );
    }

    /// Why the input `data` is not read whole, if it is not.
    fn unread_part(data: &[u8]) -> Option<String> {
        let Some(mut rest) = data.get(5..) else {
            return Some("shorter than the header".to_owned());
        };
        for index in 0..MAX_BLOCKS {
            let Some((block, after)) = next_block(rest) else {
                break;
            };
            let Segment::Whole(segment) = block.segment else {
                return Some(format!("block {index} is cut short"));
            };
            if block.ctl & 0x80 == 0 && segment.len() % 2 != 0 {
                return Some(format!("block {index} ends in half a script step"));
            }
            rest = after;
        }
        (!rest.is_empty()).then(|| format!("{} bytes name no block", rest.len()))
    }

    #[test]
    fn every_frec_blocks_seed_is_read_whole() {
        for entry in crate::corpus_files::entries(&corpus_dir("seeds", "frec_blocks")) {
            let bytes = crate::corpus_files::read(&entry.path());
            assert_eq!(unread_part(&bytes), None, "{}", entry.path().display());
        }
    }

    #[test]
    fn an_input_with_a_part_left_over_is_not_read_whole() {
        let whole = input([1, 2, 255, 0, 0], &[(0, 1, &[0, 9])]);
        assert_eq!(unread_part(&whole), None);
        assert!(unread_part(&whole[..4]).is_some());
        assert!(unread_part(&whole[..whole.len() - 2]).is_some());
        let mut trailing = whole;
        trailing.push(0);
        assert!(unread_part(&trailing).is_some());
        assert!(unread_part(&input([1, 2, 255, 0, 0], &[(0, 1, &[0, 9, 1])])).is_some());
    }

    #[test]
    fn every_frec_parse_seed_parses() {
        // The seeds that are meant to be refused, with why.
        const REFUSED: [(&str, &str); 0] = [];
        let mut refused = 0;
        for entry in crate::corpus_files::entries(&corpus_dir("seeds", "frec_parse")) {
            let name = entry.file_name();
            let bytes = crate::corpus_files::read(&entry.path());
            let listed = REFUSED.iter().any(|(seed, _)| name == *seed);
            let result = parse_recording_from_bytes(&bytes);
            assert_eq!(
                result.is_err(),
                listed,
                "{}: {:?}",
                entry.path().display(),
                result.err()
            );
            refused += usize::from(listed);
        }
        assert_eq!(refused, REFUSED.len(), "a listed seed is missing");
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
