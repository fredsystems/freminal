// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The rsync algorithm of the kitty file-transfer protocol: block signatures,
//! deltas against a signature, and applying a delta to a basis file.
//!
//! Everything here is pure: it reads from [`Read`] and [`BlockSource`] values
//! and writes into buffers and sinks the caller supplies, and it never touches
//! the file system or the terminal's own types. The wire format is the one in
//! the protocol's "format of signatures and deltas" section; all integers are
//! little-endian.
//!
//! - A **signature** is a 12-byte header (`version`, `checksum_type`,
//!   `strong_hash_type`, `weak_hash_type` as `u16`s, all zero, then the
//!   `u32` block size) followed by 20-byte entries: the block's index (`u64`),
//!   its weak rolling checksum (`u32`) and its XXH3-64 digest (`u64`).
//!   [`SignatureWriter`] produces one and [`SignatureParser`] reads one.
//! - A **delta** is a list of operations: copy a block, copy a run of blocks,
//!   write literal data, and finally the XXH3-128 digest of the whole output.
//!   [`DeltaGenerator`] produces one and [`DeltaApplier`] applies one.
//!
//! The sender of a signature or a delta is untrusted. Every count and length
//! read from the stream is bounded before it is used: a signature may carry
//! at most [`MAX_FT_RSYNC_STREAM_BYTES`] because the parsed table is held in
//! memory, and a block index must name a block of the basis. A delta is
//! streamed, never held, so it has no total size limit: literal data goes to
//! the sink as it arrives and the applier keeps one operation header and one
//! block. The bytes a delta copies out of the basis are bounded against its
//! size ([`FT_RSYNC_COPY_BASIS_MULTIPLE`] and [`FT_RSYNC_COPY_ALLOWANCE`]),
//! since a few bytes of delta can name the whole basis repeatedly. Each call that moves data does a bounded amount of work
//! so the caller can pace it: the generator and the applier stop early and
//! report that more remains rather than running to the end of a large file.

use std::io::{self, Read, Seek, SeekFrom};

use twox_hash::{XxHash3_64, XxHash3_128};

/// The most bytes an rsync signature may carry.
///
/// A parsed signature is held in memory, one 20-byte entry per block, so this
/// bounds that table. A delta is streamed and has no such limit.
pub const MAX_FT_RSYNC_STREAM_BYTES: u64 = 64 * 1024 * 1024;

/// How many times the old file's size an applied delta may copy out of it,
/// before the allowance and the delta's own literal data are added.
///
/// A delta's copy operations are tiny next to what they write: thirteen bytes
/// can copy the whole old file, and a delta may repeat them. kitty's
/// generator emits a matched block again as a separate operation and merges
/// only consecutive indices into ranges, so a legitimate delta of repetitive
/// content copies more than the old file holds. This multiple and
/// [`FT_RSYNC_COPY_ALLOWANCE`] leave room for those, while stopping a few
/// bytes of delta from writing without bound.
pub const FT_RSYNC_COPY_BASIS_MULTIPLE: u64 = 16;

/// Bytes a delta may copy from the old file beyond the size multiple.
///
/// Added to [`FT_RSYNC_COPY_BASIS_MULTIPLE`] times the old file's size, so a
/// small old file may still be expanded by repetition. See that constant for
/// the reasoning.
pub const FT_RSYNC_COPY_ALLOWANCE: u64 = 64 * 1024 * 1024;

/// The largest block size a signature may declare (1 MiB).
pub const MAX_RSYNC_BLOCK_SIZE: u32 = 1024 * 1024;

/// The block size used when the size of the file is not known.
// The only non-test caller is the unix rsync basis (`RsyncBasis::block_size`
// in `send_rsync.rs`), which is unix-only because a basis needs a link count
// and device/inode that std offers on unix only.
#[cfg(any(unix, test, feature = "test-utils"))]
pub const UNKNOWN_SIZE_BLOCK_SIZE: u32 = 6144;

/// The length of a signature header.
const SIGNATURE_HEADER_LEN: usize = 12;

/// The length of one signature entry: index, weak hash, strong hash.
const SIGNATURE_ENTRY_LEN: usize = 20;

/// What `wire_bytes` of signature stream cost the pane's signature budget.
///
/// A signature entry is 20 bytes on the wire but a parsed block entry is
/// larger or smaller than that, and the entry vector may hold twice the room it
/// uses while it grows. Each entry is therefore charged the greater of its wire
/// size and twice its parsed size, so the budget bounds the memory the parsed
/// entries can occupy and not just the bytes that arrived. The header and a
/// partial entry are charged at the same rate, which only overcounts.
#[must_use]
pub fn signature_charge(wire_bytes: u64) -> u64 {
    let wire_entry = len_u64(SIGNATURE_ENTRY_LEN);
    let parsed_entry = len_u64(std::mem::size_of::<BlockEntry>().saturating_mul(2));
    let charged_entry = wire_entry.max(parsed_entry);
    wire_bytes
        .saturating_mul(charged_entry)
        .div_ceil(wire_entry)
}

/// The length of the `Hash` operation's digest (XXH3-128).
const DIGEST_LEN: usize = 16;

/// The most literal bytes one `Data` operation carries when generating a
/// delta. Keeps the generator's memory independent of the file's size.
const MAX_DATA_RUN: usize = 64 * 1024;

/// The size of the generator's read buffer.
const READ_BUFFER_LEN: usize = 64 * 1024;

/// The most work one [`DeltaGenerator::fill`] call does before it returns,
/// whether or not it produced output: source bytes examined plus bytes
/// strong-hashed. A source that matches the basis entirely produces almost no
/// output, so output alone cannot pace it, and a signature that makes every
/// window a weak candidate makes hashing, not reading, the cost. A call
/// finishes the step that crosses the limit, so it can overshoot by one step:
/// at most a block read and a block hashed.
///
/// Reading and hashing both count, so a source that matches the basis block
/// for block spends half its work on each. The limit is small against the
/// amount of input the send session lets a pump read before it yields (one
/// MiB), so the session's own pacing, which counts input, stays close to that
/// amount instead of overshooting it by a whole call.
const MAX_WORK_PER_FILL: usize = 128 * 1024;

/// The most bytes one [`DeltaApplier::feed`] call copies out of the basis
/// before it returns. A short `BlockRange` can name the whole basis.
const MAX_COPY_PER_FEED: usize = 1024 * 1024;

/// What one block copy counts toward [`MAX_COPY_PER_FEED`] at the least.
///
/// A copy costs a seek, a read and a write however few bytes it moves, so
/// counting its bytes alone would let a tiny basis turn a megabyte of budget
/// into a million of them in one call.
const MIN_COPY_COST: usize = 64;

/// The weak hash is the pair of sums modulo this value.
const WEAK_MODULUS_MASK: u32 = 0xffff;

/// Operation type bytes of a delta.
const OP_BLOCK: u8 = 0;
const OP_DATA: u8 = 1;
const OP_HASH: u8 = 2;
const OP_BLOCK_RANGE: u8 = 3;

/// Why an rsync signature or delta was refused, or could not be produced.
///
/// These carry no data from the stream: a failure is reported to the remote
/// side uniformly by the caller, and the detail goes to a debug log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RsyncError {
    /// The signature header has a non-zero type field or an unusable block
    /// size.
    #[error("invalid signature header")]
    BadHeader,
    /// A signature entry is out of order.
    #[error("invalid signature entry")]
    BadEntry,
    /// A delta operation is unknown or malformed.
    #[error("invalid delta operation")]
    BadOp,
    /// A delta names a block the basis does not have.
    #[error("block index out of range")]
    BlockOutOfRange,
    /// A signature is larger than the cap, or a count does not fit.
    #[error("rsync stream too large")]
    TooLarge,
    /// The delta would copy far more than the old file holds. The caller
    /// fails that file with `EINVAL`.
    #[error("delta output too large")]
    OutputTooLarge,
    /// The output does not match the delta's `Hash`.
    #[error("output hash mismatch")]
    HashMismatch,
    /// The delta ended without its `Hash` operation.
    #[error("delta has no hash")]
    MissingHash,
    /// The stream ended in the middle of a header, entry or operation.
    #[error("truncated rsync stream")]
    Truncated,
    /// Reading the source or the basis failed.
    #[error("i/o error: {0:?}")]
    Io(io::ErrorKind),
}

/// Whether a producer has more output to give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// Call again for more.
    More,
    /// Everything has been produced.
    Done,
}

/// The block size to sign a file of `size` bytes with: the square root of the
/// size, rounded, within `1..=MAX_RSYNC_BLOCK_SIZE`. An unknown (zero) size
/// gets [`UNKNOWN_SIZE_BLOCK_SIZE`].
#[must_use]
// Gated like `UNKNOWN_SIZE_BLOCK_SIZE`: the only non-test caller is the unix
// rsync basis, which needs a link count and device/inode that std offers on
// unix only.
#[cfg(any(unix, test, feature = "test-utils"))]
pub fn default_block_size(size: u64) -> u32 {
    if size == 0 {
        return UNKNOWN_SIZE_BLOCK_SIZE;
    }
    let floor = size.isqrt();
    // `size` is closer to (floor + 1)^2 than to floor^2 exactly when the
    // excess over floor^2 is more than floor (the midpoint is floor^2 + floor
    // + 1/4).
    let rounded = if size - floor * floor > floor {
        floor + 1
    } else {
        floor
    };
    u32::try_from(rounded)
        .unwrap_or(MAX_RSYNC_BLOCK_SIZE)
        .clamp(1, MAX_RSYNC_BLOCK_SIZE)
}

/// Whether `block_size` is one a signature may declare.
fn valid_block_size(block_size: u32) -> bool {
    (1..=MAX_RSYNC_BLOCK_SIZE).contains(&block_size)
}

/// `len` as a `u64`, saturating (a length never exceeds `u64` on any target).
fn len_u64(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}

/// The `N` bytes of `bytes` from `at`, or `Truncated`.
fn array_at<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N], RsyncError> {
    let end = at.checked_add(N).ok_or(RsyncError::Truncated)?;
    bytes
        .get(at..end)
        .and_then(|slice| slice.try_into().ok())
        .ok_or(RsyncError::Truncated)
}

/// Read until `buf` is full or the reader ends; the number of bytes read.
fn read_full(reader: &mut impl Read, buf: &mut [u8]) -> Result<usize, RsyncError> {
    let mut filled = 0;
    while let Some(rest) = buf.get_mut(filled..).filter(|rest| !rest.is_empty()) {
        match reader.read(rest) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(RsyncError::Io(e.kind())),
        }
    }
    Ok(filled)
}

/// The rsync rolling checksum of a window of bytes.
///
/// With the window `x[0..L]`, `a` is the sum of the bytes and `b` is the sum
/// of `(L - i) * x[i]`, both modulo 65536; the hash is `a + 65536 * b`. The
/// sums are kept in wrapping `u32` arithmetic, which agrees with arithmetic
/// modulo 65536 because 65536 divides 2^32. The window can grow at its back
/// and shrink at its front, so it rolls in constant time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct WeakHash {
    a: u32,
    b: u32,
    len: u32,
}

impl WeakHash {
    /// The hash of `block`.
    fn of(block: &[u8]) -> Self {
        let mut hash = Self::default();
        for &byte in block {
            hash.push_back(byte);
        }
        hash
    }

    /// Append `byte` to the window. Every earlier byte's weight grows by one,
    /// which adds the new `a` to `b`.
    fn push_back(&mut self, byte: u8) {
        self.a = self.a.wrapping_add(u32::from(byte));
        self.b = self.b.wrapping_add(self.a);
        self.len = self.len.wrapping_add(1);
    }

    /// Remove the first byte of the window, `byte`.
    fn pop_front(&mut self, byte: u8) {
        self.a = self.a.wrapping_sub(u32::from(byte));
        self.b = self.b.wrapping_sub(self.len.wrapping_mul(u32::from(byte)));
        self.len = self.len.saturating_sub(1);
    }

    /// The 32-bit hash.
    const fn value(self) -> u32 {
        (self.a & WEAK_MODULUS_MASK) | ((self.b & WEAK_MODULUS_MASK) << 16)
    }
}

/// The strong hash of a block: XXH3-64, seed 0.
fn strong_hash(block: &[u8]) -> u64 {
    XxHash3_64::oneshot(block)
}

// ---------------------------------------------------------------------------
// Signature: writing
// ---------------------------------------------------------------------------

/// Where a [`SignatureWriter`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriterStage {
    Header,
    Blocks,
    Finished,
}

/// Produces the signature of a file as a stream, header first and then one
/// entry per block.
pub struct SignatureWriter<R: Read> {
    reader: R,
    block: Vec<u8>,
    next_index: u64,
    stage: WriterStage,
    /// Bytes of the file read so far.
    input_read: u64,
}

impl<R: Read> SignatureWriter<R> {
    /// How many bytes of the file have been read and hashed so far.
    #[must_use]
    pub const fn input_read(&self) -> u64 {
        self.input_read
    }

    /// A writer that signs `reader`'s bytes in blocks of `block_size`.
    ///
    /// # Errors
    ///
    /// [`RsyncError::BadHeader`] if `block_size` is outside
    /// `1..=MAX_RSYNC_BLOCK_SIZE`.
    pub fn new(reader: R, block_size: u32) -> Result<Self, RsyncError> {
        if !valid_block_size(block_size) {
            return Err(RsyncError::BadHeader);
        }
        let len = usize::try_from(block_size).map_err(|_| RsyncError::BadHeader)?;
        Ok(Self {
            reader,
            block: vec![0; len],
            next_index: 0,
            stage: WriterStage::Header,
            input_read: 0,
        })
    }

    /// Append whole entries to `out` until at least `budget` bytes were added
    /// or the file ends. Always makes progress: one entry is produced even for
    /// a budget of zero.
    ///
    /// # Errors
    ///
    /// [`RsyncError::Io`] if the reader fails.
    ///
    /// Compiled only for tests: the session reads the file in bounded steps
    /// with [`Self::fill_within`].
    #[cfg(any(test, feature = "test-utils"))]
    pub fn fill(&mut self, out: &mut Vec<u8>, budget: usize) -> Result<Progress, RsyncError> {
        self.fill_within(out, budget, u64::MAX)
    }

    /// Like [`Self::fill`], and also stops once `input_budget` bytes of the
    /// file have been read by this call (the block that crosses it is whole).
    ///
    /// A signature entry is twenty bytes however large its block is, so the
    /// output budget alone does not bound how much of the file one call reads
    /// and hashes.
    ///
    /// # Errors
    ///
    /// [`RsyncError::Io`] if the reader fails.
    pub fn fill_within(
        &mut self,
        out: &mut Vec<u8>,
        budget: usize,
        input_budget: u64,
    ) -> Result<Progress, RsyncError> {
        let start = out.len();
        let mut read = 0_u64;
        if self.stage == WriterStage::Header {
            let block_size = u32::try_from(self.block.len()).map_err(|_| RsyncError::TooLarge)?;
            out.extend_from_slice(&[0; 8]);
            out.extend_from_slice(&block_size.to_le_bytes());
            self.stage = WriterStage::Blocks;
        }
        while self.stage == WriterStage::Blocks {
            let filled = read_full(&mut self.reader, &mut self.block)?;
            if filled == 0 {
                self.stage = WriterStage::Finished;
                break;
            }
            let block = self.block.get(..filled).unwrap_or_default();
            out.extend_from_slice(&self.next_index.to_le_bytes());
            out.extend_from_slice(&WeakHash::of(block).value().to_le_bytes());
            out.extend_from_slice(&strong_hash(block).to_le_bytes());
            self.next_index += 1;
            self.input_read = self
                .input_read
                .saturating_add(u64::try_from(filled).unwrap_or(u64::MAX));
            read = read.saturating_add(u64::try_from(filled).unwrap_or(u64::MAX));
            if filled < self.block.len() {
                self.stage = WriterStage::Finished;
            } else if out.len() - start >= budget || read >= input_budget {
                return Ok(Progress::More);
            }
        }
        Ok(Progress::Done)
    }
}

// ---------------------------------------------------------------------------
// Signature: parsing
// ---------------------------------------------------------------------------

/// One block of a signature. The field order is the sort order: by weak hash,
/// then strong hash, then block index.
///
/// Sixteen bytes, the same as the separate `(weak, index)` pair and strong
/// hash a block took before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct BlockEntry {
    weak: u32,
    strong: u64,
    index: u32,
}

/// The result of looking a window up in a [`Signature`].
#[derive(Debug, Clone, Copy)]
struct Lookup {
    /// The block the window matches, if any.
    block: Option<u64>,
    /// How many bytes were strong-hashed to find out; zero when no block has
    /// the window's weak hash.
    hashed: usize,
}

/// A parsed signature: what the other side's file looks like, block by block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    block_size: u32,
    /// How many blocks the signed file has, duplicates included.
    blocks: u64,
    /// Every distinct `(weak, strong)` pair once, sorted. A lookup is a
    /// binary search, so the cost of one does not depend on how many blocks
    /// share a weak hash.
    entries: Vec<BlockEntry>,
}

impl Signature {
    /// The block size the signature was made with.
    #[must_use]
    pub const fn block_size(&self) -> u32 {
        self.block_size
    }

    /// How many blocks the signed file has. Compiled only for tests.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub const fn block_count(&self) -> u64 {
        self.blocks
    }

    /// The block whose weak hash is `weak` and whose strong hash is that of
    /// `window`. The strong hash is computed at most once, and only when some
    /// block has the weak hash.
    ///
    /// When several blocks share both hashes the entry kept is the one with
    /// the lowest index, which is the block a match copies: the same bytes
    /// either way, and the lowest keeps consecutive matches in a run.
    fn find(&self, weak: u32, window: &[u8]) -> Lookup {
        let first = self.entries.partition_point(|entry| entry.weak < weak);
        if self
            .entries
            .get(first)
            .is_none_or(|entry| entry.weak != weak)
        {
            return Lookup {
                block: None,
                hashed: 0,
            };
        }
        let strong = strong_hash(window);
        let at = self
            .entries
            .partition_point(|entry| (entry.weak, entry.strong) < (weak, strong));
        let block = self
            .entries
            .get(at)
            .filter(|entry| entry.weak == weak && entry.strong == strong)
            .map(|entry| u64::from(entry.index));
        Lookup {
            block,
            hashed: window.len(),
        }
    }
}

/// Accumulates a signature fed in pieces of any size.
pub struct SignatureParser {
    cap: u64,
    consumed: u64,
    block_size: Option<u32>,
    /// The record being assembled: the header, then each entry.
    record: Vec<u8>,
    entries: Vec<BlockEntry>,
}

impl std::fmt::Debug for SignatureParser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignatureParser")
            .field("cap", &self.cap)
            .field("consumed", &self.consumed)
            .field("block_size", &self.block_size)
            .field("record", &super::redacted::RedactedBytes(&self.record))
            .field("entries", &self.entries.len())
            .finish()
    }
}

impl Default for SignatureParser {
    fn default() -> Self {
        Self::new()
    }
}

impl SignatureParser {
    /// A parser that accepts [`MAX_FT_RSYNC_STREAM_BYTES`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_cap(MAX_FT_RSYNC_STREAM_BYTES)
    }

    /// A parser that accepts at most `cap` bytes.
    #[must_use]
    pub fn with_cap(cap: u64) -> Self {
        Self {
            cap,
            consumed: 0,
            block_size: None,
            record: Vec::with_capacity(SIGNATURE_ENTRY_LEN),
            entries: Vec::new(),
        }
    }

    /// Consume the next piece of the signature.
    ///
    /// # Errors
    ///
    /// [`RsyncError::TooLarge`] past the cap, [`RsyncError::BadHeader`] for an
    /// unusable header and [`RsyncError::BadEntry`] for an entry whose index
    /// is not its position.
    pub fn feed(&mut self, mut bytes: &[u8]) -> Result<(), RsyncError> {
        self.consumed = self.consumed.saturating_add(len_u64(bytes.len()));
        if self.consumed > self.cap {
            return Err(RsyncError::TooLarge);
        }
        while !bytes.is_empty() {
            let width = if self.block_size.is_none() {
                SIGNATURE_HEADER_LEN
            } else {
                SIGNATURE_ENTRY_LEN
            };
            let take = (width - self.record.len()).min(bytes.len());
            let (head, rest) = bytes.split_at(take);
            self.record.extend_from_slice(head);
            bytes = rest;
            if self.record.len() == width {
                self.complete_record()?;
                self.record.clear();
            }
        }
        Ok(())
    }

    /// Act on a whole header or entry in `record`.
    fn complete_record(&mut self) -> Result<(), RsyncError> {
        if self.block_size.is_none() {
            let types: [u8; 8] = array_at(&self.record, 0)?;
            let block_size = u32::from_le_bytes(array_at(&self.record, 8)?);
            if types != [0; 8] || !valid_block_size(block_size) {
                return Err(RsyncError::BadHeader);
            }
            self.block_size = Some(block_size);
            return Ok(());
        }
        let index = u64::from_le_bytes(array_at(&self.record, 0)?);
        let weak = u32::from_le_bytes(array_at(&self.record, 8)?);
        let strong = u64::from_le_bytes(array_at(&self.record, 12)?);
        if index != len_u64(self.entries.len()) {
            return Err(RsyncError::BadEntry);
        }
        let slot = u32::try_from(index).map_err(|_| RsyncError::TooLarge)?;
        self.entries.push(BlockEntry {
            weak,
            strong,
            index: slot,
        });
        Ok(())
    }

    /// The signature, once the stream has ended.
    ///
    /// # Errors
    ///
    /// [`RsyncError::Truncated`] if the header or an entry is incomplete.
    pub fn finish(mut self) -> Result<Signature, RsyncError> {
        let Some(block_size) = self.block_size else {
            return Err(RsyncError::Truncated);
        };
        if !self.record.is_empty() {
            return Err(RsyncError::Truncated);
        }
        let blocks = len_u64(self.entries.len());
        // Sorted with the index last, so of blocks sharing both hashes the
        // lowest comes first and is the one `dedup_by` keeps.
        self.entries.sort_unstable();
        self.entries.dedup_by(|later, earlier| {
            later.weak == earlier.weak && later.strong == earlier.strong
        });
        self.entries.shrink_to_fit();
        Ok(Signature {
            block_size,
            blocks,
            entries: self.entries,
        })
    }
}

// ---------------------------------------------------------------------------
// Delta: generating
// ---------------------------------------------------------------------------

/// Where a [`DeltaGenerator`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GeneratorStage {
    Scanning,
    Finished,
}

/// Whether the generator's reader has been read to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceState {
    Open,
    Drained,
}

/// Consecutive basis blocks waiting to be written as one operation.
#[derive(Debug, Clone, Copy)]
struct BlockRun {
    start: u64,
    /// Blocks after the first.
    extra: u32,
}

/// Produces the delta that turns the file `signature` describes into the
/// bytes of `source`, as a stream of operations.
///
/// A window of one block slides over the source a byte at a time with a
/// rolling weak hash; a weak match is confirmed with the strong hash. Bytes
/// that leave the window unmatched become literal `Data`. Memory is a block
/// size, a literal run and a read buffer, whatever the size of the file.
pub struct DeltaGenerator<R: Read> {
    signature: Signature,
    source: R,
    source_state: SourceState,
    read_buf: Vec<u8>,
    read_pos: usize,
    read_len: usize,
    block_size: usize,
    window: Vec<u8>,
    window_start: usize,
    weak: WeakHash,
    literal: Vec<u8>,
    run: Option<BlockRun>,
    digest: XxHash3_128,
    stage: GeneratorStage,
    /// Bytes of the source read so far.
    input_read: u64,
    /// Source bytes examined plus bytes strong-hashed so far.
    work_done: u64,
}

impl<R: Read> DeltaGenerator<R> {
    /// A generator that reads `source` against `signature`.
    ///
    /// # Errors
    ///
    /// [`RsyncError::BadHeader`] if the signature's block size does not fit.
    pub fn new(signature: Signature, source: R) -> Result<Self, RsyncError> {
        let block_size =
            usize::try_from(signature.block_size()).map_err(|_| RsyncError::BadHeader)?;
        Ok(Self {
            signature,
            source,
            source_state: SourceState::Open,
            read_buf: vec![0; READ_BUFFER_LEN],
            read_pos: 0,
            read_len: 0,
            block_size,
            window: Vec::with_capacity(block_size.saturating_mul(2)),
            window_start: 0,
            weak: WeakHash::default(),
            literal: Vec::new(),
            run: None,
            digest: XxHash3_128::new(),
            stage: GeneratorStage::Scanning,
            input_read: 0,
            work_done: 0,
        })
    }

    /// How many bytes of the source have been read and hashed so far.
    ///
    /// Compiled only for tests: sessions pace on [`Self::work_done`].
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub const fn input_read(&self) -> u64 {
        self.input_read
    }

    /// How much work the generator has done so far: source bytes examined
    /// plus bytes strong-hashed. Unlike [`Self::input_read`] it grows even
    /// when a signature makes every window cost a block hash and the source
    /// barely advances, so a caller pacing itself on it is bounded in the
    /// work it does, not only in the input it reads.
    #[must_use]
    pub const fn work_done(&self) -> u64 {
        self.work_done
    }

    /// Append operations to `out` until at least `budget` bytes were added,
    /// 128 KiB of source were examined or hashed, or the source ends. Always
    /// makes progress.
    ///
    /// # Errors
    ///
    /// [`RsyncError::Io`] if the source fails.
    pub fn fill(&mut self, out: &mut Vec<u8>, budget: usize) -> Result<Progress, RsyncError> {
        let start = out.len();
        let mut work = 0usize;
        while self.stage == GeneratorStage::Scanning {
            let stepped = self.step(out)?;
            work = work.saturating_add(stepped);
            self.work_done = self.work_done.saturating_add(len_u64(stepped));
            if out.len() - start >= budget || work >= MAX_WORK_PER_FILL {
                break;
            }
        }
        Ok(match self.stage {
            GeneratorStage::Scanning => Progress::More,
            GeneratorStage::Finished => Progress::Done,
        })
    }

    /// The next source byte, reading more when the buffer is empty.
    fn next_byte(&mut self) -> Result<Option<u8>, RsyncError> {
        if self.read_pos >= self.read_len {
            if self.source_state == SourceState::Drained {
                return Ok(None);
            }
            let n = loop {
                match self.source.read(&mut self.read_buf) {
                    Ok(n) => break n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(RsyncError::Io(e.kind())),
                }
            };
            if n == 0 {
                self.source_state = SourceState::Drained;
                return Ok(None);
            }
            self.digest
                .write(self.read_buf.get(..n).unwrap_or_default());
            self.read_pos = 0;
            self.read_len = n;
            self.input_read = self.input_read.saturating_add(len_u64(n));
        }
        let byte = self.read_buf.get(self.read_pos).copied();
        self.read_pos += 1;
        Ok(byte)
    }

    /// The bytes currently in the window.
    fn window_bytes(&self) -> &[u8] {
        self.window.get(self.window_start..).unwrap_or_default()
    }

    /// One unit of work: refill the window, then either emit a matched block
    /// or move one byte out of the window into the literal run. The work it
    /// did, at least one: the source bytes it consumed plus the bytes it
    /// strong-hashed.
    fn step(&mut self, out: &mut Vec<u8>) -> Result<usize, RsyncError> {
        let mut consumed = 1usize;
        while self.window_bytes().len() < self.block_size {
            let Some(byte) = self.next_byte()? else { break };
            self.window.push(byte);
            self.weak.push_back(byte);
            consumed += 1;
        }
        if self.window_bytes().is_empty() {
            self.finish_scan(out);
            return Ok(consumed);
        }
        let found = self.signature.find(self.weak.value(), self.window_bytes());
        consumed = consumed.saturating_add(found.hashed);
        if let Some(index) = found.block {
            self.emit_block(index, out);
            self.window.clear();
            self.window_start = 0;
            self.weak = WeakHash::default();
            return Ok(consumed);
        }
        if let Some(&gone) = self.window.get(self.window_start) {
            self.window_start += 1;
            self.weak.pop_front(gone);
            self.literal.push(gone);
            if self.literal.len() >= MAX_DATA_RUN {
                self.flush_literal(out);
            }
        }
        if self.window_start >= self.block_size {
            self.window.drain(..self.window_start);
            self.window_start = 0;
        }
        Ok(consumed)
    }

    /// Record that the window matched basis block `index`.
    fn emit_block(&mut self, index: u64, out: &mut Vec<u8>) {
        if !self.literal.is_empty() {
            self.flush_literal(out);
        }
        if let Some(run) = &mut self.run
            && run.start + u64::from(run.extra) + 1 == index
            && run.extra < u32::MAX
        {
            run.extra += 1;
            return;
        }
        self.flush_run(out);
        self.run = Some(BlockRun {
            start: index,
            extra: 0,
        });
    }

    /// Write the pending run of blocks as `Block` or `BlockRange`.
    fn flush_run(&mut self, out: &mut Vec<u8>) {
        let Some(run) = self.run.take() else { return };
        if run.extra == 0 {
            out.push(OP_BLOCK);
            out.extend_from_slice(&run.start.to_le_bytes());
        } else {
            out.push(OP_BLOCK_RANGE);
            out.extend_from_slice(&run.start.to_le_bytes());
            out.extend_from_slice(&run.extra.to_le_bytes());
        }
    }

    /// Write the pending literal bytes as one `Data` operation, after any
    /// pending run so the operations keep the source's order.
    fn flush_literal(&mut self, out: &mut Vec<u8>) {
        self.flush_run(out);
        if self.literal.is_empty() {
            return;
        }
        // A literal run is at most `MAX_DATA_RUN` bytes, far below `u32::MAX`.
        let len = u32::try_from(self.literal.len()).unwrap_or(u32::MAX);
        out.push(OP_DATA);
        out.extend_from_slice(&len.to_le_bytes());
        out.append(&mut self.literal);
    }

    /// The source is exhausted: write what is pending and the closing `Hash`.
    fn finish_scan(&mut self, out: &mut Vec<u8>) {
        self.flush_literal(out);
        self.flush_run(out);
        out.push(OP_HASH);
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(&self.digest.finish_128().to_be_bytes());
        self.stage = GeneratorStage::Finished;
    }
}

// ---------------------------------------------------------------------------
// Delta: applying
// ---------------------------------------------------------------------------

/// Random access to the blocks of the file a delta is applied to.
pub trait BlockSource {
    /// Read block `index` into `buf`, whose length is the block size, and
    /// return how many bytes the block has (fewer for the last block of the
    /// file, none past its end).
    ///
    /// # Errors
    ///
    /// [`RsyncError::Io`] if the file cannot be read.
    fn read_block(&mut self, index: u64, buf: &mut [u8]) -> Result<usize, RsyncError>;
}

impl<T: Read + Seek> BlockSource for T {
    fn read_block(&mut self, index: u64, buf: &mut [u8]) -> Result<usize, RsyncError> {
        let offset = index
            .checked_mul(len_u64(buf.len()))
            .ok_or(RsyncError::BlockOutOfRange)?;
        self.seek(SeekFrom::Start(offset))
            .map_err(|e| RsyncError::Io(e.kind()))?;
        read_full(self, buf)
    }
}

/// What the fixed-size part of an operation, once complete, means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpKind {
    Block,
    Data,
    HashLength,
    BlockRange,
}

impl OpKind {
    /// The bytes that follow the type byte before the operation can act.
    const fn header_len(self) -> usize {
        match self {
            Self::Block => 8,
            Self::Data => 4,
            Self::HashLength => 2,
            Self::BlockRange => 12,
        }
    }
}

/// Where a [`DeltaApplier`] is in the delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApplyStage {
    /// Expecting an operation's type byte.
    Op,
    /// Collecting the fixed fields of an operation.
    Header(OpKind),
    /// Streaming the payload of a `Data` operation.
    Payload { remaining: u64 },
    /// Collecting the digest of the `Hash` operation.
    Digest,
    /// Copying basis blocks: `remaining` blocks from `next`.
    Copy { next: u64, remaining: u64 },
    /// The `Hash` matched; nothing more may follow.
    Complete,
}

/// Whether a copy from the basis is still waiting after a [`DeltaApplier::feed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyProgress {
    /// Nothing is waiting.
    Idle,
    /// A block copy was paused at its work limit; call `feed` again, with the
    /// unconsumed bytes if any.
    Pending,
}

/// The result of one [`DeltaApplier::feed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fed {
    /// How many bytes of the piece were used; the rest must be fed again.
    pub consumed: usize,
    /// Whether a block copy is paused.
    pub copy: CopyProgress,
}

/// Applies a delta, fed in pieces of any size, to a basis file.
///
/// Literal data and copied blocks are handed to a sink as they arrive, so no
/// payload is buffered; a running XXH3-128 of the output is checked against
/// the delta's `Hash` operation.
pub struct DeltaApplier {
    block_count: u64,
    basis_len: u64,
    copy_allowance: u64,
    /// Bytes copied from the basis so far.
    copied: u64,
    /// Bytes of `Data` payload written so far.
    literal: u64,
    stage: ApplyStage,
    /// The fixed fields of the operation being read.
    head: Vec<u8>,
    block: Vec<u8>,
    digest: XxHash3_128,
    output_len: u64,
}

impl DeltaApplier {
    /// An applier for a basis of `basis_len` bytes divided into blocks of
    /// `block_size`.
    ///
    /// # Errors
    ///
    /// [`RsyncError::BadHeader`] if `block_size` is outside
    /// `1..=MAX_RSYNC_BLOCK_SIZE`.
    pub fn new(basis_len: u64, block_size: u32) -> Result<Self, RsyncError> {
        Self::with_copy_allowance(basis_len, block_size, FT_RSYNC_COPY_ALLOWANCE)
    }

    /// Like [`DeltaApplier::new`], with `copy_allowance` in place of
    /// [`FT_RSYNC_COPY_ALLOWANCE`].
    ///
    /// # Errors
    ///
    /// [`RsyncError::BadHeader`] if `block_size` is outside
    /// `1..=MAX_RSYNC_BLOCK_SIZE`.
    pub fn with_copy_allowance(
        basis_len: u64,
        block_size: u32,
        copy_allowance: u64,
    ) -> Result<Self, RsyncError> {
        if !valid_block_size(block_size) {
            return Err(RsyncError::BadHeader);
        }
        let len = usize::try_from(block_size).map_err(|_| RsyncError::BadHeader)?;
        Ok(Self {
            block_count: basis_len.div_ceil(u64::from(block_size)),
            basis_len,
            copy_allowance,
            copied: 0,
            literal: 0,
            stage: ApplyStage::Op,
            head: Vec::with_capacity(DIGEST_LEN),
            block: vec![0; len],
            digest: XxHash3_128::new(),
            output_len: 0,
        })
    }

    /// Consume the next piece of the delta, writing output to `sink` and
    /// reading blocks from `basis`.
    ///
    /// Stops early, reporting how much it used, when a block copy reaches its
    /// work limit; the caller feeds the remainder (an empty piece resumes a
    /// paused copy).
    ///
    /// # Errors
    ///
    /// Any [`RsyncError`] the delta earns: a malformed or out-of-range
    /// operation, an over-large stream, a `Hash` that does not match, or bytes
    /// after the `Hash`. After an error the applier must be discarded.
    pub fn feed<B, S>(
        &mut self,
        bytes: &[u8],
        basis: &mut B,
        sink: &mut S,
    ) -> Result<Fed, RsyncError>
    where
        B: BlockSource,
        S: FnMut(&[u8]) -> Result<(), RsyncError>,
    {
        let mut input = bytes;
        let mut copied = 0usize;
        loop {
            if let ApplyStage::Copy { next, remaining } = self.stage {
                if copied >= MAX_COPY_PER_FEED {
                    return Ok(Fed {
                        consumed: bytes.len() - input.len(),
                        copy: CopyProgress::Pending,
                    });
                }
                copied = copied.saturating_add(self.copy_one(next, remaining, basis, sink)?);
                continue;
            }
            let Some((&first, rest)) = input.split_first() else {
                return Ok(Fed {
                    consumed: bytes.len(),
                    copy: CopyProgress::Idle,
                });
            };
            match self.stage {
                ApplyStage::Complete => return Err(RsyncError::BadOp),
                ApplyStage::Op => {
                    input = rest;
                    self.head.clear();
                    self.stage = ApplyStage::Header(match first {
                        OP_BLOCK => OpKind::Block,
                        OP_DATA => OpKind::Data,
                        OP_HASH => OpKind::HashLength,
                        OP_BLOCK_RANGE => OpKind::BlockRange,
                        _ => return Err(RsyncError::BadOp),
                    });
                }
                ApplyStage::Header(kind) => {
                    input = self.collect(input, kind.header_len());
                    if self.head.len() == kind.header_len() {
                        self.complete_header(kind)?;
                    }
                }
                ApplyStage::Digest => {
                    input = self.collect(input, DIGEST_LEN);
                    if self.head.len() == DIGEST_LEN {
                        if self.digest.finish_128().to_be_bytes().as_slice() != self.head {
                            return Err(RsyncError::HashMismatch);
                        }
                        self.stage = ApplyStage::Complete;
                    }
                }
                ApplyStage::Payload { remaining } => {
                    let take = usize::try_from(remaining)
                        .unwrap_or(usize::MAX)
                        .min(input.len());
                    let (payload, rest) = input.split_at(take);
                    self.emit(payload, sink)?;
                    self.literal = self.literal.saturating_add(len_u64(take));
                    input = rest;
                    let left = remaining - len_u64(take);
                    self.stage = if left == 0 {
                        ApplyStage::Op
                    } else {
                        ApplyStage::Payload { remaining: left }
                    };
                }
                ApplyStage::Copy { .. } => {}
            }
        }
    }

    /// How many bytes the applier has written so far: copied from the basis
    /// plus the literal payload.
    ///
    /// Compiled only for tests: it is the work the send session counts.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub const fn written(&self) -> u64 {
        self.copied.saturating_add(self.literal)
    }

    /// Feed `bytes` completely, resuming paused copies, for a caller that does
    /// not pace its work.
    ///
    /// # Errors
    ///
    /// As [`DeltaApplier::feed`].
    ///
    /// Compiled only for tests: the session feeds in bounded steps with
    /// [`Self::feed`].
    #[cfg(any(test, feature = "test-utils"))]
    pub fn feed_all<B, S>(
        &mut self,
        bytes: &[u8],
        basis: &mut B,
        sink: &mut S,
    ) -> Result<(), RsyncError>
    where
        B: BlockSource,
        S: FnMut(&[u8]) -> Result<(), RsyncError>,
    {
        let mut rest = bytes;
        loop {
            let fed = self.feed(rest, basis, sink)?;
            rest = rest.get(fed.consumed..).unwrap_or_default();
            if rest.is_empty() && fed.copy == CopyProgress::Idle {
                return Ok(());
            }
        }
    }

    /// End the delta; the length of the output.
    ///
    /// # Errors
    ///
    /// [`RsyncError::Truncated`] in the middle of an operation or a paused
    /// copy, [`RsyncError::MissingHash`] if the delta ended between
    /// operations without its `Hash`.
    pub fn finish(self) -> Result<u64, RsyncError> {
        match self.stage {
            ApplyStage::Complete => Ok(self.output_len),
            ApplyStage::Op => Err(RsyncError::MissingHash),
            _ => Err(RsyncError::Truncated),
        }
    }

    /// Move bytes from `input` into `head` until it holds `want`; the rest of
    /// `input`.
    fn collect<'a>(&mut self, input: &'a [u8], want: usize) -> &'a [u8] {
        let take = (want - self.head.len()).min(input.len());
        let (piece, rest) = input.split_at(take);
        self.head.extend_from_slice(piece);
        rest
    }

    /// The most bytes the delta may copy from the basis, given the literal
    /// data received so far.
    const fn copy_limit(&self) -> u64 {
        self.basis_len
            .saturating_mul(FT_RSYNC_COPY_BASIS_MULTIPLE)
            .saturating_add(self.copy_allowance)
            .saturating_add(self.literal)
    }

    /// Write output and fold it into the running digest.
    fn emit<S>(&mut self, bytes: &[u8], sink: &mut S) -> Result<(), RsyncError>
    where
        S: FnMut(&[u8]) -> Result<(), RsyncError>,
    {
        sink(bytes)?;
        self.digest.write(bytes);
        self.output_len = self.output_len.saturating_add(len_u64(bytes.len()));
        Ok(())
    }

    /// Act on an operation whose fixed fields are in `head`.
    fn complete_header(&mut self, kind: OpKind) -> Result<(), RsyncError> {
        match kind {
            OpKind::Block => {
                let index = u64::from_le_bytes(array_at(&self.head, 0)?);
                self.start_copy(index, 0)?;
            }
            OpKind::BlockRange => {
                let start = u64::from_le_bytes(array_at(&self.head, 0)?);
                let extra = u32::from_le_bytes(array_at(&self.head, 8)?);
                self.start_copy(start, u64::from(extra))?;
            }
            OpKind::Data => {
                let len = u64::from(u32::from_le_bytes(array_at(&self.head, 0)?));
                self.stage = if len == 0 {
                    ApplyStage::Op
                } else {
                    ApplyStage::Payload { remaining: len }
                };
            }
            OpKind::HashLength => {
                if usize::from(u16::from_le_bytes(array_at(&self.head, 0)?)) != DIGEST_LEN {
                    return Err(RsyncError::BadOp);
                }
                self.head.clear();
                self.stage = ApplyStage::Digest;
            }
        }
        Ok(())
    }

    /// Begin copying `extra + 1` blocks from `start`, after checking the whole
    /// range names blocks of the basis.
    fn start_copy(&mut self, start: u64, extra: u64) -> Result<(), RsyncError> {
        let last = start
            .checked_add(extra)
            .ok_or(RsyncError::BlockOutOfRange)?;
        if last >= self.block_count {
            return Err(RsyncError::BlockOutOfRange);
        }
        self.stage = ApplyStage::Copy {
            next: start,
            remaining: extra + 1,
        };
        Ok(())
    }

    /// Copy block `next` of the pending copy; the bytes written.
    fn copy_one<B, S>(
        &mut self,
        next: u64,
        remaining: u64,
        basis: &mut B,
        sink: &mut S,
    ) -> Result<usize, RsyncError>
    where
        B: BlockSource,
        S: FnMut(&[u8]) -> Result<(), RsyncError>,
    {
        // The copy counts its whole length, so refuse one that would cross
        // the limit rather than write part of it.
        let offset = next.saturating_mul(len_u64(self.block.len()));
        let expected = self
            .basis_len
            .saturating_sub(offset)
            .min(len_u64(self.block.len()));
        if self.copied.saturating_add(expected) > self.copy_limit() {
            return Err(RsyncError::OutputTooLarge);
        }
        let mut block = std::mem::take(&mut self.block);
        let result = basis.read_block(next, &mut block).and_then(|n| {
            let data = block.get(..n).unwrap_or_default();
            self.emit(data, sink).map(|()| n)
        });
        self.block = block;
        let written = result?;
        self.copied = self.copied.saturating_add(len_u64(written));
        self.stage = if remaining <= 1 {
            ApplyStage::Op
        } else {
            ApplyStage::Copy {
                next: next + 1,
                remaining: remaining - 1,
            }
        };
        Ok(written.max(MIN_COPY_COST))
    }
}

/// Whether a [`PendingDelta`] has been used up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeltaStep {
    /// Work is left: step again.
    More,
    /// Every byte of the piece is applied and no block copy is paused.
    Done,
}

/// One piece of a delta that is applied a bounded step at a time.
///
/// [`DeltaApplier::feed`] stops after about a megabyte of copying and says how
/// much of its input it used. A caller that must not spend more than that at
/// once keeps the piece here and calls [`Self::step`] again later, so the
/// unused bytes are fed again and a paused copy resumes.
pub struct PendingDelta {
    bytes: Vec<u8>,
    /// How many bytes of `bytes` the applier has used.
    used: usize,
}

impl std::fmt::Debug for PendingDelta {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingDelta")
            .field("bytes", &super::redacted::RedactedBytes(&self.bytes))
            .field("used", &self.used)
            .finish()
    }
}

impl PendingDelta {
    /// A piece that has not been applied at all.
    #[must_use]
    pub const fn new(bytes: Vec<u8>) -> Self {
        Self { bytes, used: 0 }
    }

    /// Feed `applier` once with what is left of the piece.
    ///
    /// # Errors
    ///
    /// As [`DeltaApplier::feed`]. After an error the applier and the piece must
    /// be discarded.
    pub fn step<B, S>(
        &mut self,
        applier: &mut DeltaApplier,
        basis: &mut B,
        sink: &mut S,
    ) -> Result<DeltaStep, RsyncError>
    where
        B: BlockSource,
        S: FnMut(&[u8]) -> Result<(), RsyncError>,
    {
        let rest = self.bytes.get(self.used..).unwrap_or_default();
        let fed = applier.feed(rest, basis, sink)?;
        self.used = self.used.saturating_add(fed.consumed).min(self.bytes.len());
        if self.used == self.bytes.len() && fed.copy == CopyProgress::Idle {
            Ok(DeltaStep::Done)
        } else {
            Ok(DeltaStep::More)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use proptest::prelude::*;

    use super::*;

    /// The weak hash from its definition, in wide integers.
    fn weak_direct(block: &[u8]) -> u32 {
        let len = u64::try_from(block.len()).unwrap();
        let mut a = 0u64;
        let mut b = 0u64;
        for (i, &byte) in block.iter().enumerate() {
            a += u64::from(byte);
            b += (len - u64::try_from(i).unwrap()) * u64::from(byte);
        }
        u32::try_from((a % 65536) + 65536 * (b % 65536)).unwrap()
    }

    /// A reproducible byte pattern that does not repeat within a block.
    fn pattern(len: usize, seed: u32) -> Vec<u8> {
        let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(12345);
        (0..len)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                u8::try_from(state >> 24).unwrap()
            })
            .collect()
    }

    fn signature_of(basis: &[u8], block_size: u32, budget: usize) -> Vec<u8> {
        let mut writer = SignatureWriter::new(Cursor::new(basis.to_vec()), block_size).unwrap();
        let mut out = Vec::new();
        while writer.fill(&mut out, budget).unwrap() == Progress::More {}
        out
    }

    fn parse_signature(bytes: &[u8], piece: usize) -> Result<Signature, RsyncError> {
        let mut parser = SignatureParser::new();
        for chunk in bytes.chunks(piece) {
            parser.feed(chunk)?;
        }
        parser.finish()
    }

    fn delta_of(signature: Signature, source: &[u8], budget: usize) -> Vec<u8> {
        let mut generator = DeltaGenerator::new(signature, Cursor::new(source.to_vec())).unwrap();
        let mut out = Vec::new();
        while generator.fill(&mut out, budget).unwrap() == Progress::More {}
        out
    }

    /// Apply `delta` to `basis` in pieces of `piece` bytes.
    fn apply(
        basis: &[u8],
        block_size: u32,
        delta: &[u8],
        piece: usize,
    ) -> Result<Vec<u8>, RsyncError> {
        let mut applier = DeltaApplier::new(len_u64(basis.len()), block_size)?;
        let mut source = Cursor::new(basis.to_vec());
        let mut out = Vec::new();
        for chunk in delta.chunks(piece) {
            applier.feed_all(chunk, &mut source, &mut |b: &[u8]| {
                out.extend_from_slice(b);
                Ok(())
            })?;
        }
        let length = applier.finish()?;
        assert_eq!(length, len_u64(out.len()));
        Ok(out)
    }

    fn round_trip(basis: &[u8], source: &[u8], block_size: u32) -> Vec<u8> {
        let sig = parse_signature(&signature_of(basis, block_size, 64), 7).unwrap();
        let delta = delta_of(sig, source, 33);
        let out = apply(basis, block_size, &delta, 5).unwrap();
        assert_eq!(out, source, "block size {block_size}");
        delta
    }

    fn header(types: [u16; 4], block_size: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        for t in types {
            bytes.extend_from_slice(&t.to_le_bytes());
        }
        bytes.extend_from_slice(&block_size.to_le_bytes());
        bytes
    }

    fn entry(index: u64, weak: u32, strong: u64) -> Vec<u8> {
        let mut bytes = index.to_le_bytes().to_vec();
        bytes.extend_from_slice(&weak.to_le_bytes());
        bytes.extend_from_slice(&strong.to_le_bytes());
        bytes
    }

    #[test]
    fn header_accepts_valid_block_sizes() {
        for size in [1, 6144, MAX_RSYNC_BLOCK_SIZE] {
            let sig = parse_signature(&header([0; 4], size), 3).unwrap();
            assert_eq!(sig.block_size(), size);
            assert_eq!(sig.block_count(), 0);
        }
    }

    #[test]
    fn header_rejects_each_non_zero_type_field() {
        for field in 0..4 {
            let mut types = [0u16; 4];
            types[field] = 1;
            assert_eq!(
                parse_signature(&header(types, 16), 12).unwrap_err(),
                RsyncError::BadHeader,
                "field {field}"
            );
        }
    }

    #[test]
    fn header_rejects_unusable_block_sizes() {
        for size in [0, MAX_RSYNC_BLOCK_SIZE + 1, u32::MAX] {
            assert_eq!(
                parse_signature(&header([0; 4], size), 12).unwrap_err(),
                RsyncError::BadHeader,
                "size {size}"
            );
        }
    }

    #[test]
    fn writer_and_applier_reject_unusable_block_sizes() {
        assert!(SignatureWriter::new(Cursor::new(Vec::new()), 0).is_err());
        assert!(SignatureWriter::new(Cursor::new(Vec::new()), MAX_RSYNC_BLOCK_SIZE + 1).is_err());
        assert!(DeltaApplier::new(1, 0).is_err());
        assert!(DeltaApplier::new(1, MAX_RSYNC_BLOCK_SIZE + 1).is_err());
    }

    #[test]
    fn signature_must_be_complete() {
        assert_eq!(
            parse_signature(&[], 1).unwrap_err(),
            RsyncError::Truncated,
            "no header"
        );
        assert_eq!(
            parse_signature(&header([0; 4], 8)[..11], 4).unwrap_err(),
            RsyncError::Truncated
        );
        let mut bytes = header([0; 4], 8);
        bytes.extend_from_slice(&entry(0, 1, 2)[..19]);
        assert_eq!(
            parse_signature(&bytes, 6).unwrap_err(),
            RsyncError::Truncated
        );
    }

    #[test]
    fn signature_entry_index_must_be_its_position() {
        let mut bytes = header([0; 4], 8);
        bytes.extend_from_slice(&entry(1, 1, 2));
        assert_eq!(
            parse_signature(&bytes, 20).unwrap_err(),
            RsyncError::BadEntry
        );

        let mut bytes = header([0; 4], 8);
        bytes.extend_from_slice(&entry(0, 1, 2));
        bytes.extend_from_slice(&entry(0, 1, 2));
        assert_eq!(
            parse_signature(&bytes, 20).unwrap_err(),
            RsyncError::BadEntry
        );
    }

    #[test]
    fn a_signature_is_charged_the_memory_its_entries_can_occupy() {
        // A parsed entry is 16 bytes and the vector may hold twice that, so
        // each 20 bytes of stream cost 32.
        assert_eq!(std::mem::size_of::<BlockEntry>(), 16);
        assert_eq!(signature_charge(0), 0);
        assert_eq!(signature_charge(20), 32);
        assert_eq!(signature_charge(40), 64);
        assert_eq!(signature_charge(1), 2, "a part of an entry rounds up");
        assert_eq!(signature_charge(30), 48);
        assert_eq!(
            signature_charge(MAX_FT_RSYNC_STREAM_BYTES),
            107_374_183,
            "64 MiB of stream is ceil(67,108,864 * 32 / 20), 1.6 times that, in budget"
        );
        assert_eq!(
            signature_charge(u64::MAX),
            u64::MAX.div_ceil(20),
            "the product saturates and the charge stays finite"
        );
    }

    #[test]
    fn signature_over_the_cap_is_too_large() {
        let mut bytes = header([0; 4], 8);
        bytes.extend_from_slice(&entry(0, 1, 2));
        let mut at_cap = SignatureParser::with_cap(32);
        at_cap.feed(&bytes).unwrap();
        assert!(at_cap.finish().is_ok());

        let mut over = SignatureParser::with_cap(31);
        assert_eq!(over.feed(&bytes).unwrap_err(), RsyncError::TooLarge);
    }

    #[test]
    fn many_blocks_sharing_one_weak_hash_cost_one_lookup_each() {
        const ENTRIES: u64 = 200_000;
        let weak_of_space = WeakHash::of(b" ").value();
        let absent = strong_hash(b" ");
        let mut bytes = header([0; 4], 1);
        for i in 0..ENTRIES {
            // None of these is the strong hash of a space.
            bytes.extend_from_slice(&entry(i, weak_of_space, absent ^ (i + 1)));
        }
        let sig = parse_signature(&bytes, 4096).unwrap();
        assert_eq!(sig.block_count(), ENTRIES);

        let source = vec![b' '; 4096];
        let mut generator = DeltaGenerator::new(sig, Cursor::new(source)).unwrap();
        let mut out = Vec::new();
        let progress = generator.fill(&mut out, usize::MAX).unwrap();
        assert_eq!(progress, Progress::Done);
        assert_eq!(generator.input_read(), 4096);
        // Each of the 4096 positions costs its step, the byte it reads and at
        // most one strong hash of the one-byte window, however many entries
        // share the weak value; the closing step costs one more. Walking every
        // candidate would count `ENTRIES` hashes per position.
        assert!(
            generator.work_done() <= 4096 * 3 + 1,
            "{}",
            generator.work_done()
        );
    }

    #[test]
    fn hashing_work_bounds_one_fill() {
        let block = usize::try_from(MAX_RSYNC_BLOCK_SIZE).unwrap();
        let wrong = strong_hash(&vec![0; block]).wrapping_add(1);
        let mut bytes = header([0; 4], MAX_RSYNC_BLOCK_SIZE);
        bytes.extend_from_slice(&entry(0, 0, wrong));
        let sig = parse_signature(&bytes, 4096).unwrap();

        let source = vec![0u8; block * 8];
        let mut generator = DeltaGenerator::new(sig, Cursor::new(source)).unwrap();
        let mut out = Vec::new();

        // Filling the window is a block of work and hashing it another.
        assert_eq!(
            generator.fill(&mut out, usize::MAX).unwrap(),
            Progress::More
        );
        assert_eq!(generator.input_read(), u64::from(MAX_RSYNC_BLOCK_SIZE));
        assert_eq!(generator.literal.len(), 1, "one step");

        // From here every step hashes a whole block and so ends the call.
        assert_eq!(
            generator.fill(&mut out, usize::MAX).unwrap(),
            Progress::More
        );
        assert_eq!(generator.literal.len(), 2, "one step");
        assert!(
            generator.input_read() <= u64::from(MAX_RSYNC_BLOCK_SIZE) + len_u64(READ_BUFFER_LEN)
        );
    }

    #[test]
    fn a_window_matching_duplicate_blocks_copies_the_lowest() {
        let basis = b"abcdwxyzabcdabcd";
        let sig = parse_signature(&signature_of(basis, 4, 64), 7).unwrap();
        assert_eq!(sig.block_count(), 4, "duplicates still count as blocks");
        assert_eq!(sig.entries.len(), 2, "one entry per distinct block");

        let delta = delta_of(sig, b"abcd", 64);
        let mut expected = vec![OP_BLOCK];
        expected.extend_from_slice(&0u64.to_le_bytes());
        assert_eq!(&delta[..expected.len()], expected.as_slice());
        assert_eq!(apply(basis, 4, &delta, 5).unwrap(), b"abcd");
    }

    #[test]
    fn weak_hash_matches_its_definition() {
        // a = 1 + 2 + 3, b = 3*1 + 2*2 + 1*3.
        assert_eq!(WeakHash::of(&[1, 2, 3]).value(), 6 + 65536 * 10);
        assert_eq!(WeakHash::of(&[]).value(), 0);
        let data = pattern(3000, 1);
        for len in [1, 2, 7, 255, 256, 1000, 3000] {
            let block = &data[..len];
            assert_eq!(WeakHash::of(block).value(), weak_direct(block), "len {len}");
        }
        // Sums that wrap past 16 bits.
        assert_eq!(
            WeakHash::of(&[255; 4000]).value(),
            weak_direct(&[255; 4000])
        );
    }

    #[test]
    fn rolled_weak_hash_equals_direct_hash_at_every_offset() {
        let data = pattern(600, 2);
        for window in [1usize, 2, 5, 64, 599] {
            let mut rolled = WeakHash::of(&data[..window]);
            for offset in 0..=data.len() - window {
                assert_eq!(
                    rolled.value(),
                    weak_direct(&data[offset..offset + window]),
                    "window {window} offset {offset}"
                );
                if let Some(&incoming) = data.get(offset + window) {
                    rolled.pop_front(data[offset]);
                    rolled.push_back(incoming);
                }
            }
            // Shrinking at the end hashes each shorter tail over its own length.
            for offset in data.len() - window..data.len() {
                assert_eq!(
                    rolled.value(),
                    weak_direct(&data[offset..]),
                    "tail {offset}"
                );
                rolled.pop_front(data[offset]);
            }
            assert_eq!(rolled.value(), 0);
        }
    }

    #[test]
    fn strong_hash_is_xxh3_64_seed_zero() {
        assert_eq!(strong_hash(b""), 0x2d06_8005_38d3_94c2);
        assert_eq!(
            strong_hash(b"abc"),
            XxHash3_64::oneshot_with_seed(0, b"abc")
        );
        let sig = signature_of(b"hello", 8, 100);
        assert_eq!(
            &sig[SIGNATURE_HEADER_LEN + 12..],
            &strong_hash(b"hello").to_le_bytes()
        );
        assert_eq!(
            &sig[SIGNATURE_HEADER_LEN + 8..SIGNATURE_HEADER_LEN + 12],
            &weak_direct(b"hello").to_le_bytes()
        );
    }

    #[test]
    fn signature_layout_is_header_then_entries() {
        let basis = pattern(40, 3);
        let sig = signature_of(&basis, 16, 1);
        assert_eq!(&sig[..12], header([0; 4], 16).as_slice());
        assert_eq!(sig.len(), 12 + 3 * 20);
        assert_eq!(&sig[12..20], &0u64.to_le_bytes());
        assert_eq!(&sig[32..40], &1u64.to_le_bytes());
        assert_eq!(&sig[52..60], &2u64.to_le_bytes());
        // The short last block is hashed over its own length.
        assert_eq!(&sig[60..64], &weak_direct(&basis[32..]).to_le_bytes());
    }

    #[test]
    fn writer_respects_the_budget_in_whole_entries() {
        let basis = pattern(100, 4);
        let mut writer = SignatureWriter::new(Cursor::new(basis), 10).unwrap();
        let mut out = Vec::new();
        assert_eq!(writer.fill(&mut out, 0).unwrap(), Progress::More);
        assert_eq!(out.len(), 12 + 20, "the header and one entry");
        let before = out.len();
        assert_eq!(writer.fill(&mut out, 45).unwrap(), Progress::More);
        assert_eq!(out.len() - before, 60, "three whole entries cover 45 bytes");
        while writer.fill(&mut out, 1000).unwrap() == Progress::More {}
        assert_eq!(out.len(), 12 + 10 * 20);
        assert_eq!(writer.fill(&mut out, 1000).unwrap(), Progress::Done);
        assert_eq!(out.len(), 12 + 10 * 20);
    }

    #[test]
    fn digest_is_big_endian_canonical_xxh3_128() {
        let delta = round_trip(b"", b"", 8);
        let mut expected = vec![OP_HASH, 16, 0];
        expected.extend_from_slice(&[
            0x99, 0xaa, 0x06, 0xd3, 0x01, 0x47, 0x98, 0xd8, 0x60, 0x01, 0xc3, 0x24, 0x46, 0x8d,
            0x49, 0x7f,
        ]);
        assert_eq!(delta, expected, "XXH3-128 of nothing, high half first");

        let delta = round_trip(b"", b"hello", 8);
        let digest = XxHash3_128::oneshot(b"hello");
        assert_eq!(&delta[delta.len() - 16..], &digest.to_be_bytes());
        assert_eq!(delta[delta.len() - 16], digest.to_be_bytes()[0]);
        let high = u64::try_from(digest >> 64).unwrap();
        assert_eq!(delta[delta.len() - 16..][..8], high.to_be_bytes());
    }

    #[test]
    fn round_trips_identical_files_as_one_range() {
        let basis = pattern(1000, 5);
        let delta = round_trip(&basis, &basis, 100);
        // BlockRange(0, 9) then Hash.
        assert_eq!(delta[0], OP_BLOCK_RANGE);
        assert_eq!(&delta[1..9], &0u64.to_le_bytes());
        assert_eq!(&delta[9..13], &9u32.to_le_bytes());
        assert_eq!(delta[13], OP_HASH);
        assert_eq!(delta.len(), 13 + 3 + 16);
    }

    #[test]
    fn round_trips_a_single_matching_block_as_block() {
        let basis = pattern(300, 6);
        let delta = round_trip(&basis, &basis[100..200], 100);
        assert_eq!(delta[0], OP_BLOCK);
        assert_eq!(&delta[1..9], &1u64.to_le_bytes());
        assert_eq!(delta.len(), 9 + 3 + 16);
    }

    #[test]
    fn round_trips_appended_and_prefixed_data() {
        let basis = pattern(1000, 7);
        let extra = pattern(250, 8);
        let appended = [basis.clone(), extra.clone()].concat();
        let prefixed = [extra, basis.clone()].concat();
        let delta = round_trip(&basis, &appended, 100);
        assert!(delta.len() < 300, "only the appended bytes travel as data");
        let delta = round_trip(&basis, &prefixed, 100);
        assert!(delta.len() < 300, "a shifted file is found at any offset");
    }

    #[test]
    fn round_trips_shuffled_blocks() {
        let basis = pattern(800, 9);
        let blocks: Vec<&[u8]> = basis.chunks(100).collect();
        let shuffled = [7, 2, 2, 0, 5, 1, 6, 3, 4]
            .iter()
            .flat_map(|&i| blocks[i % 8].iter().copied())
            .collect::<Vec<u8>>();
        let delta = round_trip(&basis, &shuffled, 100);
        assert!(delta.len() < 200);
    }

    #[test]
    fn round_trips_empty_and_short_files() {
        round_trip(b"", b"", 16);
        round_trip(b"", b"new file", 16);
        round_trip(b"old file contents", b"", 16);
        round_trip(b"abc", b"abc", 16);
        round_trip(b"abcdefgh", b"xyz", 16);
        round_trip(&pattern(100, 10), &pattern(5, 10), 16);
    }

    #[test]
    fn the_short_last_block_matches_at_the_end() {
        let basis = pattern(35, 11);
        let delta = round_trip(&basis, &basis[32..], 16);
        assert_eq!(delta[0], OP_BLOCK);
        assert_eq!(&delta[1..9], &2u64.to_le_bytes());
    }

    #[test]
    fn round_trips_odd_and_tiny_block_sizes() {
        let basis = pattern(257, 12);
        let mut source = basis.clone();
        source.splice(100..110, [1, 2, 3]);
        source.extend_from_slice(&[9; 5]);
        for size in [1, 2, 3, 7, 13, 64, 255, 256, 257, 258, 1000] {
            round_trip(&basis, &source, size);
        }
    }

    #[test]
    fn long_literal_runs_are_split_into_bounded_data_operations() {
        let source = pattern(MAX_DATA_RUN * 2 + 10, 13);
        let sig = parse_signature(&signature_of(b"", 16, 100), 100).unwrap();
        let delta = delta_of(sig, &source, 1 << 20);
        let mut at = 0;
        let mut runs = Vec::new();
        while delta[at] == OP_DATA {
            let len = usize::try_from(u32::from_le_bytes(
                delta[at + 1..at + 5].try_into().unwrap(),
            ))
            .unwrap();
            runs.push(len);
            at += 5 + len;
        }
        assert_eq!(runs, [MAX_DATA_RUN, MAX_DATA_RUN, 10]);
        assert_eq!(delta[at], OP_HASH);
    }

    #[test]
    fn generator_work_per_call_is_bounded() {
        let basis = pattern(4 << 20, 14);
        let sig = parse_signature(&signature_of(&basis, 4096, 1 << 20), 4096).unwrap();
        let mut generator = DeltaGenerator::new(sig, Cursor::new(basis)).unwrap();
        let mut out = Vec::new();
        let mut calls = 0;
        while generator.fill(&mut out, usize::MAX).unwrap() == Progress::More {
            calls += 1;
        }
        assert!(
            calls >= 3,
            "a 4 MiB identical file takes several calls: {calls}"
        );
        assert_eq!(out[0], OP_BLOCK_RANGE);
    }

    #[test]
    fn feeding_one_byte_at_a_time_works() {
        let basis = pattern(500, 15);
        let mut source = basis.clone();
        source.splice(50..60, [0xaa; 30]);
        let sig_bytes = signature_of(&basis, 32, 40);
        let sig = parse_signature(&sig_bytes, 1).unwrap();
        let delta = delta_of(sig, &source, 1);
        assert_eq!(apply(&basis, 32, &delta, 1).unwrap(), source);
    }

    fn valid_delta_for(basis: &[u8], source: &[u8], block_size: u32) -> Vec<u8> {
        let sig = parse_signature(&signature_of(basis, block_size, 100), 100).unwrap();
        delta_of(sig, source, 100)
    }

    #[test]
    fn a_wrong_hash_fails() {
        let basis = pattern(100, 16);
        let mut delta = valid_delta_for(&basis, &basis, 10);
        let last = delta.len() - 1;
        delta[last] ^= 1;
        assert_eq!(
            apply(&basis, 10, &delta, 100).unwrap_err(),
            RsyncError::HashMismatch
        );

        // A delta whose data does not hash to its digest.
        let mut delta = valid_delta_for(&basis, &basis, 10);
        let digest_at = delta.len() - 16;
        delta.splice(digest_at - 3..digest_at - 3, [OP_DATA, 1, 0, 0, 0, 0]);
        assert_eq!(
            apply(&basis, 10, &delta, 100).unwrap_err(),
            RsyncError::HashMismatch
        );
    }

    #[test]
    fn a_delta_without_a_hash_is_refused() {
        let basis = pattern(100, 17);
        let delta = valid_delta_for(&basis, &basis, 10);
        let without = &delta[..delta.len() - 19];
        assert_eq!(
            apply(&basis, 10, without, 100).unwrap_err(),
            RsyncError::MissingHash
        );
        assert_eq!(
            apply(&basis, 10, &[], 100).unwrap_err(),
            RsyncError::MissingHash
        );
    }

    #[test]
    fn bytes_after_the_hash_are_refused() {
        let basis = pattern(100, 18);
        let mut delta = valid_delta_for(&basis, &basis, 10);
        delta.push(OP_BLOCK);
        assert_eq!(
            apply(&basis, 10, &delta, 100).unwrap_err(),
            RsyncError::BadOp
        );
        // Also when fed separately.
        let mut delta = valid_delta_for(&basis, &basis, 10);
        delta.push(0);
        assert_eq!(apply(&basis, 10, &delta, 1).unwrap_err(), RsyncError::BadOp);
    }

    #[test]
    fn unknown_operations_and_bad_hash_lengths_are_refused() {
        let basis = pattern(100, 19);
        for op in [4u8, 5, 0x7f, 0xff] {
            assert_eq!(
                apply(&basis, 10, &[op], 100).unwrap_err(),
                RsyncError::BadOp,
                "op {op}"
            );
        }
        for len in [0u16, 15, 17, 32, u16::MAX] {
            let mut delta = vec![OP_HASH];
            delta.extend_from_slice(&len.to_le_bytes());
            delta.extend_from_slice(&[0; 16]);
            assert_eq!(
                apply(&basis, 10, &delta, 100).unwrap_err(),
                RsyncError::BadOp,
                "len {len}"
            );
        }
    }

    #[test]
    fn truncated_operations_are_refused() {
        let basis = pattern(100, 20);
        let full: Vec<Vec<u8>> = vec![
            [vec![OP_BLOCK], 1u64.to_le_bytes().to_vec()].concat(),
            [
                vec![OP_BLOCK_RANGE],
                1u64.to_le_bytes().to_vec(),
                2u32.to_le_bytes().to_vec(),
            ]
            .concat(),
            [vec![OP_DATA], 4u32.to_le_bytes().to_vec(), vec![1, 2, 3, 4]].concat(),
            [vec![OP_HASH], 16u16.to_le_bytes().to_vec(), vec![0; 16]].concat(),
        ];
        for op in full {
            for cut in 1..op.len() {
                assert_eq!(
                    apply(&basis, 10, &op[..cut], 100).unwrap_err(),
                    RsyncError::Truncated,
                    "op {} cut {cut}",
                    op[0]
                );
            }
        }
    }

    #[test]
    fn block_indices_are_bounded_by_the_basis() {
        let basis = pattern(95, 21); // 10 blocks of 10 (the last short)
        let block = |index: u64| [vec![OP_BLOCK], index.to_le_bytes().to_vec()].concat();
        let range = |start: u64, n: u32| {
            [
                vec![OP_BLOCK_RANGE],
                start.to_le_bytes().to_vec(),
                n.to_le_bytes().to_vec(),
            ]
            .concat()
        };
        assert_eq!(
            apply(&basis, 10, &block(10), 100).unwrap_err(),
            RsyncError::BlockOutOfRange
        );
        assert_eq!(
            apply(&basis, 10, &block(u64::MAX), 100).unwrap_err(),
            RsyncError::BlockOutOfRange
        );
        assert_eq!(
            apply(&basis, 10, &range(0, 10), 100).unwrap_err(),
            RsyncError::BlockOutOfRange
        );
        assert_eq!(
            apply(&basis, 10, &range(5, u32::MAX), 100).unwrap_err(),
            RsyncError::BlockOutOfRange
        );
        assert_eq!(
            apply(&basis, 10, &range(u64::MAX, 1), 100).unwrap_err(),
            RsyncError::BlockOutOfRange
        );
        // The last valid block, and the whole basis as a range, are accepted:
        // they get past the range check and only fail on the missing hash.
        assert_eq!(
            apply(&basis, 10, &block(9), 100).unwrap_err(),
            RsyncError::MissingHash
        );
        assert_eq!(
            apply(&basis, 10, &range(0, 9), 100).unwrap_err(),
            RsyncError::MissingHash
        );
    }

    #[test]
    fn a_delta_with_more_literal_data_than_the_signature_cap_applies_streamed() {
        const RUN: usize = 64 * 1024;
        let runs = usize::try_from(MAX_FT_RSYNC_STREAM_BYTES).unwrap() / RUN + 8;
        let payload = pattern(RUN, 25);
        let mut op = vec![OP_DATA];
        op.extend_from_slice(&u32::try_from(RUN).unwrap().to_le_bytes());
        op.extend_from_slice(&payload);

        let mut expected = XxHash3_128::new();
        let mut applier = DeltaApplier::new(0, 8).unwrap();
        let mut source = Cursor::new(Vec::new());
        let written = std::cell::Cell::new(0u64);
        let mut sink = |b: &[u8]| {
            written.set(written.get() + len_u64(b.len()));
            Ok(())
        };
        for _ in 0..runs {
            expected.write(&payload);
            // Fed in pieces smaller than a payload: nothing is buffered.
            for chunk in op.chunks(10_000) {
                applier.feed_all(chunk, &mut source, &mut sink).unwrap();
            }
        }
        let mut hash = vec![OP_HASH, 16, 0];
        hash.extend_from_slice(&expected.finish_128().to_be_bytes());
        applier.feed_all(&hash, &mut source, &mut sink).unwrap();

        let total = len_u64(runs * RUN);
        assert!(total > MAX_FT_RSYNC_STREAM_BYTES);
        assert_eq!(written.get(), total);
        assert_eq!(applier.finish().unwrap(), total);
    }

    #[test]
    fn a_data_length_of_u32_max_is_streamed_not_allocated() {
        let mut applier = DeltaApplier::new(0, 8).unwrap();
        let mut source = Cursor::new(Vec::new());
        let mut op = vec![OP_DATA];
        op.extend_from_slice(&u32::MAX.to_le_bytes());
        op.extend_from_slice(&[1, 2, 3]);
        applier
            .feed_all(&op, &mut source, &mut |_: &[u8]| Ok(()))
            .unwrap();
        assert_eq!(applier.finish().unwrap_err(), RsyncError::Truncated);
    }

    fn block_op(index: u64) -> Vec<u8> {
        [vec![OP_BLOCK], index.to_le_bytes().to_vec()].concat()
    }

    fn data_op(payload: &[u8]) -> Vec<u8> {
        [
            vec![OP_DATA],
            u32::try_from(payload.len()).unwrap().to_le_bytes().to_vec(),
            payload.to_vec(),
        ]
        .concat()
    }

    /// Feed `delta` to an applier over a basis of `basis_len` bytes; the
    /// result and the bytes the sink saw.
    fn feed_counting(
        applier: &mut DeltaApplier,
        basis_len: usize,
        delta: &[u8],
    ) -> (Result<(), RsyncError>, u64) {
        let mut source = Cursor::new(pattern(basis_len, 30));
        let written = std::cell::Cell::new(0u64);
        let mut sink = |b: &[u8]| {
            written.set(written.get() + len_u64(b.len()));
            Ok(())
        };
        let result = applier.feed_all(delta, &mut source, &mut sink);
        (result, written.get())
    }

    #[test]
    fn a_tiny_delta_cannot_copy_the_basis_without_bound() {
        let limit = 16 * 4096 + FT_RSYNC_COPY_ALLOWANCE;
        let copies = usize::try_from(limit / 4096).unwrap() + 4;
        let delta = block_op(0).repeat(copies);
        assert!(
            delta.len() < 300_000,
            "a small delta: {} bytes",
            delta.len()
        );
        let mut applier = DeltaApplier::new(4096, 4096).unwrap();
        let (result, written) = feed_counting(&mut applier, 4096, &delta);
        assert_eq!(result.unwrap_err(), RsyncError::OutputTooLarge);
        assert_eq!(
            written, limit,
            "the copy that would cross the cap is refused whole"
        );
    }

    #[test]
    fn a_repetitive_delta_within_the_cap_round_trips() {
        let basis = pattern(1000, 31);
        let mut source = basis.repeat(8);
        source.extend_from_slice(b"tail bytes");
        let delta = round_trip(&basis, &source, 100);
        assert!(
            delta.len() < 200,
            "the repeats are ranges, not data: {}",
            delta.len()
        );
    }

    #[test]
    fn literal_bytes_raise_the_copy_cap_exactly() {
        // Blocks of 10 over a 10-byte basis; the cap is 160 + allowance 4 +
        // the literal bytes received.
        let run = |literal: usize, copies: usize| {
            let mut delta = if literal == 0 {
                Vec::new()
            } else {
                data_op(&vec![7; literal])
            };
            delta.extend(block_op(0).repeat(copies));
            let mut applier = DeltaApplier::with_copy_allowance(10, 10, 4).unwrap();
            feed_counting(&mut applier, 10, &delta)
        };
        // No literal: 16 copies (160) fit under 164; the 17th (170) does not.
        assert!(run(0, 16).0.is_ok());
        assert_eq!(run(0, 17).0.unwrap_err(), RsyncError::OutputTooLarge);
        // Six literal bytes make the cap 170: the 17th copy fits exactly.
        assert_eq!(run(6, 17).0, Ok(()));
        assert_eq!(run(6, 17).1, 6 + 170);
        assert_eq!(run(6, 18).0.unwrap_err(), RsyncError::OutputTooLarge);
        // Five make it 169: the 17th does not.
        assert!(run(5, 16).0.is_ok());
        assert_eq!(run(5, 17).0.unwrap_err(), RsyncError::OutputTooLarge);
    }

    #[test]
    fn the_copy_cap_saturates_for_a_huge_basis() {
        let mut applier = DeltaApplier::new(u64::MAX, 4096).unwrap();
        let last = u64::MAX.div_ceil(4096) - 1;
        let delta = [block_op(0), block_op(last)].concat();
        let (result, _) = feed_counting(&mut applier, 4096, &delta);
        assert_eq!(result, Ok(()));
        let mut applier = DeltaApplier::with_copy_allowance(u64::MAX / 2, 4096, u64::MAX).unwrap();
        let (result, _) = feed_counting(&mut applier, 4096, &block_op(1));
        assert_eq!(result, Ok(()));
    }

    #[test]
    fn payloads_stream_to_the_sink_as_they_arrive() {
        let mut applier = DeltaApplier::new(0, 8).unwrap();
        let mut source = Cursor::new(Vec::new());
        let mut seen = Vec::new();
        let mut sink = |b: &[u8]| {
            seen.push(b.len());
            Ok(())
        };
        let mut head = vec![OP_DATA];
        head.extend_from_slice(&6u32.to_le_bytes());
        head.extend_from_slice(&[1, 2]);
        applier.feed_all(&head, &mut source, &mut sink).unwrap();
        applier.feed_all(&[3], &mut source, &mut sink).unwrap();
        applier
            .feed_all(&[4, 5, 6], &mut source, &mut sink)
            .unwrap();
        assert_eq!(seen, [2, 1, 3]);
    }

    #[test]
    fn a_long_block_range_is_paced() {
        let basis = pattern(8 << 20, 22);
        let blocks = (8u64 << 20) / 4096;
        let mut applier = DeltaApplier::new(8 << 20, 4096).unwrap();
        let mut source = Cursor::new(basis);
        let mut op = vec![OP_BLOCK_RANGE];
        op.extend_from_slice(&0u64.to_le_bytes());
        op.extend_from_slice(&u32::try_from(blocks - 1).unwrap().to_le_bytes());
        let written = std::cell::Cell::new(0usize);
        let mut sink = |b: &[u8]| {
            written.set(written.get() + b.len());
            Ok(())
        };
        let first = applier.feed(&op, &mut source, &mut sink).unwrap();
        assert_eq!(first.consumed, op.len());
        assert_eq!(first.copy, CopyProgress::Pending);
        assert!(
            written.get() <= MAX_COPY_PER_FEED + 4096,
            "{}",
            written.get()
        );
        let mut feeds = 1;
        while applier.feed(&[], &mut source, &mut sink).unwrap().copy == CopyProgress::Pending {
            feeds += 1;
        }
        assert!(feeds >= 7);
        assert_eq!(written.get(), 8 << 20);
        assert_eq!(applier.finish().unwrap_err(), RsyncError::MissingHash);
    }

    #[test]
    fn many_tiny_block_copies_are_paced_by_a_minimum_cost() {
        let mut applier = DeltaApplier::with_copy_allowance(2, 2, u64::MAX).unwrap();
        let mut source = Cursor::new(vec![1, 2]);
        let delta = block_op(0).repeat(2 * MAX_COPY_PER_FEED / MIN_COPY_COST);
        let copies = std::cell::Cell::new(0usize);
        let mut sink = |_: &[u8]| {
            copies.set(copies.get() + 1);
            Ok(())
        };
        let first = applier.feed(&delta, &mut source, &mut sink).unwrap();
        assert_eq!(first.copy, CopyProgress::Pending);
        assert!(
            copies.get() <= MAX_COPY_PER_FEED / MIN_COPY_COST,
            "{} copies in one call",
            copies.get()
        );
    }

    #[test]
    fn finish_while_a_copy_is_paused_is_truncated() {
        let mut applier = DeltaApplier::new((1 << 22) * 4096, 4096).unwrap();
        let mut source = Cursor::new(vec![0; 4096 * 4]);
        let mut op = vec![OP_BLOCK_RANGE];
        op.extend_from_slice(&0u64.to_le_bytes());
        op.extend_from_slice(&((1u32 << 22) - 1).to_le_bytes());
        let fed = applier
            .feed(&op, &mut source, &mut |_: &[u8]| Ok(()))
            .unwrap();
        assert_eq!(fed.copy, CopyProgress::Pending);
        assert_eq!(applier.finish().unwrap_err(), RsyncError::Truncated);
    }

    #[test]
    fn a_failing_sink_fails_the_apply() {
        let basis = pattern(40, 23);
        let delta = valid_delta_for(&basis, &basis, 10);
        let mut applier = DeltaApplier::new(40, 10).unwrap();
        let mut source = Cursor::new(basis);
        let err = applier
            .feed_all(&delta, &mut source, &mut |_: &[u8]| {
                Err(RsyncError::Io(io::ErrorKind::StorageFull))
            })
            .unwrap_err();
        assert_eq!(err, RsyncError::Io(io::ErrorKind::StorageFull));
    }

    #[test]
    fn default_block_size_is_the_rounded_square_root() {
        assert_eq!(default_block_size(0), UNKNOWN_SIZE_BLOCK_SIZE);
        assert_eq!(default_block_size(1), 1);
        assert_eq!(default_block_size(2), 1);
        assert_eq!(default_block_size(3), 2);
        assert_eq!(default_block_size(100), 10);
        assert_eq!(default_block_size(110), 10);
        assert_eq!(default_block_size(111), 11);
        assert_eq!(default_block_size(1_000_000), 1000);
        assert_eq!(default_block_size(1 << 40), MAX_RSYNC_BLOCK_SIZE);
        assert_eq!(default_block_size(u64::MAX), MAX_RSYNC_BLOCK_SIZE);
    }

    /// A source that fails after some bytes.
    struct Failing(usize);

    impl Read for Failing {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            let n = self.0.min(buf.len()).min(3);
            buf[..n].fill(1);
            self.0 -= n;
            Ok(n)
        }
    }

    #[test]
    fn reader_failures_are_reported() {
        let mut writer = SignatureWriter::new(Failing(10), 4).unwrap();
        assert_eq!(
            writer.fill(&mut Vec::new(), 1000).unwrap_err(),
            RsyncError::Io(io::ErrorKind::PermissionDenied)
        );
        let sig = parse_signature(&signature_of(b"", 4, 10), 10).unwrap();
        let mut generator = DeltaGenerator::new(sig, Failing(10)).unwrap();
        assert_eq!(
            generator.fill(&mut Vec::new(), 1000).unwrap_err(),
            RsyncError::Io(io::ErrorKind::PermissionDenied)
        );
    }

    /// A random edit of a byte buffer: insert, delete or overwrite a run.
    fn edit(data: &mut Vec<u8>, kind: u8, at: usize, len: usize, fill: u8) {
        let at = if data.is_empty() {
            0
        } else {
            at % (data.len() + 1)
        };
        let end = (at + len).min(data.len());
        match kind % 3 {
            0 => {
                data.splice(at..at, std::iter::repeat_n(fill, len));
            }
            1 => {
                data.drain(at..end);
            }
            _ => {
                data[at..end].fill(fill);
            }
        }
    }

    proptest! {
        #[test]
        fn random_edits_round_trip(
            basis in proptest::collection::vec(any::<u8>(), 0..3000),
            edits in proptest::collection::vec((any::<u8>(), any::<usize>(), 0usize..300, any::<u8>()), 0..6),
            block_size in prop_oneof![1u32..40, 40u32..700, Just(1u32), Just(MAX_RSYNC_BLOCK_SIZE)],
            sig_piece in 1usize..64,
            delta_piece in 1usize..64,
            budget in 0usize..200,
        ) {
            let mut source = basis.clone();
            for (kind, at, len, fill) in edits {
                edit(&mut source, kind, at, len, fill);
            }
            let sig = parse_signature(&signature_of(&basis, block_size, budget), sig_piece).unwrap();
            let delta = delta_of(sig, &source, budget);
            prop_assert_eq!(apply(&basis, block_size, &delta, delta_piece).unwrap(), source);
        }

        #[test]
        fn random_edits_of_repetitive_data_round_trip(
            unit in proptest::collection::vec(any::<u8>(), 1..8),
            repeats in 1usize..300,
            edits in proptest::collection::vec((any::<u8>(), any::<usize>(), 0usize..50, any::<u8>()), 0..4),
            block_size in 1u32..50,
        ) {
            let basis: Vec<u8> = unit.iter().copied().cycle().take(unit.len() * repeats).collect();
            let mut source = basis.clone();
            for (kind, at, len, fill) in edits {
                edit(&mut source, kind, at, len, fill);
            }
            let sig = parse_signature(&signature_of(&basis, block_size, 100), 100).unwrap();
            let delta = delta_of(sig, &source, 100);
            prop_assert_eq!(apply(&basis, block_size, &delta, 100).unwrap(), source);
        }

        #[test]
        fn arbitrary_bytes_never_panic_as_a_delta(
            bytes in proptest::collection::vec(any::<u8>(), 0..200),
            piece in 1usize..32,
        ) {
            let basis = pattern(50, 24);
            let _ = apply(&basis, 10, &bytes, piece);
        }

        #[test]
        fn arbitrary_bytes_never_panic_as_a_signature(
            bytes in proptest::collection::vec(any::<u8>(), 0..200),
            piece in 1usize..32,
        ) {
            let _ = parse_signature(&bytes, piece);
        }
    }

    /// Step `pending` until it is used up, counting the steps.
    fn run_to_the_end(
        pending: &mut PendingDelta,
        applier: &mut DeltaApplier,
        basis: &mut Cursor<Vec<u8>>,
        out: &mut Vec<u8>,
    ) -> usize {
        let mut steps = 0;
        loop {
            steps += 1;
            let step = pending
                .step(applier, basis, &mut |bytes: &[u8]| {
                    out.extend_from_slice(bytes);
                    Ok(())
                })
                .unwrap();
            if step == DeltaStep::Done {
                return steps;
            }
            assert!(steps < 100, "the piece is never used up");
        }
    }

    #[test]
    fn a_piece_that_copies_a_lot_takes_several_steps_and_gives_the_same_output() {
        let basis = pattern(3 << 20, 40);
        let block_size = default_block_size(len_u64(basis.len()));
        let sig = parse_signature(&signature_of(&basis, block_size, 1 << 20), 4096).unwrap();
        let delta = delta_of(sig, &basis, 1 << 20);

        let mut applier = DeltaApplier::new(len_u64(basis.len()), block_size).unwrap();
        let mut pending = PendingDelta::new(delta);
        let mut out = Vec::new();
        let steps = run_to_the_end(
            &mut pending,
            &mut applier,
            &mut Cursor::new(basis.clone()),
            &mut out,
        );

        assert!(steps >= 3, "a 3 MiB copy took {steps} steps");
        assert_eq!(out, basis);
        assert_eq!(applier.finish().unwrap(), len_u64(basis.len()));
    }

    #[test]
    fn an_empty_piece_is_done_at_once_and_a_bad_one_fails_on_its_step() {
        let basis = pattern(1000, 41);
        let mut applier = DeltaApplier::new(len_u64(basis.len()), 100).unwrap();
        let mut source = Cursor::new(basis);
        let mut nowhere = |_: &[u8]| Ok(());

        let mut empty = PendingDelta::new(Vec::new());
        assert_eq!(
            empty.step(&mut applier, &mut source, &mut nowhere),
            Ok(DeltaStep::Done)
        );

        let mut bad = PendingDelta::new(vec![0xee]);
        assert_eq!(
            bad.step(&mut applier, &mut source, &mut nowhere),
            Err(RsyncError::BadOp)
        );
    }
}
