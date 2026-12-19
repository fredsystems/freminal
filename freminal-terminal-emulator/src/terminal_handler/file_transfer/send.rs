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
//! Nothing a regular file receives reaches its destination until `finish`
//! renames the finished temporary files into place; a file that never
//! finished is deleted with the session.
//!
//! Data is untrusted: a `zip=zlib` file is inflated in steps of at most
//! [`FT_INFLATE_STEP`] bytes however much a packet expands to, each step
//! written before the next is produced, and the number of files a session may
//! name is capped at [`MAX_FT_SEND_FILES`]. Nothing a command carries (a name,
//! a path, data) is logged or sent back.

use std::collections::HashMap;

use conv2::ValueFrom;
use flate2::{Decompress, FlushDecompress, Status};
use freminal_common::buffer_states::file_transfer::{
    FtAction, FtCommand, FtCompression, FtData, FtError, FtFileType, FtName, FtReply, FtStatus,
    MAX_FT_PATH_BYTES, SafeString,
};

use super::fs_write::{
    DestinationRoot, PreparedParent, StagedFile, StagedPath, ensure_directory, prepare_parent,
    resolve_destination,
};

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

/// Whether a link's target is still arriving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkProgress {
    /// `end_data` has not arrived.
    Collecting,
    /// `end_data` has arrived.
    Complete,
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
    },
    /// A regular file being written to a temporary file.
    Staged {
        staged: StagedFile,
        inflater: Option<Inflater>,
    },
    /// A regular file whose data is complete, waiting for `finish`.
    Finished { staged: StagedPath },
    /// A symbolic or hard link: its target is collected here.
    Link {
        kind: FtFileType,
        target_bytes: Vec<u8>,
        progress: LinkProgress,
    },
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
            Self::Prepared { .. }
                | Self::Staged { .. }
                | Self::Link {
                    progress: LinkProgress::Collecting,
                    ..
                }
        )
    }
}

/// The files of a session in the order their `file` commands arrived, found
/// by `fid`.
///
/// Order matters: files are committed and failed in arrival order, so two
/// files naming one destination end with the later one's content, and replies
/// come in a fixed order.
#[derive(Debug, Default)]
struct FileTable {
    entries: Vec<(SafeString, SendFile)>,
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
    fn push(&mut self, fid: SafeString, file: SendFile) {
        if self.index.contains_key(&fid) {
            return;
        }
        self.index.insert(fid.clone(), self.entries.len());
        self.entries.push((fid, file));
    }

    fn get_mut(&mut self, fid: &SafeString) -> Option<&mut SendFile> {
        let at = *self.index.get(fid)?;
        self.entries.get_mut(at).map(|(_, file)| file)
    }

    fn iter_mut(&mut self) -> impl Iterator<Item = (&SafeString, &mut SendFile)> {
        self.entries.iter_mut().map(|(fid, file)| (&*fid, file))
    }

    /// Every file, oldest first, emptying the table.
    fn take_files(&mut self) -> Vec<SendFile> {
        self.index.clear();
        std::mem::take(&mut self.entries)
            .into_iter()
            .map(|(_, file)| file)
            .collect()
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
}

impl SendTransfer {
    /// A session that writes below `root`.
    #[must_use]
    pub fn new(root: Option<DestinationRoot>) -> Self {
        Self {
            root,
            files: FileTable::default(),
            open_staged: 0,
        }
    }

    /// Apply a `file`, `data`, `end_data` or `finish` command, appending the
    /// replies it earns to `out`.
    pub fn apply(
        &mut self,
        id: &SafeString,
        command: &FtCommand,
        out: &mut Vec<FtReply>,
    ) -> SendStep {
        match command.action {
            FtAction::File => self.start_file(id, command, out),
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
    }

    fn start_file(&mut self, id: &SafeString, command: &FtCommand, out: &mut Vec<FtReply>) {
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
        match self.open(command) {
            Ok((file, status)) => {
                self.files.push(fid.clone(), file);
                out.push(file_status(id, fid, status, None));
            }
            Err(error) => {
                self.files.push(fid.clone(), SendFile::Failed);
                out.push(file_error(id, fid, error));
            }
        }
    }

    /// Create what a `file` command names, and the status that announces it.
    fn open(&self, command: &FtCommand) -> Result<(SendFile, FtStatus), FtError> {
        let FtName::Valid(name) = &command.name else {
            return Err(FtError::InvalidName);
        };
        let root = self.root.as_ref().ok_or(FtError::PathRefused)?;
        let dest = resolve_destination(name, root)?;
        match command.file_type {
            FtFileType::Directory => {
                ensure_directory(&dest, root, &[])?;
                Ok((SendFile::Directory, FtStatus::Ok))
            }
            FtFileType::Regular => {
                let prepared = prepare_parent(&dest, root, &[])?;
                Ok((
                    SendFile::Prepared {
                        parent: prepared,
                        compression: command.compression,
                    },
                    FtStatus::Started,
                ))
            }
            FtFileType::Symlink | FtFileType::Link => Ok((
                SendFile::Link {
                    kind: command.file_type,
                    target_bytes: Vec::new(),
                    progress: LinkProgress::Collecting,
                },
                FtStatus::Started,
            )),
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
        let Some(entry) = self.files.get_mut(fid) else {
            tracing::debug!("OSC 5113 send: data for a file that was not started; discarded");
            return;
        };
        let current = std::mem::replace(entry, SendFile::Failed);
        let was_staged = matches!(current, SendFile::Staged { .. });
        let (next, reply) = match current {
            SendFile::Prepared {
                parent,
                compression,
            } => match open_staged_file(self.open_staged, &parent, compression) {
                Ok((staged, inflater)) => {
                    stage_chunk(id, fid, staged, inflater, &command.data, end)
                }
                Err(error) => (SendFile::Failed, Some(file_error(id, fid, error))),
            },
            SendFile::Staged { staged, inflater } => {
                stage_chunk(id, fid, staged, inflater, &command.data, end)
            }
            SendFile::Link {
                kind,
                target_bytes,
                progress: LinkProgress::Collecting,
            } => collect_target(id, fid, kind, target_bytes, &command.data, end),
            other => {
                tracing::debug!("OSC 5113 send: data for a file that takes none; discarded");
                (other, None)
            }
        };
        let is_staged = matches!(next, SendFile::Staged { .. });
        *entry = next;
        match (was_staged, is_staged) {
            (false, true) => self.open_staged = self.open_staged.saturating_add(1),
            (true, false) => self.open_staged = self.open_staged.saturating_sub(1),
            (true, true) | (false, false) => {}
        }
        out.extend(reply);
    }

    /// Move every finished file into place, and drop what did not finish.
    fn finish(&mut self, id: &SafeString, out: &mut Vec<FtReply>) {
        let files = self.files.take_files();
        if let Err(error) = commit(files) {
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
) -> Result<(StagedFile, Option<Inflater>), FtError> {
    if open >= MAX_FT_OPEN_STAGED_PER_SESSION {
        return Err(FtError::TooManyFiles);
    }
    let staged = StagedFile::create(parent)?;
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
            SendFile::Staged { staged, inflater },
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

/// Add one chunk to a link's target and say how the link stands. Nothing is
/// created.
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
            SendFile::Link {
                kind,
                target_bytes,
                progress: LinkProgress::Collecting,
            },
            Some(file_status(id, fid, FtStatus::Progress, collected)),
        ),
        ChunkEnd::Last => {
            tracing::debug!(
                "OSC 5113 send: {} target complete, {} bytes",
                kind.wire(),
                target_bytes.len()
            );
            (
                SendFile::Link {
                    kind,
                    target_bytes,
                    progress: LinkProgress::Complete,
                },
                Some(file_status(id, fid, FtStatus::Ok, collected)),
            )
        }
    }
}

/// Carry out `finish`: move the finished files into place. Files that never
/// finished are dropped here, which deletes their temporary files.
///
/// Files are renamed in arrival order, so the later of two files with one
/// destination wins. Every rename is attempted even after one fails, so one bad file does not
/// strand the rest; the first failure is the result.
fn commit(files: Vec<SendFile>) -> Result<(), FtError> {
    let mut result = Ok(());
    // Step 1: temporary files are renamed onto their destinations.
    for file in files {
        if let SendFile::Finished { staged } = file
            && let Err(error) = staged.commit()
            && result.is_ok()
        {
            result = Err(FtError::CommitFailed);
            tracing::debug!("OSC 5113 send: commit failed: {error:?}");
        }
    }
    // TODO: hard links, then symbolic links, then metadata follow the
    // renames, in that order.
    result
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::file_transfer::{FtData, FtFileType, FtName};

    use super::*;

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
        transfer.apply(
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
            transfer.apply(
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
        transfer.apply(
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
        transfer.apply(
            &id,
            &file_command("l", "link", FtFileType::Symlink),
            &mut out,
        );
        transfer.apply(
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
        transfer.apply(&id, &file_command("m", "link2", FtFileType::Link), &mut out);
        let at_cap = vec![b'a'; MAX_FT_LINK_TARGET_BYTES];
        transfer.apply(&id, &data_command(FtAction::Data, "m", &at_cap), &mut out);
        transfer.apply(&id, &data_command(FtAction::Data, "m", b"a"), &mut out);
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
        transfer.apply(
            &id,
            &file_command("f", "full", FtFileType::Regular),
            &mut out,
        );
        // The first packet creates the temporary file.
        transfer.apply(&id, &data_command(FtAction::Data, "f", b""), &mut out);
        let Some(entry) = transfer.files.get_mut(&sid("f")) else {
            panic!("no such file");
        };
        let SendFile::Staged { staged, inflater } = std::mem::replace(entry, SendFile::Failed)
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
        };

        out.clear();
        transfer.apply(&id, &data_command(FtAction::Data, "f", b"abc"), &mut out);
        transfer.apply(&id, &data_command(FtAction::Data, "f", b"def"), &mut out);
        transfer.apply(&id, &data_command(FtAction::EndData, "f", b"ghi"), &mut out);
        assert_eq!(
            statuses(&out),
            vec![(FtStatus::Error(FtError::WriteFailed), None)],
            "one error, then the file is ignored"
        );

        transfer.apply(&id, &FtCommand::new(FtAction::Finish), &mut out);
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
        transfer.apply(&id, &file_command("f", "a", FtFileType::Regular), &mut out);
        assert_eq!(statuses(&out), vec![(FtStatus::Started, None)]);
        assert_eq!(staged_in(dir.path()), 0);
        assert_eq!(transfer.open_staged, 0);

        transfer.apply(&id, &data_command(FtAction::Data, "f", b"x"), &mut out);
        assert_eq!(staged_in(dir.path()), 1);
        assert_eq!(transfer.open_staged, 1);

        transfer.apply(&id, &data_command(FtAction::EndData, "f", b"y"), &mut out);
        assert_eq!(transfer.open_staged, 0);
    }

    #[test]
    fn the_seventeenth_open_file_fails_and_the_others_carry_on() {
        let (dir, mut transfer) = fresh();
        let mut out = Vec::new();
        let id = sid("s");
        for n in 0..=MAX_FT_OPEN_STAGED_PER_SESSION {
            transfer.apply(
                &id,
                &file_command(&format!("f{n}"), &format!("a{n}"), FtFileType::Regular),
                &mut out,
            );
        }
        out.clear();
        for n in 0..MAX_FT_OPEN_STAGED_PER_SESSION {
            transfer.apply(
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
        transfer.apply(&id, &data_command(FtAction::Data, &last, b"x"), &mut out);
        assert_eq!(
            statuses(&out),
            vec![(FtStatus::Error(FtError::TooManyFiles), None)]
        );
        assert_eq!(staged_in(dir.path()), MAX_FT_OPEN_STAGED_PER_SESSION);

        // The others are untouched, and finishing one makes room.
        out.clear();
        transfer.apply(&id, &data_command(FtAction::EndData, "f0", b"y"), &mut out);
        assert_eq!(statuses(&out), vec![(FtStatus::Ok, Some(2))]);
        assert_eq!(transfer.open_staged, MAX_FT_OPEN_STAGED_PER_SESSION - 1);
    }

    #[test]
    fn a_temporary_file_that_cannot_be_created_is_a_write_failure() {
        let (dir, mut transfer) = fresh();
        let mut out = Vec::new();
        let id = sid("s");
        transfer.apply(
            &id,
            &file_command("f", "sub/a", FtFileType::Regular),
            &mut out,
        );
        std::fs::remove_dir(dir.path().join("sub")).expect("remove");
        out.clear();

        transfer.apply(&id, &data_command(FtAction::Data, "f", b"x"), &mut out);
        transfer.apply(&id, &data_command(FtAction::Data, "f", b"x"), &mut out);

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
            transfer.apply(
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
