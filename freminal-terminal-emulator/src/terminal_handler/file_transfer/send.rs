// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The files an accepted send session receives.
//!
//! A [`SendTransfer`] is what the client's `file`, `data`, `end_data` and
//! `finish` commands act on once the user has agreed. Each `fid` is one
//! [`SendFile`]: a regular file being staged in a temporary file beside its
//! destination, a directory, or a link whose target is still being collected.
//! Nothing a regular file receives reaches its destination until `finish`.
//! `finish` then does four things in order: it renames the finished temporary
//! files into place, makes the hard links, makes the symbolic links, and
//! applies directory and symlink metadata (a file's own metadata is set on
//! its temporary file before the rename). A file that never finished is
//! deleted with the session.
//!
//! A link's target is checked when its data ends, but the link is only made
//! at `finish`, after every file it could point to has landed. No symlink
//! exists while the session still writes, so a link sent earlier can never
//! redirect a later write; and `finish` itself refuses a symlink whose
//! destination is, or contains, the destination of another entry of the
//! session.
//!
//! Data is untrusted: a `zip=zlib` file is inflated in steps of at most
//! [`FT_INFLATE_STEP`] bytes however much a packet expands to, each step
//! written before the next is produced, and the number of files a session may
//! name is capped at [`MAX_FT_SEND_FILES`]. Nothing a command carries (a name,
//! a path, data) is logged or sent back.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};

use conv2::ValueFrom;
use flate2::{Decompress, FlushDecompress, Status};
use freminal_common::buffer_states::file_transfer::{
    FtAction, FtCommand, FtCompression, FtData, FtError, FtFileType, FtName, FtQuiet, FtReply,
    FtStatus, FtTransmission, MAX_FT_PATH_BYTES, SafeString,
};

use super::InputHold;
use super::fs_write::{
    DestinationRoot, EntryMetadata, PreparedParent, RsyncBasis, StagedFile, StagedPath,
    apply_directory_metadata, apply_symlink_mtime, ensure_directory, prepare_parent,
    relative_link_target, replace_with_hard_link, replace_with_symlink, resolve_destination,
    translate_link_path,
};
use super::rsync::{DeltaApplier, DeltaStep, PendingDelta, RsyncError};
use super::session::SignatureJob;

/// The most files one send session may name. A client that names more gets
/// `EINVAL` for each one past the limit and nothing is created for it.
pub const MAX_FT_SEND_FILES: usize = 10_000;

/// The most regular files one session may have open at once: temporary files
/// created and not yet finished, each holding a file descriptor.
///
/// The kitten sends one file's data at a time, so a legitimate transfer needs
/// one. A client that interleaves more than this many files is refused (the
/// file that would be the next one fails) rather than allowed to exhaust the
/// descriptors, which the whole GUI process shares.
pub const MAX_FT_OPEN_STAGED_PER_SESSION: usize = 16;

/// The most bytes one inflate step produces. A zlib packet can expand a
/// thousand-fold, so its output is written out in steps of at most this size
/// rather than held whole.
pub const FT_INFLATE_STEP: usize = 64 * 1024;

/// The most bytes a link's target may collect. A target is a path, so this is
/// the path limit plus a little for the `path:` / `fid:` prefix.
const MAX_FT_LINK_TARGET_BYTES: usize = MAX_FT_PATH_BYTES + 16;

/// The directory a new send session writes below: the test-chosen one when
/// there is one, otherwise the user's home. `None` when neither exists, which
/// refuses every file.
#[must_use]
pub fn resolve_root(fixed: Option<&DestinationRoot>) -> Option<DestinationRoot> {
    fixed.cloned().or_else(DestinationRoot::from_env)
}

/// What the handler does with the session after a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendStep {
    /// The session carries on.
    Continue,
    /// The session is over: end it.
    End,
}

/// A streaming zlib (RFC 1950) decoder with a fixed output buffer.
struct Inflater {
    decompress: Decompress,
    buffer: Box<[u8]>,
    /// Whether the stream's end marker has been seen.
    ended: bool,
}

impl std::fmt::Debug for Inflater {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inflater")
            .field("ended", &self.ended)
            .finish_non_exhaustive()
    }
}

impl Inflater {
    fn new() -> Self {
        Self {
            decompress: Decompress::new(true),
            buffer: vec![0; FT_INFLATE_STEP].into_boxed_slice(),
            ended: false,
        }
    }

    /// Inflate `input`, handing each output step (at most [`FT_INFLATE_STEP`]
    /// bytes) to `sink` before the next one is produced.
    ///
    /// A stream that is corrupt, or that has bytes after its end, is
    /// [`FtError::InvalidData`]. Input that ends mid-stream is fine here: more
    /// may follow, and [`Self::has_ended`] says whether the stream is whole.
    fn inflate(
        &mut self,
        mut input: &[u8],
        mut sink: impl FnMut(&[u8]) -> Result<(), FtError>,
    ) -> Result<(), FtError> {
        loop {
            if self.ended {
                return if input.is_empty() {
                    Ok(())
                } else {
                    Err(FtError::InvalidData)
                };
            }
            let before_in = self.decompress.total_in();
            let before_out = self.decompress.total_out();
            let status = self
                .decompress
                .decompress(input, &mut self.buffer, FlushDecompress::None)
                .map_err(|_| FtError::InvalidData)?;
            let consumed = usize::value_from(self.decompress.total_in().saturating_sub(before_in))
                .map_err(|_| FtError::InvalidData)?;
            let produced =
                usize::value_from(self.decompress.total_out().saturating_sub(before_out))
                    .map_err(|_| FtError::InvalidData)?;
            input = input.get(consumed..).unwrap_or(&[]);
            if produced > 0 {
                sink(self.buffer.get(..produced).unwrap_or(&[]))?;
            }
            match status {
                Status::StreamEnd => self.ended = true,
                Status::Ok | Status::BufError => {
                    if consumed == 0 && produced == 0 {
                        // No progress: either more input is needed or the
                        // stream is stuck.
                        return if input.is_empty() {
                            Ok(())
                        } else {
                            Err(FtError::InvalidData)
                        };
                    }
                    if input.is_empty() && produced < self.buffer.len() {
                        return Ok(());
                    }
                }
            }
        }
    }

    /// Whether the stream's end marker has been seen.
    const fn has_ended(&self) -> bool {
        self.ended
    }
}

/// What a link points at, as its data named it and as far as it could be
/// checked without the other files.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LinkSource {
    /// A hard link to the regular file with this `fid`.
    Hard(SafeString),
    /// A symlink to the file with this `fid`, by a path relative to the link.
    Relative(SafeString),
    /// A symlink to the file with this `fid`, by its absolute path.
    Absolute(SafeString),
    /// A symlink to this literal target, already translated for the platform.
    Path(PathBuf),
}

/// Where an entry of the session goes, and the metadata it carries.
#[derive(Debug, Clone)]
struct Placement {
    /// The destination as the client named it, normalised lexically. This is
    /// what the user would call the path, and what an absolute symlink holds.
    lexical: PathBuf,
    /// The destination below its canonical parent directory: where the entry
    /// really is, and what a relative symlink is computed from.
    canonical: PathBuf,
    /// The permissions and modification time the `file` command gave.
    metadata: EntryMetadata,
}

/// One file of a send session, by the `fid` the client gave it.
#[derive(Debug)]
enum SendFile {
    /// A regular file whose destination is checked and whose directories
    /// exist, but whose temporary file is not created until its first data
    /// arrives, so a transfer that names thousands of files holds no
    /// descriptors while it waits.
    Prepared {
        parent: PreparedParent,
        compression: FtCompression,
        metadata: EntryMetadata,
        /// The existing destination, when the client's data is a delta
        /// against it.
        rsync: Option<RsyncBasis>,
    },
    /// A regular file being written to a temporary file.
    Staged {
        staged: StagedFile,
        inflater: Option<Inflater>,
        /// The delta being applied to the old file, when the data is one.
        delta: Option<Box<RsyncDelta>>,
    },
    /// A regular file whose data is complete, waiting for `finish`.
    Finished { staged: StagedPath },
    /// A symbolic or hard link whose target is still arriving.
    Link {
        kind: FtFileType,
        target_bytes: Vec<u8>,
    },
    /// A link whose target is complete and checked, waiting for `finish` to
    /// make it.
    LinkReady { source: LinkSource },
    /// A directory, already created.
    Directory,
    /// A file that failed. Whatever else arrives for it is ignored.
    Failed,
}

impl SendFile {
    /// Whether the file is still receiving, so a lost packet may have been
    /// part of it.
    const fn is_open(&self) -> bool {
        matches!(
            self,
            Self::Prepared { .. } | Self::Staged { .. } | Self::Link { .. }
        )
    }

    /// Whether the file is a regular file, finished or not.
    const fn is_regular(&self) -> bool {
        matches!(
            self,
            Self::Prepared { .. } | Self::Staged { .. } | Self::Finished { .. }
        )
    }

    /// Whether a packet of delta is only partly applied, waiting for the
    /// pump to apply the rest.
    fn is_held(&self) -> bool {
        matches!(
            self,
            Self::Staged { delta: Some(delta), .. } if delta.packet.is_some()
        )
    }

    /// The existing destination the file's data is a delta against, if it is
    /// one.
    const fn rsync_basis(&self) -> Option<&RsyncBasis> {
        match self {
            Self::Prepared {
                rsync: Some(basis), ..
            } => Some(basis),
            _ => None,
        }
    }
}

/// One packet of a delta that is not yet fully applied, and whether it is the
/// last of its file.
#[derive(Debug)]
struct HeldPacket {
    pending: PendingDelta,
    end: ChunkEnd,
}

/// The delta being applied to a file's old content.
///
/// The old file stays open for as long as the delta is being applied, and is
/// closed with it; the temporary file the output goes to is the file's
/// [`StagedFile`], so one staged slot covers both descriptors.
struct RsyncDelta {
    applier: DeltaApplier,
    basis: File,
    /// The packet being applied, while some of it is left.
    packet: Option<HeldPacket>,
}

impl std::fmt::Debug for RsyncDelta {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RsyncDelta")
            .field("packet", &self.packet)
            .finish_non_exhaustive()
    }
}

/// What one step of applying a delta packet came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeltaOutcome {
    /// Work is left in the packet.
    Pending,
    /// The packet is fully applied; it was the last of its file or not.
    Applied(ChunkEnd),
    /// The file fails with this error.
    Failed(FtError),
}

/// The error a failed delta earns. A write or read that failed is the file
/// system's; everything else is a delta that is not valid for its old file.
fn delta_error(error: RsyncError) -> FtError {
    tracing::debug!("OSC 5113 rsync: delta failed: {error}");
    match error {
        RsyncError::Io(_) => FtError::WriteFailed,
        RsyncError::BadHeader
        | RsyncError::BadEntry
        | RsyncError::BadOp
        | RsyncError::BlockOutOfRange
        | RsyncError::TooLarge
        | RsyncError::OutputTooLarge
        | RsyncError::HashMismatch
        | RsyncError::MissingHash
        | RsyncError::Truncated => FtError::InvalidDelta,
    }
}

impl RsyncDelta {
    /// Open the old file and start a delta against it. A basis that is no
    /// longer the file the signature described is a failed write: the delta
    /// would be applied to something else.
    fn open(basis: &RsyncBasis) -> Result<Self, FtError> {
        let file = basis.open(FtError::WriteFailed)?;
        let applier = DeltaApplier::new(basis.size(), basis.block_size()).map_err(delta_error)?;
        Ok(Self {
            applier,
            basis: file,
            packet: None,
        })
    }

    /// Apply one bounded step (about a megabyte of copying at most) of the
    /// current packet, writing the output to `staged`.
    fn step(&mut self, staged: &mut StagedFile) -> DeltaOutcome {
        let Some(packet) = &mut self.packet else {
            return DeltaOutcome::Failed(FtError::InvalidData);
        };
        let mut sink = |bytes: &[u8]| {
            staged
                .write_all(bytes)
                .map(|_| ())
                .map_err(|_| RsyncError::Io(std::io::ErrorKind::Other))
        };
        match packet
            .pending
            .step(&mut self.applier, &mut self.basis, &mut sink)
        {
            Ok(DeltaStep::More) => DeltaOutcome::Pending,
            Ok(DeltaStep::Done) => {
                let end = packet.end;
                self.packet = None;
                DeltaOutcome::Applied(end)
            }
            Err(error) => DeltaOutcome::Failed(delta_error(error)),
        }
    }
}

/// One entry of the table: the file, and where it goes when it has a
/// destination (a file refused at its `file` command has none).
#[derive(Debug)]
struct Entry {
    fid: SafeString,
    file: SendFile,
    place: Option<Placement>,
}

/// The files of a session in the order their `file` commands arrived, found
/// by `fid`.
///
/// Order matters: files are committed and failed in arrival order, so two
/// files naming one destination end with the later one's content, and replies
/// come in a fixed order.
#[derive(Debug, Default)]
struct FileTable {
    entries: Vec<Entry>,
    index: HashMap<SafeString, usize>,
}

impl FileTable {
    fn contains(&self, fid: &SafeString) -> bool {
        self.index.contains_key(fid)
    }

    const fn len(&self) -> usize {
        self.entries.len()
    }

    /// Add `file` after every file already present. `fid` must not be in the
    /// table; a second insert of one `fid` is ignored.
    fn push(&mut self, fid: SafeString, file: SendFile, place: Option<Placement>) {
        if self.index.contains_key(&fid) {
            return;
        }
        self.index.insert(fid.clone(), self.entries.len());
        self.entries.push(Entry { fid, file, place });
    }

    fn entry(&self, fid: &SafeString) -> Option<&Entry> {
        self.entries.get(*self.index.get(fid)?)
    }

    fn get_mut(&mut self, fid: &SafeString) -> Option<&mut SendFile> {
        let at = *self.index.get(fid)?;
        self.entries.get_mut(at).map(|entry| &mut entry.file)
    }

    /// Put `file` in the place of the one `fid` names, returning that one.
    fn replace(&mut self, fid: &SafeString, file: SendFile) -> Option<SendFile> {
        self.get_mut(fid)
            .map(|current| std::mem::replace(current, file))
    }

    fn iter_mut(&mut self) -> impl Iterator<Item = (&SafeString, &mut SendFile)> {
        self.entries
            .iter_mut()
            .map(|entry| (&entry.fid, &mut entry.file))
    }

    /// Whether what `source` refers to is in the table as a link may need it.
    ///
    /// A hard link needs a regular file. A symlink needs any entry that has
    /// not failed, since only its destination is used. A link to itself finds
    /// nothing: the entry being completed is not in the table meanwhile.
    fn check_references(&self, source: &LinkSource) -> Result<(), FtError> {
        let found = match source {
            LinkSource::Hard(target) => self
                .entry(target)
                .is_some_and(|entry| entry.file.is_regular()),
            LinkSource::Relative(target) | LinkSource::Absolute(target) => {
                self.entry(target).is_some_and(|entry| {
                    entry.place.is_some() && !matches!(entry.file, SendFile::Failed)
                })
            }
            LinkSource::Path(_) => true,
        };
        if found {
            Ok(())
        } else {
            Err(FtError::UnknownLinkTarget)
        }
    }
}

/// A `status` reply about file `fid` of session `id`.
fn file_status(id: &SafeString, fid: &SafeString, status: FtStatus, size: Option<u64>) -> FtReply {
    FtReply::Status {
        id: id.clone(),
        file_id: Some(fid.clone()),
        status,
        size,
        transmission: None,
        name: None,
    }
}

/// An error reply about file `fid`.
fn file_error(id: &SafeString, fid: &SafeString, error: FtError) -> FtReply {
    tracing::debug!("OSC 5113 send: file failed: {error:?}");
    file_status(id, fid, FtStatus::Error(error), None)
}

/// A session-level error reply: no `fid`.
fn session_error(id: &SafeString, error: FtError) -> FtReply {
    tracing::debug!("OSC 5113 send: session error: {error:?}");
    FtReply::Status {
        id: id.clone(),
        file_id: None,
        status: FtStatus::Error(error),
        size: None,
        transmission: None,
        name: None,
    }
}

/// Whether the packet that carries a chunk is the last of its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkEnd {
    /// `ac=data`.
    More,
    /// `ac=end_data`.
    Last,
}

/// The state of one accepted send session.
#[derive(Debug)]
pub struct SendTransfer {
    /// Where files may go; `None` when home is unknown, so every file is
    /// refused.
    root: Option<DestinationRoot>,
    files: FileTable,
    /// How many files are [`SendFile::Staged`] now.
    open_staged: usize,
    /// The destinations of the symlinks this session has made, so a path
    /// through one is never written to.
    ///
    /// Symlinks are only made by `finish`, which ends the session, so the
    /// list is empty for every `file` command and the checks that take it
    /// refuse nothing during the session. It is passed anyway so that the
    /// guarantee does not depend on when links are made: `finish` fills it
    /// and consults it before touching a directory.
    session_symlinks: Vec<PathBuf>,
    /// The file whose delta has a packet only partly applied, if any. At most
    /// one: the session's input waits until it is done.
    held: Option<SafeString>,
}

impl SendTransfer {
    /// A session that writes below `root`.
    #[must_use]
    pub fn new(root: Option<DestinationRoot>) -> Self {
        Self {
            root,
            files: FileTable::default(),
            open_staged: 0,
            session_symlinks: Vec::new(),
            held: None,
        }
    }

    /// Whether a packet is partly applied, so that the program's output must
    /// wait for [`Self::resume`] to finish it.
    #[must_use]
    pub const fn hold(&self) -> InputHold {
        if self.held.is_some() {
            InputHold::Held
        } else {
            InputHold::Flowing
        }
    }

    /// Apply a `file`, `data`, `end_data` or `finish` command, appending the
    /// replies it earns to `out` and the signatures it asks for to `jobs`.
    ///
    /// `quiet` is the session's `q` level: a delta is offered only when the
    /// client hears every reply, since a client that asked for silence has no
    /// way to be told the transfer is a delta.
    pub fn apply(
        &mut self,
        id: &SafeString,
        command: &FtCommand,
        quiet: FtQuiet,
        out: &mut Vec<FtReply>,
        jobs: &mut Vec<SignatureJob>,
    ) -> SendStep {
        match command.action {
            FtAction::File => self.start_file(id, command, quiet, out, jobs),
            FtAction::Data => self.receive_chunk(id, command, ChunkEnd::More, out),
            FtAction::EndData => self.receive_chunk(id, command, ChunkEnd::Last, out),
            FtAction::Finish => {
                self.finish(id, out);
                return SendStep::End;
            }
            FtAction::Send | FtAction::Receive | FtAction::Cancel | FtAction::Status => {}
        }
        SendStep::Continue
    }

    /// Apply one more bounded step of the packet that is partly applied,
    /// appending any reply it earns to `out`. Returns whether work is still
    /// left.
    pub fn resume(&mut self, id: &SafeString, out: &mut Vec<FtReply>) -> InputHold {
        let Some(fid) = self.held.clone() else {
            return InputHold::Flowing;
        };
        let Some(current) = self.files.replace(&fid, SendFile::Failed) else {
            self.held = None;
            return InputHold::Flowing;
        };
        let was_staged = matches!(current, SendFile::Staged { .. });
        let (next, reply) = match current {
            SendFile::Staged {
                staged,
                inflater,
                delta: Some(delta),
            } => step_delta(id, &fid, staged, inflater, delta),
            other => (other, None),
        };
        let still_held = next.is_held();
        let is_staged = matches!(next, SendFile::Staged { .. });
        self.files.replace(&fid, next);
        self.count_staged(was_staged, is_staged);
        out.extend(reply);
        if still_held {
            InputHold::Held
        } else {
            self.held = None;
            InputHold::Flowing
        }
    }

    /// Keep the count of staged files right after a file changed state.
    const fn count_staged(&mut self, was_staged: bool, is_staged: bool) {
        match (was_staged, is_staged) {
            (false, true) => self.open_staged = self.open_staged.saturating_add(1),
            (true, false) => self.open_staged = self.open_staged.saturating_sub(1),
            (true, true) | (false, false) => {}
        }
    }

    /// A packet of the session was lost (over the size cap, or cut short):
    /// every file still receiving fails with `error`, as what remains of it
    /// would otherwise complete short.
    pub fn fail_open(&mut self, id: &SafeString, error: FtError, out: &mut Vec<FtReply>) {
        for (fid, file) in self.files.iter_mut() {
            if file.is_open() {
                if matches!(file, SendFile::Staged { .. }) {
                    self.open_staged = self.open_staged.saturating_sub(1);
                }
                *file = SendFile::Failed;
                out.push(file_error(id, fid, error));
            }
        }
        self.held = None;
    }

    fn start_file(
        &mut self,
        id: &SafeString,
        command: &FtCommand,
        quiet: FtQuiet,
        out: &mut Vec<FtReply>,
        jobs: &mut Vec<SignatureJob>,
    ) {
        let Some(fid) = command.file_id.as_ref() else {
            tracing::debug!("OSC 5113 send: file command without a file id; ignored");
            return;
        };
        if self.files.contains(fid) {
            out.push(file_error(id, fid, FtError::DuplicateFileId));
            return;
        }
        if self.files.len() >= MAX_FT_SEND_FILES {
            out.push(file_error(id, fid, FtError::TooManyFiles));
            return;
        }
        match self.open(command, quiet) {
            Ok((file, status, place)) => {
                let basis = file.rsync_basis().cloned();
                let transmission = basis.as_ref().map(|_| FtTransmission::Rsync);
                self.files.push(fid.clone(), file, Some(place));
                out.push(FtReply::Status {
                    id: id.clone(),
                    file_id: Some(fid.clone()),
                    status,
                    size: None,
                    transmission,
                    name: None,
                });
                // The signature follows the reply that announces it.
                if let Some(basis) = basis {
                    jobs.push(SignatureJob::new(id.clone(), fid.clone(), basis));
                }
            }
            Err(error) => {
                self.files.push(fid.clone(), SendFile::Failed, None);
                out.push(file_error(id, fid, error));
            }
        }
    }

    /// Create what a `file` command names, and the status that announces it.
    ///
    /// A link's directory is prepared here as a regular file's is, so a link
    /// outside home, or onto a directory, fails at its `file` command.
    fn open(
        &self,
        command: &FtCommand,
        quiet: FtQuiet,
    ) -> Result<(SendFile, FtStatus, Placement), FtError> {
        let FtName::Valid(name) = &command.name else {
            return Err(FtError::InvalidName);
        };
        let root = self.root.as_ref().ok_or(FtError::PathRefused)?;
        let lexical = resolve_destination(name, root)?;
        let metadata = EntryMetadata {
            mtime: command.mtime,
            permissions: command.permissions,
        };
        match command.file_type {
            FtFileType::Directory => {
                let canonical = ensure_directory(&lexical, root, &self.session_symlinks)?;
                let place = Placement {
                    lexical,
                    canonical,
                    metadata,
                };
                Ok((SendFile::Directory, FtStatus::Ok, place))
            }
            FtFileType::Regular => {
                let prepared = prepare_parent(&lexical, root, &self.session_symlinks)?;
                let place = Placement {
                    lexical,
                    canonical: prepared.target(),
                    metadata,
                };
                // A delta needs an old file to work from. Without one, or
                // when the client asked for no acknowledgements, the file is
                // sent whole and the reply does not name a transmission.
                let rsync = match (command.transmission, quiet) {
                    (FtTransmission::Rsync, FtQuiet::Verbose) => {
                        RsyncBasis::probe(&place.canonical)
                    }
                    _ => None,
                };
                let file = SendFile::Prepared {
                    parent: prepared,
                    compression: command.compression,
                    metadata,
                    rsync,
                };
                Ok((file, FtStatus::Started, place))
            }
            FtFileType::Symlink | FtFileType::Link => {
                let prepared = prepare_parent(&lexical, root, &self.session_symlinks)?;
                let place = Placement {
                    lexical,
                    canonical: prepared.target(),
                    metadata,
                };
                let file = SendFile::Link {
                    kind: command.file_type,
                    target_bytes: Vec::new(),
                };
                Ok((file, FtStatus::Started, place))
            }
        }
    }

    fn receive_chunk(
        &mut self,
        id: &SafeString,
        command: &FtCommand,
        end: ChunkEnd,
        out: &mut Vec<FtReply>,
    ) {
        let Some(fid) = command.file_id.as_ref() else {
            tracing::debug!("OSC 5113 send: data without a file id; discarded");
            return;
        };
        let Some(current) = self.files.replace(fid, SendFile::Failed) else {
            tracing::debug!("OSC 5113 send: data for a file that was not started; discarded");
            return;
        };
        let was_staged = matches!(current, SendFile::Staged { .. });
        let (next, reply) = match current {
            SendFile::Prepared {
                parent,
                compression,
                metadata,
                rsync,
            } => match open_staged_file(self.open_staged, &parent, compression, metadata) {
                Ok((staged, inflater)) => match rsync {
                    None => stage_chunk(id, fid, staged, inflater, &command.data, end),
                    Some(basis) => match RsyncDelta::open(&basis) {
                        Ok(delta) => delta_chunk(
                            id,
                            fid,
                            staged,
                            inflater,
                            Box::new(delta),
                            &command.data,
                            end,
                        ),
                        Err(error) => (SendFile::Failed, Some(file_error(id, fid, error))),
                    },
                },
                Err(error) => (SendFile::Failed, Some(file_error(id, fid, error))),
            },
            SendFile::Staged {
                staged,
                inflater,
                delta: None,
            } => stage_chunk(id, fid, staged, inflater, &command.data, end),
            SendFile::Staged {
                staged,
                inflater,
                delta: Some(delta),
            } => delta_chunk(id, fid, staged, inflater, delta, &command.data, end),
            SendFile::Link { kind, target_bytes } => {
                let (next, reply) = collect_target(id, fid, kind, target_bytes, &command.data, end);
                // The table does not hold this entry while it is being
                // completed, so a link to itself finds nothing.
                match &next {
                    SendFile::LinkReady { source } => match self.files.check_references(source) {
                        Ok(()) => (next, reply),
                        Err(error) => (SendFile::Failed, Some(file_error(id, fid, error))),
                    },
                    _ => (next, reply),
                }
            }
            other => {
                tracing::debug!("OSC 5113 send: data for a file that takes none; discarded");
                (other, None)
            }
        };
        let is_staged = matches!(next, SendFile::Staged { .. });
        if next.is_held() {
            self.held = Some(fid.clone());
        }
        self.files.replace(fid, next);
        self.count_staged(was_staged, is_staged);
        out.extend(reply);
    }

    /// Land the session: see [`commit`] for what is done and in what order.
    fn finish(&mut self, id: &SafeString, out: &mut Vec<FtReply>) {
        let files = std::mem::take(&mut self.files);
        self.open_staged = 0;
        self.held = None;
        if let Err(error) = commit(files, self.root.as_ref(), &mut self.session_symlinks) {
            out.push(session_error(id, error));
        }
    }
}

/// Create the temporary file of a prepared file, unless `open` files are
/// already staged at the limit.
fn open_staged_file(
    open: usize,
    parent: &PreparedParent,
    compression: FtCompression,
    metadata: EntryMetadata,
) -> Result<(StagedFile, Option<Inflater>), FtError> {
    if open >= MAX_FT_OPEN_STAGED_PER_SESSION {
        return Err(FtError::TooManyFiles);
    }
    let staged = StagedFile::create(parent)?.with_metadata(metadata);
    let inflater = match compression {
        FtCompression::Zlib => Some(Inflater::new()),
        FtCompression::None => None,
    };
    Ok((staged, inflater))
}

/// Write one chunk of a regular file and say how the file stands.
fn stage_chunk(
    id: &SafeString,
    fid: &SafeString,
    mut staged: StagedFile,
    mut inflater: Option<Inflater>,
    data: &FtData,
    end: ChunkEnd,
) -> (SendFile, Option<FtReply>) {
    let failed = |error| (SendFile::Failed, Some(file_error(id, fid, error)));
    let bytes: &[u8] = match data {
        FtData::Absent => &[],
        FtData::Bytes(bytes) => bytes,
        FtData::Invalid => return failed(FtError::InvalidData),
    };
    if let Err(error) = write_chunk(&mut staged, inflater.as_mut(), bytes) {
        return failed(error);
    }
    let written = staged.written();
    match end {
        ChunkEnd::More => (
            SendFile::Staged {
                staged,
                inflater,
                delta: None,
            },
            Some(file_status(id, fid, FtStatus::Progress, Some(written))),
        ),
        ChunkEnd::Last => {
            if inflater.as_ref().is_some_and(|stream| !stream.has_ended()) {
                return failed(FtError::InvalidData);
            }
            match staged.finish_data() {
                Ok(staged) => (
                    SendFile::Finished { staged },
                    Some(file_status(id, fid, FtStatus::Ok, Some(written))),
                ),
                Err(error) => failed(error),
            }
        }
    }
}

/// Take one packet of a delta, apply the first bounded step of it, and say how
/// the file stands.
///
/// A compressed delta is one zlib stream across the file's packets; each
/// packet is inflated whole here (a packet holds at most [`MAX_FT_DATA_BYTES`]
/// compressed bytes, so at most about a thousand times that: roughly 4 MiB held
/// at once, which is the bound on this buffer) and the result is applied in
/// steps. What the first step does not finish stays in the file for
/// [`SendTransfer::resume`].
fn delta_chunk(
    id: &SafeString,
    fid: &SafeString,
    staged: StagedFile,
    mut inflater: Option<Inflater>,
    mut delta: Box<RsyncDelta>,
    data: &FtData,
    end: ChunkEnd,
) -> (SendFile, Option<FtReply>) {
    let failed = |error| (SendFile::Failed, Some(file_error(id, fid, error)));
    let bytes: &[u8] = match data {
        FtData::Absent => &[],
        FtData::Bytes(bytes) => bytes,
        FtData::Invalid => return failed(FtError::InvalidData),
    };
    if delta.packet.is_some() {
        // The session's input is held while a packet is partly applied, so
        // this is a packet that should not have been delivered.
        return failed(FtError::ProtocolViolation);
    }
    let piece = match inflater.as_mut() {
        None => bytes.to_vec(),
        Some(stream) => {
            let mut plain = Vec::new();
            let result = stream.inflate(bytes, |step| {
                plain.extend_from_slice(step);
                Ok(())
            });
            if let Err(error) = result {
                return failed(error);
            }
            plain
        }
    };
    delta.packet = Some(HeldPacket {
        pending: PendingDelta::new(piece),
        end,
    });
    step_delta(id, fid, staged, inflater, delta)
}

/// Apply one bounded step of the packet a delta holds, and say how the file
/// stands: still holding the packet, ready for more, or finished or failed.
fn step_delta(
    id: &SafeString,
    fid: &SafeString,
    mut staged: StagedFile,
    inflater: Option<Inflater>,
    mut delta: Box<RsyncDelta>,
) -> (SendFile, Option<FtReply>) {
    let failed = |error| (SendFile::Failed, Some(file_error(id, fid, error)));
    match delta.step(&mut staged) {
        DeltaOutcome::Pending => (
            SendFile::Staged {
                staged,
                inflater,
                delta: Some(delta),
            },
            None,
        ),
        DeltaOutcome::Failed(error) => failed(error),
        DeltaOutcome::Applied(ChunkEnd::More) => {
            let written = staged.written();
            (
                SendFile::Staged {
                    staged,
                    inflater,
                    delta: Some(delta),
                },
                Some(file_status(id, fid, FtStatus::Progress, Some(written))),
            )
        }
        DeltaOutcome::Applied(ChunkEnd::Last) => {
            if inflater.as_ref().is_some_and(|stream| !stream.has_ended()) {
                return failed(FtError::InvalidData);
            }
            let RsyncDelta { applier, basis, .. } = *delta;
            drop(basis);
            let length = match applier.finish() {
                Ok(length) => length,
                Err(error) => return failed(delta_error(error)),
            };
            match staged.finish_data() {
                Ok(staged) => (
                    SendFile::Finished { staged },
                    Some(file_status(id, fid, FtStatus::Ok, Some(length))),
                ),
                Err(error) => failed(error),
            }
        }
    }
}

/// Write `bytes` to `staged`, inflating them first when the file is
/// compressed.
fn write_chunk(
    staged: &mut StagedFile,
    inflater: Option<&mut Inflater>,
    bytes: &[u8],
) -> Result<(), FtError> {
    match inflater {
        None => staged.write_all(bytes).map(|_| ()),
        Some(stream) => stream.inflate(bytes, |step| staged.write_all(step).map(|_| ())),
    }
}

/// The link a finished target names, or why it names none. Only the data is
/// looked at; whether the file it names exists is the table's to say.
///
/// A hard link's data is `fid:<id>` or the bare id. A symlink's is `fid:<id>`
/// (relative), `fid_abs:<id>` (absolute) or `path:<target>`. Anything else,
/// including a `path:` target this platform cannot represent, is an unknown
/// link target.
fn parse_link_source(kind: FtFileType, bytes: &[u8]) -> Result<LinkSource, FtError> {
    let text = std::str::from_utf8(bytes).map_err(|_| FtError::UnknownLinkTarget)?;
    let id = |text: &str| SafeString::new(text).ok_or(FtError::UnknownLinkTarget);
    match kind {
        FtFileType::Link => Ok(LinkSource::Hard(id(text
            .strip_prefix("fid:")
            .unwrap_or(text))?)),
        FtFileType::Symlink => {
            if let Some(rest) = text.strip_prefix("fid_abs:") {
                Ok(LinkSource::Absolute(id(rest)?))
            } else if let Some(rest) = text.strip_prefix("fid:") {
                Ok(LinkSource::Relative(id(rest)?))
            } else if let Some(rest) = text.strip_prefix("path:") {
                translate_link_path(rest)
                    .map(LinkSource::Path)
                    .ok_or(FtError::UnknownLinkTarget)
            } else {
                Err(FtError::UnknownLinkTarget)
            }
        }
        FtFileType::Regular | FtFileType::Directory => Err(FtError::UnknownLinkTarget),
    }
}

/// Add one chunk to a link's target and say how the link stands. Nothing is
/// created: the link is only made at `finish`.
fn collect_target(
    id: &SafeString,
    fid: &SafeString,
    kind: FtFileType,
    mut target_bytes: Vec<u8>,
    data: &FtData,
    end: ChunkEnd,
) -> (SendFile, Option<FtReply>) {
    let failed = |error| (SendFile::Failed, Some(file_error(id, fid, error)));
    let bytes: &[u8] = match data {
        FtData::Absent => &[],
        FtData::Bytes(bytes) => bytes,
        FtData::Invalid => return failed(FtError::InvalidData),
    };
    if target_bytes.len().saturating_add(bytes.len()) > MAX_FT_LINK_TARGET_BYTES {
        return failed(FtError::UnknownLinkTarget);
    }
    target_bytes.extend_from_slice(bytes);
    let collected = u64::value_from(target_bytes.len()).ok();
    match end {
        ChunkEnd::More => (
            SendFile::Link { kind, target_bytes },
            Some(file_status(id, fid, FtStatus::Progress, collected)),
        ),
        ChunkEnd::Last => {
            tracing::debug!(
                "OSC 5113 send: {} target complete, {} bytes",
                kind.wire(),
                target_bytes.len()
            );
            match parse_link_source(kind, &target_bytes) {
                Ok(source) => (
                    SendFile::LinkReady { source },
                    Some(file_status(id, fid, FtStatus::Ok, collected)),
                ),
                Err(error) => failed(error),
            }
        }
    }
}

/// How many steps of a commit failed. Each step is attempted whatever the
/// others did, so one bad file does not strand the rest, and the client hears
/// of any number of failures as one session-level error.
#[derive(Debug, Default)]
struct CommitFailures(usize);

impl CommitFailures {
    /// Note that `step` failed. The reason, an operating-system error kind,
    /// was logged where it happened.
    fn note(&mut self, step: &'static str) {
        self.0 = self.0.saturating_add(1);
        tracing::debug!("OSC 5113 send: commit step failed: {step}");
    }

    const fn into_result(self) -> Result<(), FtError> {
        if self.0 == 0 {
            Ok(())
        } else {
            Err(FtError::CommitFailed)
        }
    }
}

/// What the first step of a commit left on disk, which the later steps work
/// from.
#[derive(Debug, Default)]
struct Landed {
    /// Every entry that exists now: committed files, directories, and links
    /// still to be made. Symlinks name their targets from here.
    places: HashMap<SafeString, Placement>,
    /// The regular files that were renamed into place, by canonical path.
    files: HashMap<SafeString, PathBuf>,
    /// Hard links to make: the link's place and its target's `fid`.
    hard_links: Vec<(Placement, SafeString)>,
    /// Symlinks to make.
    symlinks: Vec<(Placement, LinkSource)>,
    /// Directories, for their metadata.
    directories: Vec<Placement>,
}

/// Carry out `finish`, in this order:
///
/// 1. the finished temporary files are renamed onto their destinations, in
///    arrival order, so the later of two files with one destination wins;
/// 2. hard links;
/// 3. symbolic links;
/// 4. metadata of directories (deepest first) and of symlinks.
///
/// A regular file's metadata was already set on its temporary file, and a hard
/// link shares its target's, so neither is touched again. Files that never
/// finished are dropped, which deletes their temporary files.
///
/// Every step runs even after another failed. Any number of failures is one
/// [`FtError::CommitFailed`].
fn commit(
    table: FileTable,
    root: Option<&DestinationRoot>,
    session_symlinks: &mut Vec<PathBuf>,
) -> Result<(), FtError> {
    let mut failures = CommitFailures::default();
    let landed = land_files(table, &mut failures);
    make_hard_links(&landed, &mut failures);
    let made = make_symlinks(&landed, session_symlinks, &mut failures);
    apply_metadata(&landed, &made, root, session_symlinks);
    failures.into_result()
}

/// Rename every finished file onto its destination and sort the rest of the
/// table into what the later steps need.
fn land_files(table: FileTable, failures: &mut CommitFailures) -> Landed {
    let mut landed = Landed::default();
    for Entry { fid, file, place } in table.entries {
        let Some(place) = place else { continue };
        match file {
            SendFile::Finished { staged } => match staged.commit() {
                Ok(()) => {
                    landed.files.insert(fid.clone(), place.canonical.clone());
                    landed.places.insert(fid, place);
                }
                Err(_) => failures.note("rename"),
            },
            SendFile::Directory => {
                landed.places.insert(fid, place.clone());
                landed.directories.push(place);
            }
            SendFile::LinkReady {
                source: LinkSource::Hard(target),
            } => {
                landed.places.insert(fid, place.clone());
                landed.hard_links.push((place, target));
            }
            SendFile::LinkReady { source } => {
                landed.places.insert(fid, place.clone());
                landed.symlinks.push((place, source));
            }
            // Unfinished or failed: dropping it deletes its temporary file.
            SendFile::Prepared { .. }
            | SendFile::Staged { .. }
            | SendFile::Link { .. }
            | SendFile::Failed => {}
        }
    }
    landed
}

/// Make the hard links. A link whose target was not renamed into place is not
/// made. The link replaces what is at its destination and never writes
/// through it.
fn make_hard_links(landed: &Landed, failures: &mut CommitFailures) {
    for (place, target) in &landed.hard_links {
        let Some(existing) = landed.files.get(target) else {
            failures.note("hard link target missing");
            continue;
        };
        // Renaming a link over the file it links to leaves a stray link
        // behind and replaces nothing.
        if *existing == place.canonical {
            failures.note("hard link onto its own target");
            continue;
        }
        if replace_with_hard_link(existing, &place.canonical).is_err() {
            failures.note("hard link");
        }
    }
}

/// Whether the sorted `paths`, which include `path`, hold another path equal
/// to or below it.
///
/// Paths sort component by component, so everything below `path` comes
/// straight after it.
fn another_at_or_below(paths: &[&Path], path: &Path) -> bool {
    let first = paths.partition_point(|other| *other < path);
    paths
        .get(first.saturating_add(1))
        .is_some_and(|other| other.starts_with(path))
}

/// The paths of every landed entry, sorted, as [`another_at_or_below`] needs.
fn sorted_paths<'a>(
    landed: &'a Landed,
    path_of: impl Fn(&'a Placement) -> &'a Path,
) -> Vec<&'a Path> {
    let mut paths: Vec<&Path> = landed.places.values().map(path_of).collect();
    paths.sort_unstable();
    paths
}

/// The path a symlink holds, or `None` when it cannot be worked out.
fn symlink_target(
    source: &LinkSource,
    place: &Placement,
    places: &HashMap<SafeString, Placement>,
) -> Option<PathBuf> {
    match source {
        LinkSource::Relative(target) => {
            relative_link_target(place.canonical.parent()?, &places.get(target)?.canonical)
        }
        LinkSource::Absolute(target) => Some(places.get(target)?.lexical.clone()),
        LinkSource::Path(path) => Some(path.clone()),
        LinkSource::Hard(_) => None,
    }
}

/// Make the symbolic links, and record each one made in `session_symlinks`.
/// Returns the places of the links that were made.
///
/// A symlink whose destination is, or contains, the destination of another
/// entry would redirect where that entry was written, so it is refused: the
/// entry was already written through the path the symlink would now stand on.
fn make_symlinks<'a>(
    landed: &'a Landed,
    session_symlinks: &mut Vec<PathBuf>,
    failures: &mut CommitFailures,
) -> Vec<&'a Placement> {
    let lexical = sorted_paths(landed, |place| place.lexical.as_path());
    let canonical = sorted_paths(landed, |place| place.canonical.as_path());
    let mut made = Vec::new();
    for (place, source) in &landed.symlinks {
        if another_at_or_below(&lexical, &place.lexical)
            || another_at_or_below(&canonical, &place.canonical)
        {
            failures.note("symlink over another entry");
            continue;
        }
        let Some(target) = symlink_target(source, place, &landed.places) else {
            failures.note("symlink target");
            continue;
        };
        if replace_with_symlink(&target, &place.canonical).is_err() {
            failures.note("symlink");
            continue;
        }
        session_symlinks.push(place.lexical.clone());
        made.push(place);
    }
    made
}

/// Apply the metadata that is not set on a file's own handle: directories,
/// deepest first so a directory's mode never stops its contents being set,
/// and the modification time of the symlinks made. Errors are ignored; a
/// directory is skipped if it is, or lies below, a symlink this session made.
fn apply_metadata(
    landed: &Landed,
    made: &[&Placement],
    root: Option<&DestinationRoot>,
    session_symlinks: &[PathBuf],
) {
    for place in made {
        if let Some(nanos) = place.metadata.mtime {
            apply_symlink_mtime(&place.canonical, nanos);
        }
    }
    let Some(root) = root else { return };
    let links: HashSet<&Path> = session_symlinks.iter().map(PathBuf::as_path).collect();
    let mut directories: Vec<&Placement> = landed.directories.iter().collect();
    directories.sort_by_key(|place| Reverse(place.lexical.components().count()));
    for place in directories {
        if place
            .lexical
            .ancestors()
            .any(|ancestor| links.contains(ancestor))
        {
            continue;
        }
        apply_directory_metadata(&place.canonical, root, place.metadata);
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::file_transfer::{FtData, FtFileType, FtName};

    use super::*;

    /// Apply `command` to `transfer` as a client that wants every reply and is
    /// offered no signature.
    fn apply_plain(
        transfer: &mut SendTransfer,
        id: &SafeString,
        command: &FtCommand,
        out: &mut Vec<FtReply>,
    ) -> SendStep {
        transfer.apply(id, command, FtQuiet::Verbose, out, &mut Vec::new())
    }

    fn sid(text: &str) -> SafeString {
        SafeString::new(text).expect("safe string")
    }

    fn fresh() -> (tempfile::TempDir, SendTransfer) {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let root = DestinationRoot::new(dir.path()).expect("root");
        (dir, SendTransfer::new(Some(root)))
    }

    fn file_command(fid: &str, name: &str, file_type: FtFileType) -> FtCommand {
        let mut command = FtCommand::new(FtAction::File);
        command.file_id = Some(sid(fid));
        command.name = FtName::from_text(name.to_owned());
        command.file_type = file_type;
        command
    }

    fn data_command(action: FtAction, fid: &str, bytes: &[u8]) -> FtCommand {
        let mut command = FtCommand::new(action);
        command.file_id = Some(sid(fid));
        command.data = FtData::Bytes(bytes.to_vec());
        command
    }

    fn statuses(replies: &[FtReply]) -> Vec<(FtStatus, Option<u64>)> {
        replies
            .iter()
            .map(|reply| match reply {
                FtReply::Status { status, size, .. } => (*status, *size),
                other => panic!("not a status: {other:?}"),
            })
            .collect()
    }

    fn source(kind: FtFileType, text: &str) -> Result<LinkSource, FtError> {
        parse_link_source(kind, text.as_bytes())
    }

    #[test]
    fn a_hard_links_data_is_an_id_with_or_without_the_prefix() {
        for text in ["fid:abc", "abc"] {
            assert_eq!(
                source(FtFileType::Link, text),
                Ok(LinkSource::Hard(sid("abc"))),
                "{text}"
            );
        }
    }

    #[test]
    fn a_symlinks_data_names_a_file_relatively_absolutely_or_by_path() {
        assert_eq!(
            source(FtFileType::Symlink, "fid:abc"),
            Ok(LinkSource::Relative(sid("abc")))
        );
        assert_eq!(
            source(FtFileType::Symlink, "fid_abs:abc"),
            Ok(LinkSource::Absolute(sid("abc")))
        );
        assert_eq!(
            source(FtFileType::Symlink, "path:../x/y"),
            Ok(LinkSource::Path(PathBuf::from("../x/y")))
        );
    }

    #[test]
    fn other_link_data_is_an_unknown_target() {
        for (kind, text) in [
            (FtFileType::Symlink, "abc"),
            (FtFileType::Symlink, "fid:"),
            (FtFileType::Symlink, "fid_abs:"),
            (FtFileType::Symlink, "url:x"),
            (FtFileType::Symlink, "FID:abc"),
            (FtFileType::Symlink, "fid:a;b"),
            (FtFileType::Symlink, "path:"),
            (FtFileType::Link, ""),
            (FtFileType::Link, "fid:"),
            (FtFileType::Link, "has space"),
            (FtFileType::Regular, "fid:abc"),
            (FtFileType::Directory, "fid:abc"),
        ] {
            assert_eq!(
                source(kind, text),
                Err(FtError::UnknownLinkTarget),
                "{kind:?} {text:?}"
            );
        }
        assert_eq!(
            parse_link_source(FtFileType::Symlink, b"path:\xff"),
            Err(FtError::UnknownLinkTarget),
            "not UTF-8"
        );
        assert_eq!(
            source(FtFileType::Symlink, "path:a\0b"),
            Err(FtError::UnknownLinkTarget),
            "a NUL"
        );
    }

    #[test]
    fn a_path_below_another_is_found_but_a_longer_sibling_name_is_not() {
        let mut paths: Vec<&Path> = [
            "/h/a", "/h/a/b", "/h/a/b/c", "/h/a.txt", "/h/ab", "/h/b", "/h/b/f",
        ]
        .map(Path::new)
        .to_vec();
        paths.sort_unstable();
        let below = |path: &str| another_at_or_below(&paths, Path::new(path));
        assert!(below("/h/a"));
        assert!(below("/h/a/b"));
        assert!(!below("/h/a/b/c"), "nothing below the deepest");
        assert!(!below("/h/a.txt"), "a name that only starts like it");
        assert!(!below("/h/ab"));
        assert!(below("/h/b"));
    }

    #[test]
    fn a_second_entry_at_the_same_path_counts_as_another() {
        let mut paths: Vec<&Path> = ["/h/x", "/h/x", "/h/y"].map(Path::new).to_vec();
        paths.sort_unstable();
        assert!(another_at_or_below(&paths, Path::new("/h/x")));
        assert!(!another_at_or_below(&paths, Path::new("/h/y")));
    }

    #[test]
    fn symlink_targets_are_worked_out_from_the_files_they_name() {
        let place = |lexical: &str, canonical: &str| Placement {
            lexical: PathBuf::from(lexical),
            canonical: PathBuf::from(canonical),
            metadata: EntryMetadata::default(),
        };
        let mut places = HashMap::new();
        places.insert(sid("t"), place("/home/u/data/t", "/real/u/data/t"));
        let link = place("/home/u/links/l", "/real/u/links/l");

        assert_eq!(
            symlink_target(&LinkSource::Relative(sid("t")), &link, &places),
            Some(PathBuf::from("../data/t")),
            "from the directory the link is really in"
        );
        assert_eq!(
            symlink_target(&LinkSource::Absolute(sid("t")), &link, &places),
            Some(PathBuf::from("/home/u/data/t")),
            "the path the user would type"
        );
        assert_eq!(
            symlink_target(&LinkSource::Path(PathBuf::from("a/b")), &link, &places),
            Some(PathBuf::from("a/b"))
        );
        assert_eq!(
            symlink_target(&LinkSource::Relative(sid("missing")), &link, &places),
            None
        );
        assert_eq!(
            symlink_target(&LinkSource::Hard(sid("t")), &link, &places),
            None
        );
    }

    #[test]
    fn the_file_limit_is_ten_thousand() {
        assert_eq!(MAX_FT_SEND_FILES, 10_000);
    }

    #[test]
    fn the_inflate_buffer_is_one_step_whatever_the_input() {
        let inflater = Inflater::new();
        assert_eq!(inflater.buffer.len(), FT_INFLATE_STEP);
    }

    fn compress(bytes: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(bytes).expect("compress");
        encoder.finish().expect("finish")
    }

    #[test]
    fn a_zlib_bomb_inflates_in_steps_no_larger_than_the_step() {
        const INFLATED: usize = 64 * 1024 * 1024;
        let compressed = compress(&vec![0_u8; INFLATED]);
        let mut inflater = Inflater::new();
        let mut total = 0_usize;
        let mut largest = 0_usize;
        // The same 4096-byte packets a client sends.
        for packet in compressed.chunks(4096) {
            inflater
                .inflate(packet, |step| {
                    largest = largest.max(step.len());
                    total += step.len();
                    Ok(())
                })
                .expect("inflate");
        }
        assert!(inflater.has_ended());
        assert_eq!(total, INFLATED);
        assert!(largest <= FT_INFLATE_STEP, "a step of {largest} bytes");
        // Memory did not grow with the output: still one step's buffer.
        assert_eq!(inflater.buffer.len(), FT_INFLATE_STEP);
    }

    #[test]
    fn an_inflate_step_error_stops_the_stream() {
        let compressed = compress(&vec![7_u8; 200_000]);
        let mut inflater = Inflater::new();
        let mut calls = 0;
        let result = inflater.inflate(&compressed, |_| {
            calls += 1;
            Err(FtError::WriteFailed)
        });
        assert_eq!(result, Err(FtError::WriteFailed));
        assert_eq!(calls, 1);
    }

    #[test]
    fn corrupt_and_trailing_input_are_invalid_data() {
        let mut inflater = Inflater::new();
        assert_eq!(
            inflater.inflate(b"this is not zlib", |_| Ok(())),
            Err(FtError::InvalidData)
        );

        let mut compressed = compress(b"hello");
        compressed.push(0);
        let mut inflater = Inflater::new();
        assert_eq!(
            inflater.inflate(&compressed, |_| Ok(())),
            Err(FtError::InvalidData)
        );
    }

    #[test]
    fn a_truncated_stream_has_not_ended() {
        let compressed = compress(&vec![1_u8; 10_000]);
        let mut inflater = Inflater::new();
        inflater
            .inflate(&compressed[..compressed.len() - 3], |_| Ok(()))
            .expect("a prefix is fine");
        assert!(!inflater.has_ended());
    }

    #[test]
    fn without_a_home_every_file_is_refused() {
        let mut transfer = SendTransfer::new(None);
        let mut out = Vec::new();
        apply_plain(
            &mut transfer,
            &sid("s"),
            &file_command("f", "a", FtFileType::Regular),
            &mut out,
        );
        assert_eq!(
            statuses(&out),
            vec![(FtStatus::Error(FtError::PathRefused), None)]
        );
    }

    #[test]
    fn the_file_after_the_limit_is_refused_and_creates_nothing() {
        let (dir, mut transfer) = fresh();
        let mut out = Vec::new();
        for n in 0..MAX_FT_SEND_FILES {
            apply_plain(
                &mut transfer,
                &sid("s"),
                &file_command(&format!("f{n}"), &format!("d{n}"), FtFileType::Directory),
                &mut out,
            );
        }
        assert!(
            statuses(&out)
                .iter()
                .all(|(status, _)| *status == FtStatus::Ok),
            "every file up to the limit is accepted"
        );
        out.clear();
        apply_plain(
            &mut transfer,
            &sid("s"),
            &file_command("over", "over", FtFileType::Directory),
            &mut out,
        );
        assert_eq!(
            statuses(&out),
            vec![(FtStatus::Error(FtError::TooManyFiles), None)]
        );
        assert!(!dir.path().join("over").exists());
    }

    #[test]
    fn link_targets_are_capped_and_collected_without_creating_anything() {
        let (dir, mut transfer) = fresh();
        let mut out = Vec::new();
        let id = sid("s");
        apply_plain(
            &mut transfer,
            &id,
            &file_command("l", "link", FtFileType::Symlink),
            &mut out,
        );
        apply_plain(
            &mut transfer,
            &id,
            &data_command(FtAction::EndData, "l", b"path:target"),
            &mut out,
        );
        assert_eq!(
            statuses(&out),
            vec![(FtStatus::Started, None), (FtStatus::Ok, Some(11))]
        );
        assert!(!dir.path().join("link").exists());

        out.clear();
        apply_plain(
            &mut transfer,
            &id,
            &file_command("m", "link2", FtFileType::Link),
            &mut out,
        );
        let at_cap = vec![b'a'; MAX_FT_LINK_TARGET_BYTES];
        apply_plain(
            &mut transfer,
            &id,
            &data_command(FtAction::Data, "m", &at_cap),
            &mut out,
        );
        apply_plain(
            &mut transfer,
            &id,
            &data_command(FtAction::Data, "m", b"a"),
            &mut out,
        );
        assert_eq!(
            statuses(&out),
            vec![
                (FtStatus::Started, None),
                (
                    FtStatus::Progress,
                    Some(u64::value_from(MAX_FT_LINK_TARGET_BYTES).expect("small"))
                ),
                (FtStatus::Error(FtError::UnknownLinkTarget), None),
            ]
        );
    }

    /// A full disk: writes to `/dev/full` fail with `ENOSPC`.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_write_error_fails_the_file_and_ignores_the_rest_of_it() {
        let (dir, mut transfer) = fresh();
        let mut out = Vec::new();
        let id = sid("s");
        apply_plain(
            &mut transfer,
            &id,
            &file_command("f", "full", FtFileType::Regular),
            &mut out,
        );
        // The first packet creates the temporary file.
        apply_plain(
            &mut transfer,
            &id,
            &data_command(FtAction::Data, "f", b""),
            &mut out,
        );
        let Some(entry) = transfer.files.get_mut(&sid("f")) else {
            panic!("no such file");
        };
        let SendFile::Staged {
            staged,
            inflater,
            delta,
        } = std::mem::replace(entry, SendFile::Failed)
        else {
            panic!("not staged");
        };
        let full = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .expect("open /dev/full");
        *entry = SendFile::Staged {
            staged: staged.with_file_replaced(full),
            inflater,
            delta,
        };

        out.clear();
        apply_plain(
            &mut transfer,
            &id,
            &data_command(FtAction::Data, "f", b"abc"),
            &mut out,
        );
        apply_plain(
            &mut transfer,
            &id,
            &data_command(FtAction::Data, "f", b"def"),
            &mut out,
        );
        apply_plain(
            &mut transfer,
            &id,
            &data_command(FtAction::EndData, "f", b"ghi"),
            &mut out,
        );
        assert_eq!(
            statuses(&out),
            vec![(FtStatus::Error(FtError::WriteFailed), None)],
            "one error, then the file is ignored"
        );

        apply_plain(
            &mut transfer,
            &id,
            &FtCommand::new(FtAction::Finish),
            &mut out,
        );
        assert!(!dir.path().join("full").exists());
    }

    fn staged_in(dir: &std::path::Path) -> usize {
        std::fs::read_dir(dir)
            .expect("read directory")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".freminal-ft-")
            })
            .count()
    }

    #[test]
    fn a_regular_file_creates_its_temporary_file_only_when_data_arrives() {
        let (dir, mut transfer) = fresh();
        let mut out = Vec::new();
        let id = sid("s");
        apply_plain(
            &mut transfer,
            &id,
            &file_command("f", "a", FtFileType::Regular),
            &mut out,
        );
        assert_eq!(statuses(&out), vec![(FtStatus::Started, None)]);
        assert_eq!(staged_in(dir.path()), 0);
        assert_eq!(transfer.open_staged, 0);

        apply_plain(
            &mut transfer,
            &id,
            &data_command(FtAction::Data, "f", b"x"),
            &mut out,
        );
        assert_eq!(staged_in(dir.path()), 1);
        assert_eq!(transfer.open_staged, 1);

        apply_plain(
            &mut transfer,
            &id,
            &data_command(FtAction::EndData, "f", b"y"),
            &mut out,
        );
        assert_eq!(transfer.open_staged, 0);
    }

    #[test]
    fn the_seventeenth_open_file_fails_and_the_others_carry_on() {
        let (dir, mut transfer) = fresh();
        let mut out = Vec::new();
        let id = sid("s");
        for n in 0..=MAX_FT_OPEN_STAGED_PER_SESSION {
            apply_plain(
                &mut transfer,
                &id,
                &file_command(&format!("f{n}"), &format!("a{n}"), FtFileType::Regular),
                &mut out,
            );
        }
        out.clear();
        for n in 0..MAX_FT_OPEN_STAGED_PER_SESSION {
            apply_plain(
                &mut transfer,
                &id,
                &data_command(FtAction::Data, &format!("f{n}"), b"x"),
                &mut out,
            );
        }
        assert!(
            statuses(&out)
                .iter()
                .all(|(status, _)| *status == FtStatus::Progress),
            "the first sixteen open"
        );
        assert_eq!(staged_in(dir.path()), MAX_FT_OPEN_STAGED_PER_SESSION);

        out.clear();
        let last = format!("f{MAX_FT_OPEN_STAGED_PER_SESSION}");
        apply_plain(
            &mut transfer,
            &id,
            &data_command(FtAction::Data, &last, b"x"),
            &mut out,
        );
        assert_eq!(
            statuses(&out),
            vec![(FtStatus::Error(FtError::TooManyFiles), None)]
        );
        assert_eq!(staged_in(dir.path()), MAX_FT_OPEN_STAGED_PER_SESSION);

        // The others are untouched, and finishing one makes room.
        out.clear();
        apply_plain(
            &mut transfer,
            &id,
            &data_command(FtAction::EndData, "f0", b"y"),
            &mut out,
        );
        assert_eq!(statuses(&out), vec![(FtStatus::Ok, Some(2))]);
        assert_eq!(transfer.open_staged, MAX_FT_OPEN_STAGED_PER_SESSION - 1);
    }

    #[test]
    fn a_temporary_file_that_cannot_be_created_is_a_write_failure() {
        let (dir, mut transfer) = fresh();
        let mut out = Vec::new();
        let id = sid("s");
        apply_plain(
            &mut transfer,
            &id,
            &file_command("f", "sub/a", FtFileType::Regular),
            &mut out,
        );
        std::fs::remove_dir(dir.path().join("sub")).expect("remove");
        out.clear();

        apply_plain(
            &mut transfer,
            &id,
            &data_command(FtAction::Data, "f", b"x"),
            &mut out,
        );
        apply_plain(
            &mut transfer,
            &id,
            &data_command(FtAction::Data, "f", b"x"),
            &mut out,
        );

        assert_eq!(
            statuses(&out),
            vec![(FtStatus::Error(FtError::WriteFailed), None)],
            "one error, then the file is ignored"
        );
        assert_eq!(transfer.open_staged, 0);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn many_started_files_hold_no_descriptors() {
        let (dir, mut transfer) = fresh();
        let canonical = std::fs::canonicalize(dir.path()).expect("canonical");
        let mut out = Vec::new();
        let id = sid("s");
        for n in 0..300 {
            apply_plain(
                &mut transfer,
                &id,
                &file_command(&format!("f{n}"), &format!("a{n}"), FtFileType::Regular),
                &mut out,
            );
        }
        let held = std::fs::read_dir("/proc/self/fd")
            .expect("fd directory")
            .filter_map(Result::ok)
            .filter_map(|entry| std::fs::read_link(entry.path()).ok())
            .filter(|target| target.starts_with(&canonical))
            .count();
        assert_eq!(held, 0);
        assert_eq!(statuses(&out).len(), 300);
    }
}
