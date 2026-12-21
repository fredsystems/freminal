// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The rsync half of a send session: the old file a delta is applied to, and
//! the delta being applied.
//!
//! [`RsyncBasis`] is the existing destination as it stood when the transfer
//! began, re-opened and re-checked every time it is read. [`RsyncDelta`] holds
//! the open old file and the applier while a file's packets arrive; a packet
//! too large to apply in one step is held and finished in bounded steps so one
//! file never stalls the terminal.

use std::fs::File;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

use freminal_common::buffer_states::file_transfer::{
    FtData, FtError, FtReply, FtStatus, SafeString,
};

#[cfg(unix)]
use super::super::host_fs::{FileIdentity, open_single_link_file};
use super::fs_write::StagedFile;
#[cfg(unix)]
use super::rsync::default_block_size;
use super::rsync::{DeltaApplier, DeltaStep, PendingDelta, RsyncError};
#[cfg(unix)]
use super::send::MIN_FT_RSYNC_BASIS_BYTES;
use super::send::{ChunkEnd, Inflater, SendFile, file_error, file_status};
#[cfg(any(test, feature = "test-utils"))]
use super::work_meter::WorkMeter;

/// The existing destination file an rsync transfer works from, as it stood
/// when the transfer began.
///
/// Only a regular file with exactly one link that is not a symlink qualifies
/// ([`Self::probe`]): updating a file in place of a name that shares its
/// content with other names, or that points somewhere else, would read from
/// (and, through the signature, describe) a file the client did not name.
/// The file is not kept open. It is opened again, without following a
/// symlink, every time it is needed ([`Self::open`]), and each open requires
/// the same device, inode and length, so a basis swapped or changed in the
/// meantime is refused rather than read.
///
/// The check needs the link count and the device and inode of an open handle,
/// which `std` offers on unix only. Elsewhere no file qualifies and this type
/// has no value.
#[cfg(unix)]
#[derive(Clone)]
pub struct RsyncBasis {
    path: PathBuf,
    identity: FileIdentity,
    len: u64,
}

#[cfg(unix)]
impl std::fmt::Debug for RsyncBasis {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RsyncBasis")
            .field("path", &super::redacted::RedactedPath(&self.path))
            .field("identity", &self.identity)
            .field("len", &self.len)
            .finish()
    }
}

#[cfg(unix)]
impl RsyncBasis {
    /// The basis at `path`, or `None` when nothing there may be one: it is
    /// missing, is a symlink, is not a regular file, has more than one link,
    /// cannot be read, or is shorter than [`MIN_FT_RSYNC_BASIS_BYTES`] (its
    /// length is that of the opened handle). The file is closed again.
    pub fn probe(path: &Path) -> Option<Self> {
        match open_single_link_file(path) {
            Ok(found) if found.len < MIN_FT_RSYNC_BASIS_BYTES => {
                tracing::debug!("OSC 5113 rsync: no basis: too small to offer a delta");
                None
            }
            Ok(found) => Some(Self {
                path: path.to_path_buf(),
                identity: found.identity,
                len: found.len,
            }),
            Err(error) => {
                tracing::debug!("OSC 5113 rsync: no basis: {error}");
                None
            }
        }
    }

    /// The length of the basis as the transfer began.
    pub const fn size(&self) -> u64 {
        self.len
    }

    /// The block size to sign the basis with.
    pub fn block_size(&self) -> u32 {
        default_block_size(self.len)
    }

    /// Open the basis for reading, or fail with `failure` when it is not the
    /// file it was: another object, another length, a symlink, a file with
    /// more links, or unreadable.
    pub fn open(&self, failure: FtError) -> Result<std::fs::File, FtError> {
        let found = open_single_link_file(&self.path).map_err(|error| {
            tracing::debug!("OSC 5113 rsync: basis cannot be opened: {error}");
            failure
        })?;
        if found.identity != self.identity || found.len != self.len {
            tracing::debug!("OSC 5113 rsync: basis changed since the transfer began");
            return Err(failure);
        }
        Ok(found.file)
    }
}

/// No file qualifies as a basis here (see the unix type), so this has no
/// value.
#[cfg(not(unix))]
#[derive(Debug, Clone)]
pub struct RsyncBasis {
    /// Holds no value, so a basis cannot be made.
    never: std::convert::Infallible,
}

#[cfg(not(unix))]
impl RsyncBasis {
    /// Never a basis: a link count is not available.
    pub const fn probe(_path: &Path) -> Option<Self> {
        None
    }

    /// Unreachable: there is no value to ask.
    pub const fn size(&self) -> u64 {
        match self.never {}
    }

    /// Unreachable: there is no value to ask.
    pub const fn block_size(&self) -> u32 {
        match self.never {}
    }

    /// Unreachable: there is no value to ask.
    pub const fn open(&self, _failure: FtError) -> Result<std::fs::File, FtError> {
        match self.never {}
    }
}

/// One packet of a delta that is not yet fully applied, and whether it is the
/// last of its file.
#[derive(Debug)]
pub(super) struct HeldPacket {
    pending: PendingDelta,
    end: ChunkEnd,
}

/// The delta being applied to a file's old content.
///
/// The old file stays open for as long as the delta is being applied, and is
/// closed with it; the temporary file the output goes to is the file's
/// [`StagedFile`], so one staged slot covers both descriptors.
pub(super) struct RsyncDelta {
    applier: DeltaApplier,
    basis: File,
    /// The packet being applied, while some of it is left.
    pub(super) packet: Option<HeldPacket>,
    /// Where the bytes the applier writes are counted.
    #[cfg(any(test, feature = "test-utils"))]
    work: WorkMeter,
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
    pub(super) fn open(basis: &RsyncBasis) -> Result<Self, FtError> {
        let file = basis.open(FtError::WriteFailed)?;
        let applier = DeltaApplier::new(basis.size(), basis.block_size()).map_err(delta_error)?;
        Ok(Self {
            applier,
            basis: file,
            packet: None,
            #[cfg(any(test, feature = "test-utils"))]
            work: WorkMeter::default(),
        })
    }

    /// The delta, counting the bytes it writes into `work`.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub(super) fn with_work_meter(mut self, work: WorkMeter) -> Self {
        self.work = work;
        self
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
        #[cfg(any(test, feature = "test-utils"))]
        let written_before = self.applier.written();
        let stepped = packet
            .pending
            .step(&mut self.applier, &mut self.basis, &mut sink);
        #[cfg(any(test, feature = "test-utils"))]
        self.work
            .add_bytes(self.applier.written().saturating_sub(written_before));
        match stepped {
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

/// Take one packet of a delta, apply the first bounded step of it, and say how
/// the file stands.
///
/// A compressed delta is one zlib stream across the file's packets; each
/// packet is inflated whole here (a packet holds at most [`MAX_FT_DATA_BYTES`]
/// compressed bytes, so at most about a thousand times that: roughly 4 MiB held
/// at once, which is the bound on this buffer) and the result is applied in
/// steps. What the first step does not finish stays in the file for
/// [`SendTransfer::resume`](super::send::SendTransfer::resume).
pub(super) fn delta_chunk(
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
pub(super) fn step_delta(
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
