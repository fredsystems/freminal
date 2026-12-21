// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The receive direction: the terminal reads local files for the client.
//!
//! Once the user has agreed, the terminal lists what the client asked for: one
//! `file` reply per entry, with the client's `fid` for the request it came
//! from, the entry's own id (`st`), its parent's (`pr`), its absolute path, and
//! its size, modification time, permissions and type. A link carries `d`, the
//! id of the entry it points at when that entry is listed. The listing ends
//! with an `OK` that names the home directory.
//!
//! A [`ListingJob`] does this inside the session's paced reply source, in two
//! stages. First it resolves and walks the requested paths a bounded number of
//! filesystem calls at a time ([`FT_LISTING_STEPS_PER_PUMP`]), giving the
//! thread back between turns. Then it sends what it found one reply at a time,
//! as the writer takes them. A request that cannot be listed is answered with
//! one uniform `ENOENT` carrying its `fid`, ahead of every entry. A walk that a
//! cap stopped sends the entries it gathered and then an error instead of `OK`.
//!
//! After the listing the client asks for the data of the entries it was told
//! about, one `file` command per entry with a new `fid`. A [`DataJob`] serves
//! one such request inside the same paced source, behind everything queued
//! before it, so files go out one at a time in request order. A request is
//! only ever answered from the session's listing: it must name a listed
//! regular file or a listed symlink, never a directory or a hard-link entry.
//! A symlink's data is its own target text, relative or absolute; nothing is
//! followed. The job opens nothing until it reaches the front of the queue,
//! opens without following a symlink, and sends the data only if what it
//! opened is the object the listing recorded.
//!
//! A request with `tt=rsync` is a request for a delta against a file the
//! client already holds. Its job first collects the client's signature, which
//! arrives as `data` packets and an `end_data` for the job's `fid` while the
//! job may still be waiting behind earlier files; the signature is parsed as
//! it arrives and is held in memory, so it is capped. When the job reaches the
//! front and its signature is complete it opens the listed file the same safe
//! way and sends the delta of that file against the signature, a bounded
//! amount of reading at a time. A job that is first in the queue and still
//! lacks its signature holds everything behind it: files go out one at a
//! time, in the order they were asked for.

use std::{
    collections::{HashSet, VecDeque},
    fs::{self, File, Metadata},
    io::Read,
};

use conv2::ValueFrom;
use flate2::{Compress, Compression, FlushCompress, Status};
use freminal_common::buffer_states::file_transfer::{
    FtCommand, FtCompression, FtData, FtDataEnd, FtError, FtFileType, FtName, FtQuiet, FtReply,
    FtStatus, FtTransmission, MAX_FT_DATA_BYTES, SafeString,
};

use super::super::host_fs::{HostFileError, open_regular_kitty_file};
use super::{
    budget::BudgetHold,
    fs_read::{
        Advance, Completeness, FT_LISTING_STEPS_PER_PUMP, ListedEntry, Listing, ListingLimits,
        ResolvedRequest, StepBudget, Traversal, resolve_request, resolve_request_as_shown,
        wire_link_target, wire_path,
    },
    fs_write::DestinationRoot,
    rsync::{DeltaGenerator, Progress, RsyncError, Signature, SignatureParser, signature_charge},
    session::FtReceiveSpec,
};

/// The id a listing gives the entry at `position`: its position, as text.
fn entry_id(position: usize) -> Option<SafeString> {
    SafeString::new(&position.to_string())
}

/// What a listing job did when it was asked to go on.
pub enum ListingStep {
    /// One reply to send.
    Reply(FtReply),
    /// The job has used its share of filesystem calls for this turn.
    Yield,
    /// Everything has been sent. The listing is what the session keeps.
    Finished(Listing),
}

/// The requested paths of a session, until they have all been walked.
struct Gather {
    /// The requests not yet resolved, with their positions and what each was
    /// shown to the user as: its kind and where its parent directory led.
    pending: VecDeque<(usize, FtName, Option<ResolvedRequest>)>,
    /// Where `~` and relative names start; `None` when home is unknown.
    root: Option<DestinationRoot>,
    traversal: Traversal,
}

impl Gather {
    /// Resolve and walk for one turn, spending `budget`.
    fn run(&mut self, budget: &mut StepBudget) -> Advance {
        while !budget.is_spent() {
            let Some((index, name, shown)) = self.pending.pop_front() else {
                break;
            };
            budget.spend();
            let resolved = match &shown {
                Some(shown) => resolve_request_as_shown(&name, self.root.as_ref(), &shown.parent),
                None => resolve_request(&name, self.root.as_ref()),
            };
            match resolved {
                Ok(path) => match shown {
                    Some(shown) => {
                        self.traversal
                            .add_shown_root(index, path, shown.kind, shown.parent);
                    }
                    None => self.traversal.add_root(index, path),
                },
                Err(error) => {
                    tracing::debug!("OSC 5113 listing: a request was refused: {error:?}");
                    self.traversal.fail(index);
                }
            }
        }
        if self.pending.is_empty() {
            self.traversal.advance(budget)
        } else {
            Advance::Yielded
        }
    }
}

/// Where the sending of a gathered listing has got to.
#[derive(Debug, Clone, Copy)]
enum Stage {
    /// The errors for requests that could not be listed, from this one on.
    Failures(usize),
    /// The entries, from this one on.
    Entries(usize),
    /// The closing reply.
    Closing,
    /// Nothing is left.
    Done,
}

/// A gathered listing, being sent.
struct Sending {
    listing: Listing,
    stage: Stage,
}

/// Which of the three kinds of phase a job is in. `Gone` is the job after it
/// has handed over its listing.
enum Phase {
    Gathering(Box<Gather>),
    Sending(Box<Sending>),
    Gone,
}

/// The listing of one receive session, as work for its paced source.
pub struct ListingJob {
    id: SafeString,
    quiet: FtQuiet,
    /// The client's id for each request, by position.
    fids: Vec<SafeString>,
    /// The home directory as it goes in the closing reply.
    home: String,
    phase: Phase,
    /// The filesystem calls the job has made so far.
    #[cfg(any(test, feature = "test-utils"))]
    steps: u64,
}

impl std::fmt::Debug for ListingJob {
    /// Names nothing: the requests and the listing are local paths.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ListingJob").finish_non_exhaustive()
    }
}

impl ListingJob {
    /// The listing of `specs`, for session `id` whose client wants `quiet`
    /// replies, relative to `root` and held to `limits` and to the room
    /// `hold`'s budget has left.
    #[must_use]
    pub fn new(
        id: SafeString,
        quiet: FtQuiet,
        specs: Vec<FtReceiveSpec>,
        root: Option<DestinationRoot>,
        limits: ListingLimits,
        hold: BudgetHold,
    ) -> Self {
        let home = root
            .as_ref()
            .and_then(|root| wire_path(&root.home))
            .unwrap_or_default();
        let mut fids = Vec::with_capacity(specs.len());
        let mut pending = VecDeque::with_capacity(specs.len());
        for (index, spec) in specs.into_iter().enumerate() {
            fids.push(spec.file_id);
            pending.push_back((index, spec.name, spec.resolved));
        }
        Self {
            id,
            quiet,
            fids,
            home,
            phase: Phase::Gathering(Box::new(Gather {
                pending,
                root,
                traversal: Traversal::with_hold(limits, hold),
            })),
            #[cfg(any(test, feature = "test-utils"))]
            steps: 0,
        }
    }

    /// How many filesystem calls the job has made so far.
    #[cfg(any(test, feature = "test-utils"))]
    pub const fn steps(&self) -> u64 {
        self.steps
    }

    /// Go on: gather for one turn, or produce the next reply.
    pub fn step(&mut self) -> ListingStep {
        loop {
            match std::mem::replace(&mut self.phase, Phase::Gone) {
                Phase::Gathering(mut gather) => {
                    let mut budget = StepBudget::new(FT_LISTING_STEPS_PER_PUMP);
                    let advance = gather.run(&mut budget);
                    #[cfg(any(test, feature = "test-utils"))]
                    {
                        let spent = FT_LISTING_STEPS_PER_PUMP.saturating_sub(budget.remaining());
                        self.steps = self
                            .steps
                            .saturating_add(u64::try_from(spent).unwrap_or(u64::MAX));
                    }
                    match advance {
                        Advance::Yielded => {
                            self.phase = Phase::Gathering(gather);
                            return ListingStep::Yield;
                        }
                        Advance::Finished => {
                            self.phase = Phase::Sending(Box::new(Sending {
                                listing: gather.traversal.finish(),
                                stage: Stage::Failures(0),
                            }));
                        }
                    }
                }
                Phase::Sending(mut sending) => match self.next_reply(&mut sending) {
                    Some(reply) => {
                        self.phase = Phase::Sending(sending);
                        return ListingStep::Reply(reply);
                    }
                    None => return ListingStep::Finished(sending.listing),
                },
                Phase::Gone => return ListingStep::Finished(Listing::default()),
            }
        }
    }

    /// The next reply of a gathered listing the client's `q` level lets
    /// through, or `None` once everything has been sent.
    ///
    /// The entries and the closing `OK` are the data the client asked for and
    /// are never suppressed; an error is, at `q=2`.
    fn next_reply(&self, sending: &mut Sending) -> Option<FtReply> {
        loop {
            let reply = match sending.stage {
                Stage::Failures(next) => {
                    let Some(&spec) = sending.listing.failed.get(next) else {
                        sending.stage = Stage::Entries(0);
                        continue;
                    };
                    sending.stage = Stage::Failures(next + 1);
                    self.not_found(spec)
                }
                Stage::Entries(next) => {
                    let Some(entry) = sending.listing.entries.get(next) else {
                        sending.stage = Stage::Closing;
                        continue;
                    };
                    sending.stage = Stage::Entries(next + 1);
                    self.entry_reply(next, entry)
                }
                Stage::Closing => {
                    sending.stage = Stage::Done;
                    Some(self.closing_reply(sending.listing.completeness))
                }
                Stage::Done => return None,
            };
            if let Some(reply) = reply
                && self.quiet.allows(reply.class())
            {
                return Some(reply);
            }
        }
    }

    /// The error for request `spec`: nothing there, or nothing the client may
    /// know about.
    fn not_found(&self, spec: usize) -> Option<FtReply> {
        Some(FtReply::Status {
            id: self.id.clone(),
            file_id: Some(self.fids.get(spec)?.clone()),
            status: FtStatus::Error(FtError::NotFound),
            size: None,
            transmission: None,
            name: None,
        })
    }

    /// The `file` reply for entry `index`, or `None` for one that has no wire
    /// form (which the walk already left out).
    fn entry_reply(&self, index: usize, entry: &ListedEntry) -> Option<FtReply> {
        let parent = match entry.parent {
            Some(parent) => Some(entry_id(parent)?),
            None => None,
        };
        let link_target = match entry.link_target {
            Some(target) => Some(entry_id(target)?),
            None => None,
        };
        Some(FtReply::ListingEntry {
            id: self.id.clone(),
            file_id: self.fids.get(entry.spec)?.clone(),
            entry_id: entry_id(index)?,
            parent,
            name: wire_path(&entry.path)?,
            size: entry.size,
            mtime: entry.mtime,
            permissions: entry.permissions,
            file_type: entry.kind,
            link_target,
        })
    }

    /// The reply that ends the listing: `OK` with the home directory, or the
    /// error that says a cap cut it short.
    fn closing_reply(&self, completeness: Completeness) -> FtReply {
        match completeness {
            Completeness::Complete => FtReply::ListingDone {
                id: self.id.clone(),
                home: self.home.clone(),
            },
            Completeness::Truncated => FtReply::Status {
                id: self.id.clone(),
                file_id: None,
                status: FtStatus::Error(FtError::TooManyFiles),
                size: None,
                transmission: None,
                name: None,
            },
        }
    }
}

// ── data ────────────────────────────────────────────────────────────────────

/// The most data requests one session may make. Each is remembered by its
/// `fid` so a repeated one can be refused, and each waiting request holds a
/// job in the session's queue. This is the send direction's cap on files, and
/// the same size of tree.
pub const MAX_FT_DATA_REQUESTS: usize = 10_000;

/// About how many bytes of a file a compressed transfer reads before it yields
/// its turn in the pump. Deflating is the cost of a packet and does not shrink
/// with it: a file that compresses very well takes a great deal of input to
/// fill one packet, so the pump's bound on output bytes does not limit this
/// work.
const DATA_INPUT_PER_YIELD: u64 = 1 << 20;

/// About how much generator work (source bytes examined plus bytes
/// strong-hashed) a delta does before it yields its turn in the pump. Input
/// alone cannot pace it: a signature that makes every window a weak candidate
/// costs a block hash per position while the source barely advances.
const DELTA_WORK_PER_YIELD: u64 = 1 << 20;

/// The `fid`s a session has asked for data under, so that one is never used
/// twice.
#[derive(Debug, Default)]
pub struct DataRequests {
    fids: HashSet<SafeString>,
}

impl DataRequests {
    /// Remember `fid`, or say why a request under it is refused: it was used
    /// before, or the session has made [`MAX_FT_DATA_REQUESTS`] requests.
    pub fn admit(&mut self, fid: &SafeString) -> Result<(), FtError> {
        if self.fids.contains(fid) {
            return Err(FtError::DuplicateFileId);
        }
        if self.fids.len() >= MAX_FT_DATA_REQUESTS {
            return Err(FtError::TooManyFiles);
        }
        self.fids.insert(fid.clone());
        Ok(())
    }
}

/// The position in `listing` of the entry a data request names, or the error
/// that answers it.
///
/// Only a listed regular file or a listed symlink (of any target form: only
/// the link's own text is sent, nothing is followed) may be asked for. A path
/// that was not listed (or any path, before the listing is complete) is
/// refused like a path that is not allowed, so a client cannot tell the two
/// apart. A delta (`tt=rsync`) is made from file contents, so a symlink, whose
/// data is its target text, cannot be asked for one.
pub fn plan_data(listing: Option<&Listing>, command: &FtCommand) -> Result<usize, FtError> {
    let FtName::Valid(text) = &command.name else {
        return Err(FtError::InvalidName);
    };
    let (position, entry) = listing
        .and_then(|listing| listing.find(text))
        .ok_or(FtError::PathRefused)?;
    match (entry.kind, command.transmission) {
        (FtFileType::Regular, _) | (FtFileType::Symlink, FtTransmission::Simple) => {}
        _ => return Err(FtError::PathRefused),
    }
    Ok(position)
}

/// The status that fails file `fid` with `error`.
fn failure(id: &SafeString, fid: &SafeString, error: FtError) -> FtReply {
    FtReply::Status {
        id: id.clone(),
        file_id: Some(fid.clone()),
        status: FtStatus::Error(error),
        size: None,
        transmission: None,
        name: None,
    }
}

/// Whether `metadata`, taken from a path or a handle, describes the object
/// `entry` was when it was listed.
///
/// Only unix gives a device and an inode; elsewhere nothing more than the
/// kind of file is compared, and a path swapped between that check and the
/// open is not caught.
#[cfg(unix)]
fn same_object(metadata: &Metadata, entry: &ListedEntry) -> bool {
    super::super::host_fs::FileIdentity::of(metadata) == entry.identity
}

/// See the unix function: there is nothing to compare here.
#[cfg(not(unix))]
const fn same_object(_metadata: &Metadata, _entry: &ListedEntry) -> bool {
    true
}

/// Reads a file in chunks of [`MAX_FT_DATA_BYTES`].
struct ChunkReader<R> {
    source: R,
    /// The bytes read from `source` so far.
    #[cfg(any(test, feature = "test-utils"))]
    read: u64,
}

impl<R: Read> ChunkReader<R> {
    const fn new(source: R) -> Self {
        Self {
            source,
            #[cfg(any(test, feature = "test-utils"))]
            read: 0,
        }
    }

    /// The next chunk: [`MAX_FT_DATA_BYTES`] bytes unless the file ends first,
    /// and empty once it has. A read that fails is [`FtError::ReadFailed`].
    fn chunk(&mut self) -> Result<Vec<u8>, FtError> {
        let mut chunk = vec![0; MAX_FT_DATA_BYTES];
        let mut filled = 0;
        while let Some(room) = chunk.get_mut(filled..).filter(|room| !room.is_empty()) {
            match self.source.read(room) {
                Ok(0) => break,
                Ok(read) => {
                    filled += read;
                    #[cfg(any(test, feature = "test-utils"))]
                    {
                        self.read = self
                            .read
                            .saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => {
                    tracing::debug!("OSC 5113 receive: read failed: {:?}", error.kind());
                    return Err(FtError::ReadFailed);
                }
            }
        }
        chunk.truncate(filled);
        Ok(chunk)
    }
}

/// What asking a file's stream for its next packet came to.
#[derive(PartialEq, Eq)]
enum StreamStep {
    /// A packet, and whether it is the last.
    Packet(Vec<u8>, FtDataEnd),
    /// The stream has done its share of reading for now.
    Yield,
}

impl std::fmt::Debug for StreamStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Packet(bytes, end) => f
                .debug_tuple("Packet")
                .field(&super::redacted::RedactedBytes(bytes))
                .field(end)
                .finish(),
            Self::Yield => f.write_str("Yield"),
        }
    }
}

/// A file sent as it is: each packet is the next chunk, and the chunk after it
/// is read first so the last one is known to be the last.
struct PlainStream<R> {
    reader: ChunkReader<R>,
    /// The chunk read ahead, once the first has been read.
    held: Option<Vec<u8>>,
}

impl<R: Read> PlainStream<R> {
    fn next_packet(&mut self) -> Result<StreamStep, FtError> {
        let current = match self.held.take() {
            Some(chunk) => chunk,
            None => self.reader.chunk()?,
        };
        let ahead = self.reader.chunk()?;
        let end = if ahead.is_empty() {
            FtDataEnd::Last
        } else {
            self.held = Some(ahead);
            FtDataEnd::More
        };
        Ok(StreamStep::Packet(current, end))
    }
}

/// Whether a compressed stream has all of its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputState {
    /// The file has more to read.
    More,
    /// The file has been read to its end.
    Ended,
}

/// Whether the compressor has written its closing bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeflateState {
    /// There is more to write.
    Running,
    /// The stream (RFC 1950) is complete.
    Finished,
}

/// A file sent as one zlib stream across its packets, each holding at most
/// [`MAX_FT_DATA_BYTES`] compressed bytes.
struct ZlibStream<R> {
    reader: ChunkReader<R>,
    deflate: Compress,
    /// The chunk being compressed, and how much of it the compressor has
    /// taken.
    input: Vec<u8>,
    taken: usize,
    input_state: InputState,
    deflate_state: DeflateState,
    /// Compressed bytes not yet sent: at most one packet and one step more.
    pending: Vec<u8>,
    scratch: Box<[u8]>,
    /// How much of the file has been read since the stream last yielded.
    read_since_yield: u64,
}

impl<R: Read> ZlibStream<R> {
    fn new(reader: ChunkReader<R>) -> Self {
        Self {
            reader,
            deflate: Compress::new(Compression::default(), true),
            input: Vec::new(),
            taken: 0,
            input_state: InputState::More,
            deflate_state: DeflateState::Running,
            pending: Vec::new(),
            scratch: vec![0; MAX_FT_DATA_BYTES].into_boxed_slice(),
            read_since_yield: 0,
        }
    }

    /// Read a chunk if the last has been taken, and give the compressor one
    /// step's worth of it.
    fn deflate_step(&mut self) -> Result<(), FtError> {
        if self.taken >= self.input.len() && self.input_state == InputState::More {
            self.input = self.reader.chunk()?;
            self.taken = 0;
            self.read_since_yield = self
                .read_since_yield
                .saturating_add(u64::try_from(self.input.len()).unwrap_or(u64::MAX));
            if self.input.is_empty() {
                self.input_state = InputState::Ended;
            }
        }
        let flush = match self.input_state {
            InputState::More => FlushCompress::None,
            InputState::Ended => FlushCompress::Finish,
        };
        let rest = self.input.get(self.taken..).unwrap_or(&[]);
        let (before_in, before_out) = (self.deflate.total_in(), self.deflate.total_out());
        let status = self
            .deflate
            .compress(rest, &mut self.scratch, flush)
            .map_err(|_| FtError::ReadFailed)?;
        let consumed = usize::value_from(self.deflate.total_in().saturating_sub(before_in))
            .map_err(|_| FtError::ReadFailed)?;
        let produced = usize::value_from(self.deflate.total_out().saturating_sub(before_out))
            .map_err(|_| FtError::ReadFailed)?;
        self.taken += consumed;
        self.pending
            .extend_from_slice(self.scratch.get(..produced).unwrap_or(&[]));
        match status {
            Status::StreamEnd => self.deflate_state = DeflateState::Finished,
            Status::Ok | Status::BufError => {
                if consumed == 0 && produced == 0 {
                    // Neither input taken nor output made: the compressor is
                    // stuck, and looping would never end.
                    return Err(FtError::ReadFailed);
                }
            }
        }
        Ok(())
    }

    /// The next packet of at most [`MAX_FT_DATA_BYTES`] bytes and whether it
    /// is the last, or a yield once about [`DATA_INPUT_PER_YIELD`] bytes of
    /// the file have been read since the last one and the packet is still not
    /// complete.
    fn next_packet(&mut self) -> Result<StreamStep, FtError> {
        while self.pending.len() <= MAX_FT_DATA_BYTES && self.deflate_state == DeflateState::Running
        {
            if self.read_since_yield >= DATA_INPUT_PER_YIELD {
                self.read_since_yield = 0;
                return Ok(StreamStep::Yield);
            }
            self.deflate_step()?;
        }
        let (chunk, end) = if self.pending.len() <= MAX_FT_DATA_BYTES {
            (std::mem::take(&mut self.pending), FtDataEnd::Last)
        } else {
            let rest = self.pending.split_off(MAX_FT_DATA_BYTES);
            (std::mem::replace(&mut self.pending, rest), FtDataEnd::More)
        };
        Ok(StreamStep::Packet(chunk, end))
    }
}

/// How the bytes of a delta are put on the wire.
enum DeltaEncoding {
    /// As the generator makes them.
    Plain,
    /// As one zlib stream across all of the delta's packets.
    Zlib(Box<DeltaDeflate>),
}

/// The compressor of a delta, and the delta bytes it has not taken yet.
struct DeltaDeflate {
    deflate: Compress,
    /// Delta bytes made and not yet all taken by the compressor: at most one
    /// generator step's output.
    raw: Vec<u8>,
    taken: usize,
    scratch: Box<[u8]>,
}

/// Whether every byte of a delta's stream has been made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputState {
    /// There is more to make.
    Running,
    /// The stream is complete: what is pending is the last of it.
    Complete,
}

/// The delta of a file against a signature, being sent.
struct DeltaStream<R: Read> {
    generator: DeltaGenerator<R>,
    progress: Progress,
    /// How much generator work had been done when the stream last yielded.
    yield_mark: u64,
    encoding: DeltaEncoding,
    /// Bytes made and not yet sent: at most one packet and one step more.
    pending: Vec<u8>,
    output: OutputState,
}

impl<R: Read> DeltaStream<R> {
    fn new(generator: DeltaGenerator<R>, compression: FtCompression) -> Self {
        let encoding = match compression {
            FtCompression::None => DeltaEncoding::Plain,
            FtCompression::Zlib => DeltaEncoding::Zlib(Box::new(DeltaDeflate {
                deflate: Compress::new(Compression::default(), true),
                raw: Vec::new(),
                taken: 0,
                scratch: vec![0; MAX_FT_DATA_BYTES].into_boxed_slice(),
            })),
        };
        Self {
            generator,
            progress: Progress::More,
            yield_mark: 0,
            encoding,
            pending: Vec::new(),
            output: OutputState::Running,
        }
    }

    /// Make more of the stream: one bounded step of the generator and, for a
    /// compressed delta, one step of the compressor.
    fn advance(&mut self) -> Result<(), FtError> {
        let read_failed = |error: RsyncError| {
            tracing::debug!("OSC 5113 receive: making a delta failed: {error}");
            FtError::ReadFailed
        };
        match &mut self.encoding {
            DeltaEncoding::Plain => {
                let room = (MAX_FT_DATA_BYTES + 1).saturating_sub(self.pending.len());
                self.progress = self
                    .generator
                    .fill(&mut self.pending, room)
                    .map_err(read_failed)?;
                if self.progress == Progress::Done {
                    self.output = OutputState::Complete;
                }
            }
            DeltaEncoding::Zlib(zlib) => {
                if zlib.taken >= zlib.raw.len() && self.progress == Progress::More {
                    zlib.raw.clear();
                    zlib.taken = 0;
                    self.progress = self
                        .generator
                        .fill(&mut zlib.raw, MAX_FT_DATA_BYTES)
                        .map_err(read_failed)?;
                }
                let flush = if zlib.taken >= zlib.raw.len() {
                    if self.progress == Progress::More {
                        // The generator gave the pump back with nothing to
                        // compress yet.
                        return Ok(());
                    }
                    FlushCompress::Finish
                } else {
                    FlushCompress::None
                };
                let rest = zlib.raw.get(zlib.taken..).unwrap_or(&[]);
                let (before_in, before_out) = (zlib.deflate.total_in(), zlib.deflate.total_out());
                let status = zlib
                    .deflate
                    .compress(rest, &mut zlib.scratch, flush)
                    .map_err(|_| FtError::ReadFailed)?;
                let consumed = usize::value_from(zlib.deflate.total_in().saturating_sub(before_in))
                    .map_err(|_| FtError::ReadFailed)?;
                let produced =
                    usize::value_from(zlib.deflate.total_out().saturating_sub(before_out))
                        .map_err(|_| FtError::ReadFailed)?;
                zlib.taken += consumed;
                self.pending
                    .extend_from_slice(zlib.scratch.get(..produced).unwrap_or(&[]));
                match status {
                    Status::StreamEnd => self.output = OutputState::Complete,
                    Status::Ok | Status::BufError => {
                        if consumed == 0 && produced == 0 {
                            // Neither input taken nor output made: the
                            // compressor is stuck, and looping would never end.
                            return Err(FtError::ReadFailed);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// The next packet of at most [`MAX_FT_DATA_BYTES`] bytes and whether it
    /// is the last, or a yield once about [`DELTA_WORK_PER_YIELD`] of
    /// generator work (bytes read plus bytes hashed) has been done since the
    /// last one and the packet is still not complete.
    ///
    /// A packet is complete once more than a packet's worth is held (or the
    /// stream ends), so the last packet is known to be the last.
    fn next_packet(&mut self) -> Result<StreamStep, FtError> {
        while self.pending.len() <= MAX_FT_DATA_BYTES && self.output == OutputState::Running {
            let work = self.generator.work_done();
            if work.saturating_sub(self.yield_mark) >= DELTA_WORK_PER_YIELD {
                self.yield_mark = work;
                return Ok(StreamStep::Yield);
            }
            self.advance()?;
        }
        let (chunk, end) = if self.pending.len() <= MAX_FT_DATA_BYTES {
            (std::mem::take(&mut self.pending), FtDataEnd::Last)
        } else {
            let rest = self.pending.split_off(MAX_FT_DATA_BYTES);
            (std::mem::replace(&mut self.pending, rest), FtDataEnd::More)
        };
        Ok(StreamStep::Packet(chunk, end))
    }
}

/// An open file, being sent.
enum DataStream {
    Plain(PlainStream<File>),
    Zlib(Box<ZlibStream<File>>),
    /// A symlink's target text, compressed.
    ZlibText(Box<ZlibStream<std::io::Cursor<Vec<u8>>>>),
    /// The delta of a file against the client's signature.
    Delta(Box<DeltaStream<File>>),
}

impl DataStream {
    /// The work the stream has done so far: the bytes read from the file or,
    /// for a delta, the generator's work.
    #[cfg(any(test, feature = "test-utils"))]
    fn work(&self) -> u64 {
        match self {
            Self::Plain(stream) => stream.reader.read,
            Self::Zlib(stream) => stream.reader.read,
            Self::ZlibText(stream) => stream.reader.read,
            Self::Delta(stream) => stream.generator.work_done(),
        }
    }

    fn next_packet(&mut self) -> Result<StreamStep, FtError> {
        match self {
            Self::Plain(stream) => stream.next_packet(),
            Self::Zlib(stream) => stream.next_packet(),
            Self::ZlibText(stream) => stream.next_packet(),
            Self::Delta(stream) => stream.next_packet(),
        }
    }
}

/// What a data request opened.
enum Opened {
    /// A file, ready to be read.
    File(DataStream),
    /// A symlink's target, as text.
    Text(Vec<u8>),
}

/// Look at the path of `entry` without following a symlink, and check that it
/// is still the object that was listed.
fn look_at(entry: &ListedEntry) -> Result<Metadata, FtError> {
    let metadata = fs::symlink_metadata(&entry.path).map_err(|error| {
        tracing::debug!("OSC 5113 receive: stat failed: {:?}", error.kind());
        FtError::ReadFailed
    })?;
    if !same_object(&metadata, entry) {
        tracing::debug!("OSC 5113 receive: a path no longer names what was listed");
        return Err(FtError::PathRefused);
    }
    Ok(metadata)
}

/// Open the entry a data request named, after checking that the path still
/// names the object that was listed.
///
/// The path is looked at without following a symlink, and the handle that is
/// opened is looked at again, so an object swapped in after the listing, or a
/// directory on the way replaced by a link that leads to some other file, is
/// refused ([`FtError::PathRefused`]) and nothing of it is read. A path that
/// cannot be looked at or opened is [`FtError::ReadFailed`].
fn open_entry(entry: &ListedEntry, compression: FtCompression) -> Result<Opened, FtError> {
    let metadata = look_at(entry)?;
    match entry.kind {
        FtFileType::Regular if metadata.file_type().is_file() => {
            open_file(entry, compression).map(Opened::File)
        }
        FtFileType::Symlink if metadata.file_type().is_symlink() => link_text(entry, compression),
        _ => {
            tracing::debug!("OSC 5113 receive: a path is no longer the kind that was listed");
            Err(FtError::PathRefused)
        }
    }
}

/// Open the listed regular file for reading.
fn open_file(entry: &ListedEntry, compression: FtCompression) -> Result<DataStream, FtError> {
    let reader = ChunkReader::new(open_listed_file(entry)?);
    Ok(match compression {
        FtCompression::None => DataStream::Plain(PlainStream { reader, held: None }),
        FtCompression::Zlib => DataStream::Zlib(Box::new(ZlibStream::new(reader))),
    })
}

/// Open the listed regular file without following a symlink, and check that
/// the handle is the object that was listed.
fn open_listed_file(entry: &ListedEntry) -> Result<File, FtError> {
    let file = open_regular_kitty_file(&entry.path).map_err(|error| {
        tracing::debug!("OSC 5113 receive: open failed: {error}");
        match error {
            HostFileError::NotRegularFile => FtError::PathRefused,
            HostFileError::Open(_) => FtError::ReadFailed,
        }
    })?;
    let metadata = file.metadata().map_err(|error| {
        tracing::debug!(
            "OSC 5113 receive: stat of the open file failed: {:?}",
            error.kind()
        );
        FtError::ReadFailed
    })?;
    if !same_object(&metadata, entry) {
        tracing::debug!("OSC 5113 receive: the opened file is not what was listed");
        return Err(FtError::PathRefused);
    }
    Ok(file)
}

/// The target of the listed symlink as wire text (`/` as the separator, a
/// Windows drive as `/C:/`), relative or absolute. A target that cannot be
/// written that way is refused. Uncompressed it must fit in one packet.
fn link_text(entry: &ListedEntry, compression: FtCompression) -> Result<Opened, FtError> {
    let target = fs::read_link(&entry.path).map_err(|error| {
        tracing::debug!("OSC 5113 receive: read link failed: {:?}", error.kind());
        FtError::ReadFailed
    })?;
    let Some(text) = wire_link_target(&target) else {
        return Err(FtError::PathRefused);
    };
    match compression {
        FtCompression::None => {
            if text.len() > MAX_FT_DATA_BYTES {
                return Err(FtError::ReadFailed);
            }
            Ok(Opened::Text(text.as_bytes().to_vec()))
        }
        // A client that asked for zlib inflates whatever it receives for the
        // file, so the text is compressed like file data: one packet when the
        // stream fits in one, more otherwise.
        FtCompression::Zlib => {
            let reader = ChunkReader::new(std::io::Cursor::new(text.as_bytes().to_vec()));
            Ok(Opened::File(DataStream::ZlibText(Box::new(
                ZlibStream::new(reader),
            ))))
        }
    }
}

/// Open the listed regular file `entry` to make its delta against
/// `signature`, after checking that the path still names what was listed.
///
/// The checks are those of [`open_entry`]; a delta is only ever made from a
/// regular file.
fn open_delta(
    entry: &ListedEntry,
    signature: Signature,
    compression: FtCompression,
) -> Result<DataStream, FtError> {
    let metadata = look_at(entry)?;
    if entry.kind != FtFileType::Regular || !metadata.file_type().is_file() {
        tracing::debug!("OSC 5113 receive: a path is no longer the kind that was listed");
        return Err(FtError::PathRefused);
    }
    let file = open_listed_file(entry)?;
    let generator = DeltaGenerator::new(signature, file).map_err(|error| {
        tracing::debug!("OSC 5113 receive: no delta generator: {error}");
        FtError::InvalidData
    })?;
    Ok(DataStream::Delta(Box::new(DeltaStream::new(
        generator,
        compression,
    ))))
}

/// The error that answers a signature that could not be taken: one over the
/// cap is too large, anything else is malformed.
const fn signature_failure(error: RsyncError) -> FtError {
    match error {
        RsyncError::TooLarge => FtError::SignatureTooLarge,
        _ => FtError::InvalidData,
    }
}

/// Where a data job has got to.
enum DataPhase {
    /// Not started: nothing is open.
    Waiting,
    /// A delta was asked for and the client's signature is still arriving.
    Collecting(Box<SignatureParser>),
    /// The signature is complete; nothing is open until the job's turn.
    Received(Box<Signature>),
    /// The signature was refused; the job says so at its turn.
    Failed(FtError),
    /// The file is open and its packets are being produced.
    Reading(Box<DataStream>),
    /// Everything has been sent, or the file has failed.
    Done,
}

/// What handing a data packet to a job that may be collecting a signature
/// came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureIntake {
    /// The job is not collecting a signature: the packet is not for it.
    NotCollecting,
    /// The packet was taken and more is expected.
    Taken,
    /// The packet ended the signature, which is complete.
    Complete,
    /// The signature was refused: the job drops what it had and answers with
    /// an error at its turn.
    Refused,
}

/// What a data job did when it was asked to go on.
#[derive(Debug)]
pub enum DataStep {
    /// A reply to send; the job has more.
    Reply(FtReply),
    /// The reply that ends the job.
    Last(FtReply),
    /// The job has done its share of work for this turn.
    Yield,
    /// The job is over and has nothing to say (its error is one the client's
    /// `q` level suppresses).
    Silent,
    /// The job is waiting for the client's signature and can send nothing
    /// until it has all of it.
    Pending,
}

/// The data of one listed entry, as work for a session's paced source.
///
/// The job holds the entry's position in the session's listing and no file:
/// the file is opened when the job reaches the front of the queue, and closed
/// when its last packet is out, so a session holds at most one.
pub struct DataJob {
    id: SafeString,
    fid: SafeString,
    quiet: FtQuiet,
    position: usize,
    compression: FtCompression,
    phase: DataPhase,
    /// Signature bytes this job holds in memory, counted from the first packet
    /// until the job ends.
    signature_bytes: u64,
    /// The work the job's stream has done, kept after the stream is gone.
    #[cfg(any(test, feature = "test-utils"))]
    work: u64,
}

impl std::fmt::Debug for DataJob {
    /// Names nothing: the job stands for a local file.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataJob").finish_non_exhaustive()
    }
}

impl DataJob {
    /// The data of entry `position` of the session's listing, for file `fid`
    /// of session `id`, whose client wants `quiet` replies.
    #[must_use]
    pub const fn new(
        id: SafeString,
        fid: SafeString,
        quiet: FtQuiet,
        position: usize,
        compression: FtCompression,
    ) -> Self {
        Self {
            id,
            fid,
            quiet,
            position,
            compression,
            phase: DataPhase::Waiting,
            signature_bytes: 0,
            #[cfg(any(test, feature = "test-utils"))]
            work: 0,
        }
    }

    /// The delta of entry `position` of the session's listing against a
    /// signature the client is yet to send, for file `fid` of session `id`.
    /// `compression` applies to the delta only, and the signature may carry at
    /// most `signature_cap` bytes.
    #[must_use]
    pub fn awaiting_signature(
        id: SafeString,
        fid: SafeString,
        quiet: FtQuiet,
        position: usize,
        compression: FtCompression,
        signature_cap: u64,
    ) -> Self {
        Self {
            id,
            fid,
            quiet,
            position,
            compression,
            phase: DataPhase::Collecting(Box::new(SignatureParser::with_cap(signature_cap))),
            signature_bytes: 0,
            #[cfg(any(test, feature = "test-utils"))]
            work: 0,
        }
    }

    /// The work the job has done so far, in bytes: read from its file or, for
    /// a delta, the generator's work. Kept after the job's file is closed.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub const fn work(&self) -> u64 {
        self.work
    }

    /// Whether the job is waiting for packets of the signature for `fid`.
    #[must_use]
    pub fn is_collecting(&self, fid: &SafeString) -> bool {
        self.fid == *fid && matches!(self.phase, DataPhase::Collecting(_))
    }

    /// What the signature the job holds costs the pane's signature budget
    /// (see [`signature_charge`]): the memory its parsed entries can occupy.
    #[must_use]
    pub const fn signature_held(&self) -> u64 {
        self.signature_bytes
    }

    /// Take one packet of the signature: the bytes of `data`, the last packet
    /// if `end` says so. `room` is how many more bytes the session may hold
    /// across all of its signatures.
    ///
    /// A packet that is over `room`, malformed or the cause of a bad
    /// signature is refused, and then so is every later one: the job answers
    /// with the error at its turn and holds nothing.
    pub fn take_signature(&mut self, data: &FtData, end: FtDataEnd, room: u64) -> SignatureIntake {
        match std::mem::replace(&mut self.phase, DataPhase::Done) {
            DataPhase::Collecting(parser) => self.collect(parser, data, end, room),
            other => {
                self.phase = other;
                SignatureIntake::NotCollecting
            }
        }
    }

    /// Feed `data` to `parser`, which was taken out of the job's phase.
    fn collect(
        &mut self,
        mut parser: Box<SignatureParser>,
        data: &FtData,
        end: FtDataEnd,
        room: u64,
    ) -> SignatureIntake {
        let bytes: &[u8] = match data {
            FtData::Absent => &[],
            FtData::Bytes(bytes) => bytes,
            FtData::Invalid => return self.refuse(FtError::InvalidData),
        };
        let cost = signature_charge(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        if cost > room {
            tracing::debug!("OSC 5113 receive: the signatures held are over the cap");
            return self.refuse(FtError::SignatureTooLarge);
        }
        if let Err(error) = parser.feed(bytes) {
            tracing::debug!("OSC 5113 receive: a signature was refused: {error}");
            return self.refuse(signature_failure(error));
        }
        self.signature_bytes = self.signature_bytes.saturating_add(cost);
        match end {
            FtDataEnd::More => {
                self.phase = DataPhase::Collecting(parser);
                SignatureIntake::Taken
            }
            FtDataEnd::Last => match parser.finish() {
                Ok(signature) => {
                    self.phase = DataPhase::Received(Box::new(signature));
                    SignatureIntake::Complete
                }
                Err(error) => {
                    tracing::debug!("OSC 5113 receive: a signature was refused: {error}");
                    self.refuse(signature_failure(error))
                }
            },
        }
    }

    /// Drop the signature collected so far; the job fails with `error` at its
    /// turn.
    fn refuse(&mut self, error: FtError) -> SignatureIntake {
        self.phase = DataPhase::Failed(error);
        self.signature_bytes = 0;
        SignatureIntake::Refused
    }

    /// Go on: open the file, or produce its next packet. `listing` is the
    /// session's.
    pub fn step(&mut self, listing: Option<&Listing>) -> DataStep {
        loop {
            match std::mem::replace(&mut self.phase, DataPhase::Done) {
                DataPhase::Done => return DataStep::Silent,
                DataPhase::Failed(error) => return self.fail(error),
                DataPhase::Collecting(parser) => {
                    self.phase = DataPhase::Collecting(parser);
                    return DataStep::Pending;
                }
                DataPhase::Received(signature) => {
                    let opened = listing
                        .and_then(|listing| listing.entries.get(self.position))
                        .ok_or(FtError::PathRefused)
                        .and_then(|entry| open_delta(entry, *signature, self.compression));
                    match opened {
                        Ok(stream) => self.phase = DataPhase::Reading(Box::new(stream)),
                        Err(error) => return self.fail(error),
                    }
                }
                DataPhase::Waiting => {
                    let opened = listing
                        .and_then(|listing| listing.entries.get(self.position))
                        .ok_or(FtError::PathRefused)
                        .and_then(|entry| open_entry(entry, self.compression));
                    match opened {
                        Ok(Opened::File(stream)) => {
                            self.phase = DataPhase::Reading(Box::new(stream));
                        }
                        Ok(Opened::Text(text)) => {
                            return DataStep::Last(self.packet(text, FtDataEnd::Last));
                        }
                        Err(error) => return self.fail(error),
                    }
                }
                DataPhase::Reading(mut stream) => {
                    #[cfg(any(test, feature = "test-utils"))]
                    let before = stream.work();
                    let next = stream.next_packet();
                    #[cfg(any(test, feature = "test-utils"))]
                    {
                        self.work = self
                            .work
                            .saturating_add(stream.work().saturating_sub(before));
                    }
                    match next {
                        Ok(StreamStep::Packet(chunk, FtDataEnd::More)) => {
                            self.phase = DataPhase::Reading(stream);
                            return DataStep::Reply(self.packet(chunk, FtDataEnd::More));
                        }
                        Ok(StreamStep::Packet(chunk, FtDataEnd::Last)) => {
                            return DataStep::Last(self.packet(chunk, FtDataEnd::Last));
                        }
                        Ok(StreamStep::Yield) => {
                            self.phase = DataPhase::Reading(stream);
                            return DataStep::Yield;
                        }
                        Err(error) => return self.fail(error),
                    }
                }
            }
        }
    }

    fn packet(&self, chunk: Vec<u8>, end: FtDataEnd) -> FtReply {
        FtReply::Data {
            id: self.id.clone(),
            file_id: self.fid.clone(),
            chunk,
            end,
        }
    }

    /// End the job with `error` for its file, unless `q` hides errors.
    fn fail(&self, error: FtError) -> DataStep {
        let reply = failure(&self.id, &self.fid, error);
        if self.quiet.allows(reply.class()) {
            DataStep::Last(reply)
        } else {
            DataStep::Silent
        }
    }
}

/// The status a refused data request is answered with, or `None` when the
/// client's `q` level hides errors.
#[must_use]
pub fn refusal(
    id: &SafeString,
    fid: &SafeString,
    quiet: FtQuiet,
    error: FtError,
) -> Option<FtReply> {
    let reply = failure(id, fid, error);
    quiet.allows(reply.class()).then_some(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader that yields what it holds `step` bytes at a time, then fails.
    struct Flaky {
        left: Vec<u8>,
        step: usize,
        interrupt_first: bool,
    }

    impl Read for Flaky {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.interrupt_first {
                self.interrupt_first = false;
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            if self.left.is_empty() {
                return Err(std::io::Error::other("the disk is gone"));
            }
            let take = self.step.min(buf.len()).min(self.left.len());
            let rest = self.left.split_off(take);
            buf[..take].copy_from_slice(&self.left);
            self.left = rest;
            Ok(take)
        }
    }

    fn flaky(len: usize, step: usize) -> Flaky {
        Flaky {
            left: vec![7; len],
            step,
            interrupt_first: false,
        }
    }

    /// A reader of `len` bytes that ends cleanly.
    struct Finite(std::io::Cursor<Vec<u8>>);

    impl Read for Finite {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(buf)
        }
    }

    #[test]
    fn a_chunk_is_filled_across_short_reads_and_an_interrupted_one() {
        let mut reader = ChunkReader::new(Flaky {
            left: vec![7; MAX_FT_DATA_BYTES + 10],
            step: 3,
            interrupt_first: true,
        });

        let chunk = reader.chunk().expect("a full chunk");

        assert_eq!(chunk.len(), MAX_FT_DATA_BYTES, "short reads are joined");
    }

    #[test]
    fn the_bytes_read_are_counted_whether_the_chunk_succeeds_or_a_later_read_fails() {
        let mut ok = ChunkReader::new(Finite(std::io::Cursor::new(vec![1; 3000])));
        assert_eq!(ok.chunk().expect("a chunk").len(), 3000);
        assert_eq!(ok.read, 3000, "a successful chunk is counted");
        assert_eq!(ok.chunk().expect("the end").len(), 0);
        assert_eq!(ok.read, 3000, "end of file counts nothing");

        // 1500 bytes arrive, then the read fails: the 1500 were read.
        let mut failing = ChunkReader::new(flaky(1500, 500));
        assert_eq!(failing.chunk().err(), Some(FtError::ReadFailed));
        assert_eq!(failing.read, 1500, "progress before a failure is counted");
    }

    #[test]
    fn a_read_error_fails_the_plain_stream_with_read_failed() {
        // The first chunk and the one read ahead both succeed; the file then
        // fails in the middle of its data.
        let mut stream = PlainStream {
            reader: ChunkReader::new(flaky(MAX_FT_DATA_BYTES, 1000)),
            held: None,
        };

        // The error is met reading ahead, so it is reported before any packet
        // is handed out: the client never gets data it cannot finish.
        assert_eq!(stream.next_packet().err(), Some(FtError::ReadFailed));
    }

    #[test]
    fn a_read_error_after_a_packet_still_fails_the_file() {
        let mut stream = PlainStream {
            reader: ChunkReader::new(flaky(2 * MAX_FT_DATA_BYTES, 1 << 20)),
            held: None,
        };

        let first = stream.next_packet().expect("the first packet");
        assert!(matches!(first, StreamStep::Packet(_, FtDataEnd::More)));
        assert_eq!(stream.next_packet().err(), Some(FtError::ReadFailed));
    }

    #[test]
    fn a_read_error_fails_the_zlib_stream_with_read_failed() {
        let mut stream = ZlibStream::new(ChunkReader::new(flaky(0, 1)));

        assert_eq!(stream.next_packet().err(), Some(FtError::ReadFailed));
    }

    #[test]
    fn the_last_chunk_of_a_file_is_known_to_be_the_last_without_a_trailing_empty_one() {
        for (len, packets) in [(0, 1), (1, 1), (4096, 1), (4097, 2), (8192, 2), (8193, 3)] {
            let mut stream = PlainStream {
                reader: ChunkReader::new(Finite(std::io::Cursor::new(vec![1; len]))),
                held: None,
            };
            let mut seen = Vec::new();
            loop {
                match stream.next_packet().expect("a packet") {
                    StreamStep::Packet(chunk, FtDataEnd::More) => seen.push(chunk.len()),
                    StreamStep::Packet(chunk, FtDataEnd::Last) => {
                        seen.push(chunk.len());
                        break;
                    }
                    StreamStep::Yield => panic!("a plain stream does not yield"),
                }
            }
            assert_eq!(seen.len(), packets, "{len} bytes");
            assert_eq!(seen.iter().sum::<usize>(), len);
            assert!(seen.iter().all(|&n| n <= MAX_FT_DATA_BYTES));
        }
    }

    /// The signature of `old` and its parsed form.
    fn signature_of(old: &[u8]) -> (Vec<u8>, Signature) {
        let len = u64::try_from(old.len()).unwrap_or(u64::MAX);
        let mut writer = super::super::rsync::SignatureWriter::new(
            std::io::Cursor::new(old.to_vec()),
            super::super::rsync::default_block_size(len),
        )
        .expect("a writer");
        let mut bytes = Vec::new();
        while writer.fill(&mut bytes, 1 << 20).expect("a signature") == Progress::More {}
        let mut parser = SignatureParser::new();
        parser.feed(&bytes).expect("a valid signature");
        (bytes, parser.finish().expect("a complete signature"))
    }

    fn job(cap: u64) -> DataJob {
        DataJob::awaiting_signature(
            SafeString::new("s").expect("id"),
            SafeString::new("f").expect("fid"),
            FtQuiet::Verbose,
            0,
            FtCompression::None,
            cap,
        )
    }

    fn bytes(data: &[u8]) -> FtData {
        FtData::Bytes(data.to_vec())
    }

    #[test]
    fn a_job_takes_its_signature_in_pieces_and_is_complete_at_end_data() {
        let (signature, _) = signature_of(&[7; 5000]);
        let mut job = job(1 << 20);
        let fid = SafeString::new("f").expect("fid");
        assert!(job.is_collecting(&fid));
        assert!(!job.is_collecting(&SafeString::new("g").expect("fid")));

        let (head, tail) = signature.split_at(30);
        assert_eq!(
            job.take_signature(&bytes(head), FtDataEnd::More, 1 << 20),
            SignatureIntake::Taken
        );
        // 30 bytes of stream are charged at 32 bytes per 20 (twice the 16-byte
        // parsed entry): ceil(30 * 32 / 20) = 48.
        assert_eq!(job.signature_held(), 48);
        assert!(matches!(job.step(None), DataStep::Pending));
        assert_eq!(
            job.take_signature(&bytes(tail), FtDataEnd::Last, 1 << 20),
            SignatureIntake::Complete
        );
        assert!(
            !job.is_collecting(&fid),
            "a complete signature takes no more"
        );
        assert_eq!(
            job.take_signature(&bytes(b"late"), FtDataEnd::More, 1 << 20),
            SignatureIntake::NotCollecting
        );
        assert_eq!(
            job.signature_held(),
            signature_charge(u64::try_from(signature.len()).unwrap_or(0)),
            "the two packets are charged at the same rate as one"
        );
    }

    #[test]
    fn a_plain_job_is_never_collecting() {
        let mut job = DataJob::new(
            SafeString::new("s").expect("id"),
            SafeString::new("f").expect("fid"),
            FtQuiet::Verbose,
            0,
            FtCompression::None,
        );

        assert!(!job.is_collecting(&SafeString::new("f").expect("fid")));
        assert_eq!(
            job.take_signature(&bytes(b"x"), FtDataEnd::More, 1 << 20),
            SignatureIntake::NotCollecting
        );
        assert_eq!(job.signature_held(), 0);
    }

    #[test]
    fn a_refused_signature_holds_nothing_and_fails_at_the_jobs_turn() {
        let (signature, _) = signature_of(&[7; 5000]);
        for (name, prefix, data, room, expected) in [
            (
                "over the room",
                &signature[..20],
                bytes(&signature),
                5,
                FtError::SignatureTooLarge,
            ),
            (
                "not base64",
                &signature[..20],
                FtData::Invalid,
                1 << 20,
                FtError::InvalidData,
            ),
            (
                "bad header",
                &signature[..0],
                bytes(&[9; 12]),
                1 << 20,
                FtError::InvalidData,
            ),
        ] {
            let mut job = job(1 << 20);
            assert_ne!(
                job.take_signature(&bytes(prefix), FtDataEnd::More, 1 << 20),
                SignatureIntake::Refused,
                "{name}"
            );

            assert_eq!(
                job.take_signature(&data, FtDataEnd::More, room),
                SignatureIntake::Refused,
                "{name}"
            );

            assert_eq!(job.signature_held(), 0, "{name}");
            assert!(
                matches!(job.step(None), DataStep::Last(reply) if reply == failure(
                    &SafeString::new("s").expect("id"),
                    &SafeString::new("f").expect("fid"),
                    expected,
                )),
                "{name}"
            );
        }
    }

    #[test]
    fn the_signature_cap_is_the_jobs_own_as_well_as_the_sessions() {
        let (signature, _) = signature_of(&[7; 5000]);
        let mut job = job(100);

        assert_eq!(
            job.take_signature(&bytes(&signature[..100]), FtDataEnd::More, u64::MAX),
            SignatureIntake::Taken,
            "exactly the cap"
        );
        assert_eq!(
            job.take_signature(&bytes(&signature[100..101]), FtDataEnd::More, u64::MAX),
            SignatureIntake::Refused,
            "one byte past it"
        );
    }

    /// A delta stream for a file that reads as `flaky(len, step)` against the
    /// signature of `old`.
    fn failing_delta(compression: FtCompression) -> DeltaStream<Flaky> {
        let (_, signature) = signature_of(&[3; 1000]);
        let generator = DeltaGenerator::new(signature, flaky(5000, 100)).expect("a generator");
        DeltaStream::new(generator, compression)
    }

    #[test]
    fn a_read_error_while_making_a_delta_fails_the_file_with_read_failed() {
        for compression in [FtCompression::None, FtCompression::Zlib] {
            let mut stream = failing_delta(compression);
            let mut outcome = Ok(());
            for _ in 0..100 {
                match stream.next_packet() {
                    Ok(StreamStep::Packet(_, FtDataEnd::Last)) => break,
                    Ok(_) => {}
                    Err(error) => {
                        outcome = Err(error);
                        break;
                    }
                }
            }
            assert_eq!(outcome, Err(FtError::ReadFailed));
        }
    }

    #[test]
    fn a_delta_stream_ends_its_last_packet_with_end_data_and_never_sends_an_empty_one() {
        for compression in [FtCompression::None, FtCompression::Zlib] {
            let (_, signature) = signature_of(&[3; 1000]);
            let source = Finite(std::io::Cursor::new(vec![3; 1000]));
            let generator = DeltaGenerator::new(signature, source).expect("a generator");
            let mut stream = DeltaStream::new(generator, compression);
            let mut sent = Vec::new();
            loop {
                match stream.next_packet().expect("a packet") {
                    StreamStep::Packet(chunk, FtDataEnd::More) => sent.push(chunk),
                    StreamStep::Packet(chunk, FtDataEnd::Last) => {
                        sent.push(chunk);
                        break;
                    }
                    StreamStep::Yield => {}
                }
            }
            assert!(sent.iter().all(|chunk| !chunk.is_empty()));
            assert!(sent.iter().all(|chunk| chunk.len() <= MAX_FT_DATA_BYTES));
        }
    }

    /// A signature of one block of the largest size whose weak hash matches
    /// a run of zeros and whose strong hash matches nothing, so that every
    /// window of a zero source costs a whole block hash and never matches.
    fn zeros_that_never_confirm() -> Signature {
        let block = super::super::rsync::MAX_RSYNC_BLOCK_SIZE;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend_from_slice(&block.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0x0bad_5eed_0bad_5eed_u64.to_le_bytes());
        let mut parser = SignatureParser::new();
        parser.feed(&bytes).expect("a valid signature");
        parser.finish().expect("a complete signature")
    }

    #[test]
    fn a_delta_that_hashes_a_block_per_byte_yields_after_bounded_work() {
        // Reading barely advances while every position hashes a full block,
        // so pacing on input alone would let one pump hash without end.
        let block = u64::from(super::super::rsync::MAX_RSYNC_BLOCK_SIZE);
        let one_step = 2 * block + 1;
        for compression in [FtCompression::None, FtCompression::Zlib] {
            let source = Finite(std::io::Cursor::new(vec![0; 5 << 20]));
            let generator =
                DeltaGenerator::new(zeros_that_never_confirm(), source).expect("a generator");
            let mut stream = DeltaStream::new(generator, compression);

            for call in 0..4 {
                let before = stream.generator.work_done();
                let step = stream.next_packet().expect("a step");
                let grown = stream.generator.work_done() - before;
                assert!(
                    matches!(step, StreamStep::Yield),
                    "{compression:?} call {call}: nothing is complete yet"
                );
                assert!(
                    grown <= DELTA_WORK_PER_YIELD + one_step,
                    "{compression:?} call {call}: {grown} bytes of work"
                );
            }
            assert!(stream.generator.input_read() <= 5 << 20);
        }
    }

    #[test]
    fn data_requests_are_capped_and_a_repeated_id_is_refused_even_at_the_cap() {
        let fid = |n: usize| SafeString::new(&format!("d{n}")).expect("a fid");
        let mut requests = DataRequests::default();

        for n in 0..MAX_FT_DATA_REQUESTS {
            assert_eq!(requests.admit(&fid(n)), Ok(()), "request {n}");
        }

        assert_eq!(
            requests.admit(&fid(MAX_FT_DATA_REQUESTS)),
            Err(FtError::TooManyFiles),
            "one past the cap"
        );
        assert_eq!(
            requests.admit(&fid(0)),
            Err(FtError::DuplicateFileId),
            "a repeat is a duplicate, not a cap error"
        );
    }
}
