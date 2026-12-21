// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Wire types of the kitty file-transfer protocol (OSC 5113).
//!
//! A program asks the terminal to receive or send files with commands of the
//! form `OSC 5113 ; key=value ; key=value ... ST`
//! (<https://sw.kovidgoyal.net/kitty/file-transfer-protocol/>). This module
//! owns the typed form of one such command ([`FtCommand`]) and of the terminal's
//! replies ([`FtReply`], with its serializer). The tokenising of an incoming
//! packet is in the emulator crate; every size, count and length it admits is
//! capped here by a named constant.
//!
//! Everything in a command comes from the terminal's output and is untrusted:
//! a path, a status text, file data and the bypass password can all be secrets
//! or attacker-chosen, so none of the `Debug` implementations in this module
//! print them.

use std::fmt::{self, Write as _};

use crate::base64;

/// Most `key=value` items a command may carry. The spec defines 15 keys; the
/// rest of the allowance is for keys a newer kitty may add, which are ignored.
pub const MAX_FT_KEYS: usize = 32;

/// Longest `safe_string` value (an id, a file id or a parent id).
///
/// The spec sets no limit; ids are "unique-ish" tokens, and 256 bytes is far
/// past any real one while keeping a per-session table of them small.
pub const MAX_FT_SAFE_STRING_BYTES: usize = 256;

/// Most bytes of file data in one `d` value, before base64. The kitten never
/// sends more per packet, and a bound keeps one packet's decode small.
pub const MAX_FT_DATA_BYTES: usize = 4096;

/// Longest decoded path in `n`, in bytes: Linux `PATH_MAX`.
pub const MAX_FT_PATH_BYTES: usize = 4096;

/// Longest single path component, in bytes: the `NAME_MAX` of common file
/// systems.
pub const MAX_FT_PATH_COMPONENT_BYTES: usize = 255;

/// Longest decoded `st` value. Status texts are short codes and messages; a
/// longer one is not a status.
pub const MAX_FT_STATUS_BYTES: usize = 256;

/// Longest decoded `pw` value. A `sha256:` value is 71 bytes (`sha256:` and 64
/// hex digits); the rest of the allowance is for other schemes.
pub const MAX_FT_BYPASS_BYTES: usize = 256;

/// The size in base64 characters, padding included, of `decoded` bytes.
const fn max_encoded_len(decoded: usize) -> usize {
    decoded.div_ceil(3) * 4
}

/// Decode a base64 value (padded or not) of at most `max_decoded` bytes.
///
/// The encoded length is checked first, so an oversized value is refused before
/// anything is decoded or allocated for it.
fn decode_capped(value: &[u8], max_decoded: usize) -> Option<Vec<u8>> {
    if value.len() > max_encoded_len(max_decoded) {
        return None;
    }
    let bytes = base64::decode(value).ok()?;
    (bytes.len() <= max_decoded).then_some(bytes)
}

/// Decode a `base64_string` value of at most `max_decoded` bytes as UTF-8.
fn decode_capped_text(value: &[u8], max_decoded: usize) -> Option<String> {
    String::from_utf8(decode_capped(value, max_decoded)?).ok()
}

/// Decode an `st` value: base64 UTF-8 of at most [`MAX_FT_STATUS_BYTES`].
/// `None` when it is not.
#[must_use]
pub fn decode_status(value: &[u8]) -> Option<String> {
    decode_capped_text(value, MAX_FT_STATUS_BYTES)
}

/// What a command asks for (`ac`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtAction {
    /// `send`: the client starts a session to send files to the terminal.
    Send,
    /// `file`: the metadata of one file.
    File,
    /// `data`: a chunk of file data that is not the last.
    Data,
    /// `end_data`: the last chunk of a file, possibly empty.
    EndData,
    /// `receive`: the client starts a session to receive files.
    Receive,
    /// `cancel`: abandon the session.
    Cancel,
    /// `status`: a status message.
    Status,
    /// `finish`: the client has sent everything.
    Finish,
}

impl FtAction {
    /// The action named by a wire value, or `None` if it is not one.
    #[must_use]
    pub const fn from_wire(value: &[u8]) -> Option<Self> {
        Some(match value {
            b"send" => Self::Send,
            b"file" => Self::File,
            b"data" => Self::Data,
            b"end_data" => Self::EndData,
            b"receive" => Self::Receive,
            b"cancel" => Self::Cancel,
            b"status" => Self::Status,
            b"finish" => Self::Finish,
            _ => return None,
        })
    }

    /// The wire value.
    #[must_use]
    pub const fn wire(self) -> &'static str {
        match self {
            Self::Send => "send",
            Self::File => "file",
            Self::Data => "data",
            Self::EndData => "end_data",
            Self::Receive => "receive",
            Self::Cancel => "cancel",
            Self::Status => "status",
            Self::Finish => "finish",
        }
    }
}

/// How file data is compressed (`zip`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FtCompression {
    /// `none`.
    #[default]
    None,
    /// `zlib`.
    Zlib,
}

impl FtCompression {
    /// The compression named by a wire value, or `None` if it is not one.
    #[must_use]
    pub const fn from_wire(value: &[u8]) -> Option<Self> {
        match value {
            b"none" => Some(Self::None),
            b"zlib" => Some(Self::Zlib),
            _ => None,
        }
    }
}

/// What kind of file a `file` command describes (`ft`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FtFileType {
    /// `regular`.
    #[default]
    Regular,
    /// `directory`.
    Directory,
    /// `symlink`.
    Symlink,
    /// `link`: a hard link.
    Link,
}

impl FtFileType {
    /// The type named by a wire value, or `None` if it is not one.
    #[must_use]
    pub const fn from_wire(value: &[u8]) -> Option<Self> {
        Some(match value {
            b"regular" => Self::Regular,
            b"directory" => Self::Directory,
            b"symlink" => Self::Symlink,
            b"link" => Self::Link,
            _ => return None,
        })
    }

    /// The wire value.
    #[must_use]
    pub const fn wire(self) -> &'static str {
        match self {
            Self::Regular => "regular",
            Self::Directory => "directory",
            Self::Symlink => "symlink",
            Self::Link => "link",
        }
    }
}

/// How a file's data travels (`tt`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FtTransmission {
    /// `simple`: the bytes of the file.
    #[default]
    Simple,
    /// `rsync`: a binary delta against the file already there.
    Rsync,
}

impl FtTransmission {
    /// The transmission named by a wire value, or `None` if it is not one.
    #[must_use]
    pub const fn from_wire(value: &[u8]) -> Option<Self> {
        match value {
            b"simple" => Some(Self::Simple),
            b"rsync" => Some(Self::Rsync),
            _ => None,
        }
    }
}

/// Which kind of reply the terminal is about to send, for [`FtQuiet`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtReplyClass {
    /// `OK`, `STARTED`, `PROGRESS` or `CANCELED`.
    Acknowledgement,
    /// An error status.
    Error,
    /// Data the client asked for: a listing entry, or file data. The client
    /// cannot proceed without it, so it is never suppressed.
    Data,
}

/// How much the client wants to hear back (`q`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FtQuiet {
    /// `0` (or absent, or any value the spec does not define): every reply.
    #[default]
    Verbose,
    /// `1`: errors and data only.
    ErrorsOnly,
    /// `2`: data only.
    Silent,
}

impl FtQuiet {
    /// The level a parsed `q` integer selects. Anything but 1 and 2 is
    /// [`FtQuiet::Verbose`].
    #[must_use]
    pub const fn from_integer(value: Option<i64>) -> Self {
        match value {
            Some(1) => Self::ErrorsOnly,
            Some(2) => Self::Silent,
            _ => Self::Verbose,
        }
    }

    /// Whether a reply of `class` is sent at this level.
    #[must_use]
    pub const fn allows(self, class: FtReplyClass) -> bool {
        match self {
            Self::Verbose => true,
            Self::ErrorsOnly => !matches!(class, FtReplyClass::Acknowledgement),
            Self::Silent => matches!(class, FtReplyClass::Data),
        }
    }
}

/// A kitty `safe_string`: non-empty, at most [`MAX_FT_SAFE_STRING_BYTES`], and
/// made only of `[0-9a-zA-Z_:./@-]` (the semicolon is not in the set).
///
/// `Debug` prints the length only: an id is chosen by the program.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct SafeString(String);

impl SafeString {
    /// The value, or `None` if it is empty, too long or has a byte outside the
    /// set.
    #[must_use]
    pub fn new(value: &str) -> Option<Self> {
        Self::from_bytes(value.as_bytes())
    }

    /// As [`SafeString::new`], from raw bytes.
    #[must_use]
    pub fn from_bytes(value: &[u8]) -> Option<Self> {
        let in_set = |b: &u8| b.is_ascii_alphanumeric() || b"_:./@-".contains(b);
        if value.is_empty() || value.len() > MAX_FT_SAFE_STRING_BYTES || !value.iter().all(in_set) {
            return None;
        }
        // Every byte is ASCII, so this cannot fail.
        String::from_utf8(value.to_vec()).ok().map(Self)
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The length in bytes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Always false: a `SafeString` is never empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SafeString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SafeString({} bytes)", self.0.len())
    }
}

/// The path in a command's `n` key.
///
/// No path interpretation happens here: the check only guarantees the text is
/// one the file system could be asked about (no NUL, within the length limits).
#[derive(Clone, PartialEq, Eq, Default)]
pub enum FtName {
    /// No `n` key.
    #[default]
    Absent,
    /// A name within the limits.
    Valid(String),
    /// An `n` that is not base64, not UTF-8, empty, holds a NUL, or is over
    /// [`MAX_FT_PATH_BYTES`] or has a component over
    /// [`MAX_FT_PATH_COMPONENT_BYTES`]. The handler answers `EINVAL`.
    Invalid,
}

impl FtName {
    /// Classify the text of a decoded name.
    #[must_use]
    pub fn from_text(text: String) -> Self {
        let within_limits = !text.is_empty()
            && text.len() <= MAX_FT_PATH_BYTES
            && !text.contains('\0')
            && text
                .split('/')
                .all(|component| component.len() <= MAX_FT_PATH_COMPONENT_BYTES);
        if within_limits {
            Self::Valid(text)
        } else {
            Self::Invalid
        }
    }

    /// Classify a base64 `n` value (padded or not).
    #[must_use]
    pub fn from_base64(value: &[u8]) -> Self {
        decode_capped_text(value, MAX_FT_PATH_BYTES).map_or(Self::Invalid, Self::from_text)
    }
}

impl fmt::Debug for FtName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Absent => f.write_str("Absent"),
            Self::Valid(text) => write!(f, "Valid({} bytes)", text.len()),
            Self::Invalid => f.write_str("Invalid"),
        }
    }
}

/// The file data in a command's `d` key.
#[derive(Clone, PartialEq, Eq, Default)]
pub enum FtData {
    /// No `d` key.
    #[default]
    Absent,
    /// The decoded bytes, at most [`MAX_FT_DATA_BYTES`].
    Bytes(Vec<u8>),
    /// A `d` that is not base64, or decodes to more than [`MAX_FT_DATA_BYTES`].
    /// The handler fails the file with `EINVAL`.
    Invalid,
}

impl FtData {
    /// Classify a base64 `d` value (padded or not). A value too long to decode
    /// within the limit is refused without being decoded.
    #[must_use]
    pub fn from_base64(value: &[u8]) -> Self {
        decode_capped(value, MAX_FT_DATA_BYTES).map_or(Self::Invalid, Self::Bytes)
    }
}

impl fmt::Debug for FtData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Absent => f.write_str("Absent"),
            Self::Bytes(bytes) => write!(f, "Bytes({} bytes)", bytes.len()),
            Self::Invalid => f.write_str("Invalid"),
        }
    }
}

/// The decoded `pw` of a command: the client's hash of the bypass password.
///
/// It is compared with the configured password and nothing else. `Debug`
/// prints no content, and there is no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct FtSecret(String);

impl FtSecret {
    /// The secret, or `None` if it is over [`MAX_FT_BYPASS_BYTES`].
    #[must_use]
    pub fn new(text: String) -> Option<Self> {
        (text.len() <= MAX_FT_BYPASS_BYTES).then_some(Self(text))
    }

    /// Decode a base64 `pw` value (padded or not).
    #[must_use]
    pub fn from_base64(value: &[u8]) -> Option<Self> {
        Self::new(decode_capped_text(value, MAX_FT_BYPASS_BYTES)?)
    }

    /// The text. For the bypass check only: it must not be logged, stored or
    /// sent anywhere.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for FtSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FtSecret(<redacted>)")
    }
}

/// One parsed OSC 5113 command from the program.
///
/// A key that is absent, or whose value is invalid, is `None` or its default;
/// a key given twice keeps its last value. The handler decides what a missing
/// field means for the action.
#[derive(Clone, PartialEq, Eq)]
pub struct FtCommand {
    /// `ac`.
    pub action: FtAction,
    /// `id`: the session.
    pub id: Option<SafeString>,
    /// `fid`: the file within the session.
    pub file_id: Option<SafeString>,
    /// `pr`: the file id of the parent directory.
    pub parent: Option<SafeString>,
    /// `zip`.
    pub compression: FtCompression,
    /// `ft`.
    pub file_type: FtFileType,
    /// `tt`.
    pub transmission: FtTransmission,
    /// `q`.
    pub quiet: FtQuiet,
    /// `pw`.
    pub bypass: Option<FtSecret>,
    /// `mod`: nanoseconds since the epoch; `-1` (unspecified) is `None`.
    pub mtime: Option<i64>,
    /// `prm`: the permission bits; `-1` (unspecified) is `None`.
    pub permissions: Option<i64>,
    /// `sz`: bytes; `-1` (unspecified) is `None`.
    pub size: Option<i64>,
    /// `n`.
    pub name: FtName,
    /// `st`, decoded.
    pub status: Option<String>,
    /// `d`.
    pub data: FtData,
}

impl FtCommand {
    /// A command of `action` with every other field absent or default.
    #[must_use]
    pub const fn new(action: FtAction) -> Self {
        Self {
            action,
            id: None,
            file_id: None,
            parent: None,
            compression: FtCompression::None,
            file_type: FtFileType::Regular,
            transmission: FtTransmission::Simple,
            quiet: FtQuiet::Verbose,
            bypass: None,
            mtime: None,
            permissions: None,
            size: None,
            name: FtName::Absent,
            status: None,
            data: FtData::Absent,
        }
    }
}

impl fmt::Debug for FtCommand {
    /// Prints the action, the enums and the integers, and for everything the
    /// program supplied as text or bytes only its length or kind.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FtCommand")
            .field("action", &self.action)
            .field("id", &self.id)
            .field("file_id", &self.file_id)
            .field("parent", &self.parent)
            .field("compression", &self.compression)
            .field("file_type", &self.file_type)
            .field("transmission", &self.transmission)
            .field("quiet", &self.quiet)
            .field("bypass", &self.bypass)
            .field("mtime", &self.mtime)
            .field("permissions", &self.permissions)
            .field("size", &self.size)
            .field("name", &self.name)
            .field("status_bytes", &self.status.as_ref().map(String::len))
            .field("data", &self.data)
            .finish()
    }
}

/// An error the terminal reports. Each has one fixed wire text with no path and
/// no operating-system message, so a reply tells a remote program nothing about
/// this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtError {
    /// The user said no at the consent prompt.
    RefusedByUser,
    /// File transfer is switched off.
    Disabled,
    /// A consent request was not shown: too many are pending.
    NotAsked,
    /// The path is outside what a transfer may touch.
    PathRefused,
    /// The name is malformed.
    InvalidName,
    /// A file id was used twice in a session.
    DuplicateFileId,
    /// A data packet is malformed or oversized.
    InvalidData,
    /// Writing a file failed.
    WriteFailed,
    /// Reading a file failed.
    ReadFailed,
    /// A file does not exist (or cannot be told apart from one that does not).
    NotFound,
    /// A directory is where a file would go.
    IsDirectory,
    /// A link's target is not valid.
    UnknownLinkTarget,
    /// A hard link names a file id that was not sent.
    UnknownLinkFile,
    /// A receive session has more files than the limit.
    TooManyFiles,
    /// A receive session has more file specs than the limit.
    TooManyFileSpecs,
    /// A receive session matched no files.
    NoFiles,
    /// This platform cannot create symbolic links.
    SymlinkUnsupported,
    /// An rsync delta is malformed.
    InvalidDelta,
    /// An rsync signature is over the limit.
    SignatureTooLarge,
    /// Moving the finished file into place failed.
    CommitFailed,
    /// A packet was over the size cap.
    PacketTooLarge,
    /// A packet was dropped before it reached the handler.
    PacketLost,
    /// A command arrived before the session was accepted.
    ProtocolViolation,
}

impl FtError {
    /// The wire text: `CODE:message`, with no space after the colon.
    #[must_use]
    pub const fn wire(self) -> &'static str {
        match self {
            Self::RefusedByUser => "EPERM:User refused the transfer",
            Self::Disabled => "EPERM:File transfer is disabled",
            Self::NotAsked => "EBUSY:Too many pending requests",
            Self::PathRefused => "EPERM:Path not allowed",
            Self::InvalidName => "EINVAL:Invalid file name",
            Self::DuplicateFileId => "EINVAL:Duplicate file id",
            Self::InvalidData => "EINVAL:Invalid data",
            Self::WriteFailed => "EIO:Failed to write to file",
            Self::ReadFailed => "EIO:Could not read",
            Self::NotFound => "ENOENT:Does not exist",
            Self::IsDirectory => "EISDIR:Cannot replace a directory with a file",
            Self::UnknownLinkTarget => "EINVAL:Unknown link target",
            Self::UnknownLinkFile => "EINVAL:Link target was not transmitted",
            Self::TooManyFiles => "EINVAL:Too many files",
            Self::TooManyFileSpecs => "EINVAL:Too many file specs",
            Self::NoFiles => "ENOENT:No files found",
            Self::SymlinkUnsupported => "EPERM:Cannot create symlinks",
            Self::InvalidDelta => "EINVAL:Invalid delta",
            Self::SignatureTooLarge => "EINVAL:Signature too large",
            Self::CommitFailed => "EIO:Failed to commit",
            Self::PacketTooLarge => "EINVAL:Packet too large",
            Self::PacketLost => "EINVAL:Packet lost",
            Self::ProtocolViolation => "EINVAL:Command before OK",
        }
    }
}

/// The status a `status` reply carries (`st`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtStatus {
    /// `OK`.
    Ok,
    /// `STARTED`.
    Started,
    /// `PROGRESS`.
    Progress,
    /// `CANCELED`.
    Canceled,
    /// An error.
    Error(FtError),
}

impl FtStatus {
    /// The wire text.
    #[must_use]
    pub const fn wire(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Started => "STARTED",
            Self::Progress => "PROGRESS",
            Self::Canceled => "CANCELED",
            Self::Error(error) => error.wire(),
        }
    }
}

/// Whether a [`FtReply::Data`] chunk is the last of its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtDataEnd {
    /// More chunks follow: `ac=data`.
    More,
    /// The last chunk, possibly empty: `ac=end_data`.
    Last,
}

/// One reply from the terminal to the program.
///
/// Only keys the kitty kitten accepts are ever emitted (`ac`, `id`, `fid`,
/// `st`, `sz`, `tt`, `n`, `d`, and for a listing entry `pr`, `mod`, `prm`,
/// `ft`): the kitten aborts on a key it does not know.
#[derive(Clone, PartialEq, Eq)]
pub enum FtReply {
    /// A `status` reply.
    Status {
        /// The session.
        id: SafeString,
        /// The file, when the status is about one file.
        file_id: Option<SafeString>,
        /// The status.
        status: FtStatus,
        /// `sz`: bytes, for the progress and completion of a file.
        size: Option<u64>,
        /// `tt`: emitted only for [`FtTransmission::Rsync`], which tells the
        /// client the destination exists and a delta will do.
        transmission: Option<FtTransmission>,
        /// `n`: a name the client needs (it is never a local path).
        name: Option<String>,
    },
    /// One entry of a receive session's listing: a `file` action.
    ListingEntry {
        /// The session.
        id: SafeString,
        /// The client's id for the spec the entry answers.
        file_id: SafeString,
        /// `st`: this entry's counter, as text.
        entry_id: SafeString,
        /// `pr`: the counter of the parent directory's entry.
        parent: Option<SafeString>,
        /// `n`: the absolute path.
        name: String,
        /// `sz`.
        size: u64,
        /// `mod`, in nanoseconds since the epoch.
        mtime: i64,
        /// `prm`.
        permissions: u32,
        /// `ft`: omitted for a regular file.
        file_type: FtFileType,
        /// `d`: the counter of the entry a link points at, when it is listed.
        link_target: Option<SafeString>,
    },
    /// The end of a listing: an `OK` that names the home directory. It is the
    /// answer to the listing, so it is [`FtReplyClass::Data`] and is never
    /// suppressed by `q`.
    ListingDone {
        /// The session.
        id: SafeString,
        /// `n`: the home directory.
        home: String,
    },
    /// A chunk of a file the client asked for.
    Data {
        /// The session.
        id: SafeString,
        /// The client's id for the file.
        file_id: SafeString,
        /// At most [`MAX_FT_DATA_BYTES`] bytes.
        chunk: Vec<u8>,
        /// Whether it is the last chunk.
        end: FtDataEnd,
    },
}

/// Append `;key=<value>` for a text value.
fn push_text(out: &mut String, key: &str, value: &str) {
    out.push(';');
    out.push_str(key);
    out.push('=');
    out.push_str(value);
}

/// Append `;key=<base64 of bytes>`, unpadded.
fn push_base64(out: &mut String, key: &str, value: &[u8]) {
    push_text(out, key, &base64::encode_unpadded(value));
}

/// Append `;key=<number>`.
fn push_number(out: &mut String, key: &str, value: impl fmt::Display) {
    out.push(';');
    out.push_str(key);
    out.push('=');
    // Writing to a `String` cannot fail.
    let _ = write!(out, "{value}");
}

impl FtReply {
    /// Whether `q` may suppress this reply.
    #[must_use]
    pub const fn class(&self) -> FtReplyClass {
        match self {
            Self::Status { status, .. } => match status {
                FtStatus::Error(_) => FtReplyClass::Error,
                FtStatus::Ok | FtStatus::Started | FtStatus::Progress | FtStatus::Canceled => {
                    FtReplyClass::Acknowledgement
                }
            },
            Self::ListingEntry { .. } | Self::ListingDone { .. } | Self::Data { .. } => {
                FtReplyClass::Data
            }
        }
    }

    /// Append the OSC body: `5113;` and the keys, without the OSC introducer
    /// or terminator (the writer frames it for the current C1 mode).
    ///
    /// Every base64 value is unpadded, which the kitten requires.
    pub fn serialize_into(&self, out: &mut String) {
        out.push_str("5113;ac=");
        match self {
            Self::Status {
                id,
                file_id,
                status,
                size,
                transmission,
                name,
            } => {
                out.push_str(FtAction::Status.wire());
                push_text(out, "id", id.as_str());
                if let Some(file_id) = file_id {
                    push_text(out, "fid", file_id.as_str());
                }
                push_base64(out, "st", status.wire().as_bytes());
                if let Some(size) = size {
                    push_number(out, "sz", size);
                }
                if matches!(transmission, Some(FtTransmission::Rsync)) {
                    push_text(out, "tt", "rsync");
                }
                if let Some(name) = name {
                    push_base64(out, "n", name.as_bytes());
                }
            }
            Self::ListingEntry {
                id,
                file_id,
                entry_id,
                parent,
                name,
                size,
                mtime,
                permissions,
                file_type,
                link_target,
            } => {
                out.push_str(FtAction::File.wire());
                push_text(out, "id", id.as_str());
                push_text(out, "fid", file_id.as_str());
                push_base64(out, "st", entry_id.as_str().as_bytes());
                if let Some(parent) = parent {
                    push_text(out, "pr", parent.as_str());
                }
                push_base64(out, "n", name.as_bytes());
                push_number(out, "sz", size);
                push_number(out, "mod", mtime);
                push_number(out, "prm", permissions);
                if !matches!(file_type, FtFileType::Regular) {
                    push_text(out, "ft", file_type.wire());
                }
                if let Some(target) = link_target {
                    push_base64(out, "d", target.as_str().as_bytes());
                }
            }
            Self::ListingDone { id, home } => {
                out.push_str(FtAction::Status.wire());
                push_text(out, "id", id.as_str());
                push_base64(out, "st", FtStatus::Ok.wire().as_bytes());
                push_base64(out, "n", home.as_bytes());
            }
            Self::Data {
                id,
                file_id,
                chunk,
                end,
            } => {
                out.push_str(match end {
                    FtDataEnd::More => FtAction::Data.wire(),
                    FtDataEnd::Last => FtAction::EndData.wire(),
                });
                push_text(out, "id", id.as_str());
                push_text(out, "fid", file_id.as_str());
                if !chunk.is_empty() {
                    push_base64(out, "d", chunk);
                }
            }
        }
    }
}

impl fmt::Debug for FtReply {
    /// Prints the shape and the numbers, never a name or a byte of data: a
    /// reply carries local paths and file contents.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Status {
                status,
                size,
                transmission,
                name,
                ..
            } => f
                .debug_struct("Status")
                .field("status", status)
                .field("size", size)
                .field("transmission", transmission)
                .field("name_bytes", &name.as_ref().map(String::len))
                .finish_non_exhaustive(),
            Self::ListingEntry {
                name,
                size,
                file_type,
                ..
            } => f
                .debug_struct("ListingEntry")
                .field("name_bytes", &name.len())
                .field("size", size)
                .field("file_type", file_type)
                .finish_non_exhaustive(),
            Self::ListingDone { home, .. } => f
                .debug_struct("ListingDone")
                .field("home_bytes", &home.len())
                .finish_non_exhaustive(),
            Self::Data { chunk, end, .. } => f
                .debug_struct("Data")
                .field("chunk_bytes", &chunk.len())
                .field("end", end)
                .finish_non_exhaustive(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn safe(text: &str) -> SafeString {
        SafeString::new(text).expect("a valid safe string")
    }

    fn serialized(reply: &FtReply) -> String {
        let mut out = String::new();
        reply.serialize_into(&mut out);
        out
    }

    // ── caps, at the limit and one past ─────────────────────────────────────

    #[test]
    fn safe_string_accepts_the_whole_alphabet_and_nothing_else() {
        let all = "azAZ09_:./@-";
        assert_eq!(
            SafeString::new(all).map(|s| s.as_str().to_owned()),
            Some(all.to_owned())
        );
        for bad in [
            ";", " ", "a b", "é", "a=b", "a\0", "a\n", "a,b", "a+b", "a\\b",
        ] {
            assert!(SafeString::new(bad).is_none(), "{bad:?}");
        }
        assert!(SafeString::new("").is_none());
        assert!(SafeString::from_bytes(b"ok").is_some());
        assert!(SafeString::from_bytes(&[0xff]).is_none());
    }

    #[test]
    fn safe_string_cap_is_at_the_limit_and_refuses_one_past() {
        let at = "a".repeat(MAX_FT_SAFE_STRING_BYTES);
        let over = "a".repeat(MAX_FT_SAFE_STRING_BYTES + 1);
        let value = SafeString::new(&at).expect("at the cap");
        assert_eq!(value.len(), MAX_FT_SAFE_STRING_BYTES);
        assert!(!value.is_empty());
        assert!(SafeString::new(&over).is_none());
    }

    #[test]
    fn name_cap_is_at_the_limit_and_refuses_one_past() {
        let at = "a".repeat(MAX_FT_PATH_COMPONENT_BYTES);
        assert_eq!(FtName::from_text(at.clone()), FtName::Valid(at));
        let over = "a".repeat(MAX_FT_PATH_COMPONENT_BYTES + 1);
        assert_eq!(FtName::from_text(over), FtName::Invalid);

        // The total length: a leading slash and 16 components of 255 with 15
        // separators between them is exactly 4096.
        let component = "a".repeat(MAX_FT_PATH_COMPONENT_BYTES);
        let path = format!("/{}", vec![component.as_str(); 16].join("/"));
        assert_eq!(path.len(), MAX_FT_PATH_BYTES);
        assert_eq!(FtName::from_text(path.clone()), FtName::Valid(path.clone()));
        // One more byte, in an empty trailing component, is over the total
        // alone: every component is still within its own limit.
        assert_eq!(FtName::from_text(path + "/"), FtName::Invalid);
    }

    #[test]
    fn name_refuses_nul_and_empty_and_non_utf8() {
        assert_eq!(FtName::from_text("a\0b".to_owned()), FtName::Invalid);
        assert_eq!(FtName::from_text(String::new()), FtName::Invalid);
        assert_eq!(
            FtName::from_base64(b"/w"),
            FtName::Invalid,
            "0xff is not UTF-8"
        );
        assert_eq!(FtName::from_base64(b"!!!!"), FtName::Invalid);
    }

    #[test]
    fn name_decodes_padded_and_unpadded() {
        for encoded in [&b"c29tZWZpbGU="[..], b"c29tZWZpbGU"] {
            assert_eq!(
                FtName::from_base64(encoded),
                FtName::Valid("somefile".to_owned())
            );
        }
    }

    #[test]
    fn name_encoded_over_the_limit_is_refused_without_decoding() {
        let at = base64::encode(&vec![b'a'; MAX_FT_PATH_BYTES]);
        // 4096 'a's is one component over 255, so use slashes to stay legal.
        let legal: Vec<u8> = (0..MAX_FT_PATH_BYTES)
            .map(|i| if i % 100 == 99 { b'/' } else { b'a' })
            .collect();
        assert!(matches!(
            FtName::from_base64(base64::encode(&legal).as_bytes()),
            FtName::Valid(_)
        ));
        assert_eq!(FtName::from_base64(at.as_bytes()), FtName::Invalid);

        let mut over = legal;
        over.push(b'a');
        assert_eq!(
            FtName::from_base64(base64::encode(&over).as_bytes()),
            FtName::Invalid
        );
        let way_over = vec![b'a'; MAX_FT_PATH_BYTES + 3];
        assert_eq!(
            FtName::from_base64(base64::encode(&way_over).as_bytes()),
            FtName::Invalid
        );
    }

    #[test]
    fn data_cap_is_at_the_limit_and_refuses_one_past() {
        let at = vec![7_u8; MAX_FT_DATA_BYTES];
        for encoded in [base64::encode(&at), base64::encode_unpadded(&at)] {
            assert_eq!(
                FtData::from_base64(encoded.as_bytes()),
                FtData::Bytes(at.clone())
            );
        }
        // 4097 bytes encodes to the same 5464 characters as 4096, so the length
        // pre-check passes and the decoded size is what refuses it.
        let over = vec![7_u8; MAX_FT_DATA_BYTES + 1];
        assert_eq!(base64::encode(&over).len(), base64::encode(&at).len());
        assert_eq!(
            FtData::from_base64(base64::encode(&over).as_bytes()),
            FtData::Invalid
        );
        // A value too long for any 4096-byte payload is refused on length alone.
        let longer = vec![7_u8; MAX_FT_DATA_BYTES + 3];
        assert_eq!(
            FtData::from_base64(base64::encode(&longer).as_bytes()),
            FtData::Invalid
        );
    }

    #[test]
    fn data_that_is_not_base64_is_invalid() {
        for bad in [&b"!!!!"[..], b"A", b"AQ=A", b"AQID AQID"] {
            assert_eq!(FtData::from_base64(bad), FtData::Invalid, "{bad:?}");
        }
        assert_eq!(FtData::from_base64(b"AQID"), FtData::Bytes(vec![1, 2, 3]));
    }

    #[test]
    fn status_cap_is_at_the_limit_and_refuses_one_past() {
        let at = "s".repeat(MAX_FT_STATUS_BYTES);
        let encoded = base64::encode(at.as_bytes());
        assert_eq!(decode_status(encoded.as_bytes()), Some(at));
        let over = "s".repeat(MAX_FT_STATUS_BYTES + 1);
        assert_eq!(
            decode_status(base64::encode(over.as_bytes()).as_bytes()),
            None
        );
        assert_eq!(decode_status(b"/w"), None, "not UTF-8");
    }

    #[test]
    fn bypass_cap_is_at_the_limit_and_refuses_one_past() {
        let at = "p".repeat(MAX_FT_BYPASS_BYTES);
        let secret = FtSecret::from_base64(base64::encode(at.as_bytes()).as_bytes());
        assert_eq!(secret.as_ref().map(FtSecret::expose), Some(at.as_str()));
        let over = "p".repeat(MAX_FT_BYPASS_BYTES + 1);
        assert!(FtSecret::from_base64(base64::encode(over.as_bytes()).as_bytes()).is_none());
        assert!(FtSecret::new(over).is_none());
        assert!(FtSecret::new("p".repeat(MAX_FT_BYPASS_BYTES)).is_some());
    }

    #[test]
    fn bypass_decodes_padded_and_unpadded() {
        assert_eq!(
            FtSecret::from_base64(b"c2VjcmV0")
                .as_ref()
                .map(FtSecret::expose),
            Some("secret")
        );
        for encoded in [&b"YQ=="[..], b"YQ"] {
            assert_eq!(
                FtSecret::from_base64(encoded)
                    .as_ref()
                    .map(FtSecret::expose),
                Some("a")
            );
        }
    }

    #[test]
    fn named_caps_have_their_documented_values() {
        assert_eq!(MAX_FT_KEYS, 32);
        assert_eq!(MAX_FT_SAFE_STRING_BYTES, 256);
        assert_eq!(MAX_FT_DATA_BYTES, 4096);
        assert_eq!(MAX_FT_PATH_BYTES, 4096);
        assert_eq!(MAX_FT_PATH_COMPONENT_BYTES, 255);
        assert_eq!(MAX_FT_STATUS_BYTES, 256);
        assert_eq!(MAX_FT_BYPASS_BYTES, 256);
        assert_eq!(max_encoded_len(MAX_FT_DATA_BYTES), 5464);
    }

    // ── enums and quiet ─────────────────────────────────────────────────────

    #[test]
    fn every_action_round_trips_its_wire_value() {
        for action in [
            FtAction::Send,
            FtAction::File,
            FtAction::Data,
            FtAction::EndData,
            FtAction::Receive,
            FtAction::Cancel,
            FtAction::Status,
            FtAction::Finish,
        ] {
            assert_eq!(FtAction::from_wire(action.wire().as_bytes()), Some(action));
        }
        for bad in [&b""[..], b"SEND", b"enddata", b"send ", b"x"] {
            assert_eq!(FtAction::from_wire(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn compression_file_type_and_transmission_values() {
        assert_eq!(FtCompression::from_wire(b"none"), Some(FtCompression::None));
        assert_eq!(FtCompression::from_wire(b"zlib"), Some(FtCompression::Zlib));
        assert_eq!(FtCompression::from_wire(b"gzip"), None);
        assert_eq!(
            FtTransmission::from_wire(b"simple"),
            Some(FtTransmission::Simple)
        );
        assert_eq!(
            FtTransmission::from_wire(b"rsync"),
            Some(FtTransmission::Rsync)
        );
        assert_eq!(FtTransmission::from_wire(b"rsync2"), None);
        for file_type in [
            FtFileType::Regular,
            FtFileType::Directory,
            FtFileType::Symlink,
            FtFileType::Link,
        ] {
            assert_eq!(
                FtFileType::from_wire(file_type.wire().as_bytes()),
                Some(file_type)
            );
        }
        assert_eq!(FtFileType::from_wire(b"fifo"), None);
        assert_eq!(FtCompression::default(), FtCompression::None);
        assert_eq!(FtFileType::default(), FtFileType::Regular);
        assert_eq!(FtTransmission::default(), FtTransmission::Simple);
    }

    #[test]
    fn quiet_levels_select_which_replies_are_sent() {
        use FtReplyClass::{Acknowledgement, Data, Error};
        assert_eq!(FtQuiet::from_integer(None), FtQuiet::Verbose);
        assert_eq!(FtQuiet::from_integer(Some(0)), FtQuiet::Verbose);
        assert_eq!(FtQuiet::from_integer(Some(1)), FtQuiet::ErrorsOnly);
        assert_eq!(FtQuiet::from_integer(Some(2)), FtQuiet::Silent);
        for other in [3, 99, -2, i64::MAX, i64::MIN] {
            assert_eq!(
                FtQuiet::from_integer(Some(other)),
                FtQuiet::Verbose,
                "{other}"
            );
        }
        assert_eq!(FtQuiet::default(), FtQuiet::Verbose);

        for class in [Acknowledgement, Error, Data] {
            assert!(FtQuiet::Verbose.allows(class));
        }
        assert!(!FtQuiet::ErrorsOnly.allows(Acknowledgement));
        assert!(FtQuiet::ErrorsOnly.allows(Error));
        assert!(FtQuiet::ErrorsOnly.allows(Data));
        assert!(!FtQuiet::Silent.allows(Acknowledgement));
        assert!(!FtQuiet::Silent.allows(Error));
        assert!(FtQuiet::Silent.allows(Data));
    }

    // ── Debug never prints the payload ──────────────────────────────────────

    #[test]
    fn debug_of_a_command_and_its_secrets_prints_no_payload() {
        let mut command = FtCommand::new(FtAction::File);
        command.id = SafeString::new("sessionmark");
        command.bypass = FtSecret::new("PASSWORDMARK".to_owned());
        command.name = FtName::Valid("/home/PATHMARK/file".to_owned());
        command.status = Some("STATUSMARK".to_owned());
        command.data = FtData::Bytes(b"DATAMARK".to_vec());

        for shown in [format!("{command:?}"), format!("{command:#?}")] {
            for secret in [
                "PASSWORDMARK",
                "PATHMARK",
                "STATUSMARK",
                "DATAMARK",
                "sessionmark",
            ] {
                assert!(!shown.contains(secret), "{secret} in {shown}");
            }
            assert!(shown.contains("redacted"), "{shown}");
            assert!(shown.contains("File"), "{shown}");
        }
        assert_eq!(
            format!("{:?}", command.bypass),
            "Some(FtSecret(<redacted>))"
        );
        assert_eq!(format!("{:?}", command.name), "Valid(19 bytes)");
        assert_eq!(format!("{:?}", command.data), "Bytes(8 bytes)");
        assert_eq!(format!("{:?}", FtName::Absent), "Absent");
        assert_eq!(format!("{:?}", FtData::Invalid), "Invalid");
        assert_eq!(format!("{:?}", safe("abc")), "SafeString(3 bytes)");
        assert_eq!(
            command.bypass.as_ref().map(FtSecret::expose),
            Some("PASSWORDMARK")
        );
    }

    #[test]
    fn debug_of_a_reply_prints_no_name_or_data() {
        let replies = [
            FtReply::Status {
                id: safe("i"),
                file_id: None,
                status: FtStatus::Ok,
                size: Some(1),
                transmission: None,
                name: Some("NAMEMARK".to_owned()),
            },
            FtReply::ListingEntry {
                id: safe("i"),
                file_id: safe("f"),
                entry_id: safe("0"),
                parent: None,
                name: "NAMEMARK".to_owned(),
                size: 1,
                mtime: 2,
                permissions: 3,
                file_type: FtFileType::Regular,
                link_target: None,
            },
            FtReply::ListingDone {
                id: safe("i"),
                home: "NAMEMARK".to_owned(),
            },
            FtReply::Data {
                id: safe("i"),
                file_id: safe("f"),
                chunk: b"NAMEMARK".to_vec(),
                end: FtDataEnd::Last,
            },
        ];
        for reply in &replies {
            let shown = format!("{reply:?}");
            assert!(!shown.contains("NAMEMARK"), "{shown}");
            assert!(!shown.contains("78, 65"), "{shown}");
        }
    }

    // ── reply serialization ─────────────────────────────────────────────────

    #[test]
    fn every_error_has_its_exact_wire_text() {
        let cases = [
            (FtError::RefusedByUser, "EPERM:User refused the transfer"),
            (FtError::Disabled, "EPERM:File transfer is disabled"),
            (FtError::NotAsked, "EBUSY:Too many pending requests"),
            (FtError::PathRefused, "EPERM:Path not allowed"),
            (FtError::InvalidName, "EINVAL:Invalid file name"),
            (FtError::DuplicateFileId, "EINVAL:Duplicate file id"),
            (FtError::InvalidData, "EINVAL:Invalid data"),
            (FtError::WriteFailed, "EIO:Failed to write to file"),
            (FtError::ReadFailed, "EIO:Could not read"),
            (FtError::NotFound, "ENOENT:Does not exist"),
            (
                FtError::IsDirectory,
                "EISDIR:Cannot replace a directory with a file",
            ),
            (FtError::UnknownLinkTarget, "EINVAL:Unknown link target"),
            (
                FtError::UnknownLinkFile,
                "EINVAL:Link target was not transmitted",
            ),
            (FtError::TooManyFiles, "EINVAL:Too many files"),
            (FtError::TooManyFileSpecs, "EINVAL:Too many file specs"),
            (FtError::NoFiles, "ENOENT:No files found"),
            (FtError::SymlinkUnsupported, "EPERM:Cannot create symlinks"),
            (FtError::InvalidDelta, "EINVAL:Invalid delta"),
            (FtError::SignatureTooLarge, "EINVAL:Signature too large"),
            (FtError::CommitFailed, "EIO:Failed to commit"),
            (FtError::PacketTooLarge, "EINVAL:Packet too large"),
            (FtError::PacketLost, "EINVAL:Packet lost"),
            (FtError::ProtocolViolation, "EINVAL:Command before OK"),
        ];
        for (error, wire) in cases {
            assert_eq!(error.wire(), wire);
            assert_eq!(FtStatus::Error(error).wire(), wire);
        }
        assert_eq!(FtStatus::Ok.wire(), "OK");
        assert_eq!(FtStatus::Started.wire(), "STARTED");
        assert_eq!(FtStatus::Progress.wire(), "PROGRESS");
        assert_eq!(FtStatus::Canceled.wire(), "CANCELED");
    }

    #[test]
    fn status_reply_serializes_byte_exact() {
        let reply = FtReply::Status {
            id: safe("test"),
            file_id: None,
            status: FtStatus::Ok,
            size: None,
            transmission: None,
            name: None,
        };
        // "OK" is `T0s=` padded; unpadded it is `T0s`.
        assert_eq!(serialized(&reply), "5113;ac=status;id=test;st=T0s");

        let reply = FtReply::Status {
            id: safe("test"),
            file_id: Some(safe("f1")),
            status: FtStatus::Progress,
            size: Some(42),
            transmission: Some(FtTransmission::Rsync),
            name: Some("somefile".to_owned()),
        };
        assert_eq!(
            serialized(&reply),
            "5113;ac=status;id=test;fid=f1;st=UFJPR1JFU1M;sz=42;tt=rsync;n=c29tZWZpbGU"
        );
    }

    #[test]
    fn simple_transmission_is_never_emitted() {
        let reply = FtReply::Status {
            id: safe("t"),
            file_id: None,
            status: FtStatus::Started,
            size: None,
            transmission: Some(FtTransmission::Simple),
            name: None,
        };
        assert!(!serialized(&reply).contains("tt="));
    }

    #[test]
    fn error_reply_serializes_the_fixed_text() {
        let reply = FtReply::Status {
            id: safe("test"),
            file_id: None,
            status: FtStatus::Error(FtError::RefusedByUser),
            size: None,
            transmission: None,
            name: None,
        };
        let text = serialized(&reply);
        let encoded = text
            .strip_prefix("5113;ac=status;id=test;st=")
            .expect("shape");
        assert_eq!(
            base64::decode(encoded.as_bytes()).expect("base64"),
            b"EPERM:User refused the transfer"
        );
        assert!(!encoded.contains('='));
    }

    #[test]
    fn listing_entry_serializes_byte_exact() {
        let entry = FtReply::ListingEntry {
            id: safe("s"),
            file_id: safe("f"),
            entry_id: safe("0"),
            parent: None,
            name: "/a".to_owned(),
            size: 3,
            mtime: 1_700_000_000_000_000_000,
            permissions: 0o644,
            file_type: FtFileType::Regular,
            link_target: None,
        };
        // "0" is `MA`, "/a" is `L2E`.
        assert_eq!(
            serialized(&entry),
            "5113;ac=file;id=s;fid=f;st=MA;n=L2E;sz=3;mod=1700000000000000000;prm=420"
        );

        let link = FtReply::ListingEntry {
            id: safe("s"),
            file_id: safe("f"),
            entry_id: safe("1"),
            parent: Some(safe("0")),
            name: "/a".to_owned(),
            size: 0,
            mtime: 5,
            permissions: 0o777,
            file_type: FtFileType::Symlink,
            link_target: Some(safe("0")),
        };
        assert_eq!(
            serialized(&link),
            "5113;ac=file;id=s;fid=f;st=MQ;pr=0;n=L2E;sz=0;mod=5;prm=511;ft=symlink;d=MA"
        );
    }

    #[test]
    fn listing_done_serializes_byte_exact() {
        let done = FtReply::ListingDone {
            id: safe("s"),
            home: "/a".to_owned(),
        };
        assert_eq!(serialized(&done), "5113;ac=status;id=s;st=T0s;n=L2E");
    }

    #[test]
    fn data_reply_serializes_byte_exact() {
        let more = FtReply::Data {
            id: safe("s"),
            file_id: safe("f"),
            chunk: vec![1, 2, 3, 4],
            end: FtDataEnd::More,
        };
        assert_eq!(serialized(&more), "5113;ac=data;id=s;fid=f;d=AQIDBA");
        let last = FtReply::Data {
            id: safe("s"),
            file_id: safe("f"),
            chunk: vec![1, 2, 3],
            end: FtDataEnd::Last,
        };
        assert_eq!(serialized(&last), "5113;ac=end_data;id=s;fid=f;d=AQID");
        let empty = FtReply::Data {
            id: safe("s"),
            file_id: safe("f"),
            chunk: Vec::new(),
            end: FtDataEnd::Last,
        };
        assert_eq!(serialized(&empty), "5113;ac=end_data;id=s;fid=f");
    }

    #[test]
    fn no_reply_carries_base64_padding() {
        // Lengths of 1 and 2 mod 3 would pad if the encoder did.
        let assert_unpadded = |text: &str| {
            for item in text.split(';') {
                let value = item.split_once('=').map_or("", |(_, value)| value);
                assert!(!value.ends_with('='), "{item} in {text}");
            }
        };
        for len in 0..8_usize {
            let reply = FtReply::Data {
                id: safe("s"),
                file_id: safe("f"),
                chunk: vec![0xa5; len],
                end: FtDataEnd::More,
            };
            assert_unpadded(&serialized(&reply));
            let reply = FtReply::Status {
                id: safe("s"),
                file_id: None,
                status: FtStatus::Ok,
                size: None,
                transmission: None,
                name: Some("x".repeat(len)),
            };
            let text = serialized(&reply);
            assert_unpadded(&text);
            if len == 1 {
                assert!(text.ends_with(";n=eA"), "{text}");
            }
        }
    }

    #[test]
    fn reply_keys_are_only_those_the_kitten_knows() {
        let known = [
            "ac", "id", "fid", "st", "sz", "tt", "n", "d", "pr", "mod", "prm", "ft",
        ];
        let replies = [
            FtReply::Status {
                id: safe("s"),
                file_id: Some(safe("f")),
                status: FtStatus::Ok,
                size: Some(1),
                transmission: Some(FtTransmission::Rsync),
                name: Some("n".to_owned()),
            },
            FtReply::ListingEntry {
                id: safe("s"),
                file_id: safe("f"),
                entry_id: safe("0"),
                parent: Some(safe("p")),
                name: "/n".to_owned(),
                size: 1,
                mtime: 1,
                permissions: 1,
                file_type: FtFileType::Directory,
                link_target: Some(safe("t")),
            },
            FtReply::ListingDone {
                id: safe("s"),
                home: "/".to_owned(),
            },
            FtReply::Data {
                id: safe("s"),
                file_id: safe("f"),
                chunk: vec![1],
                end: FtDataEnd::More,
            },
        ];
        for reply in &replies {
            let text = serialized(reply);
            let body = text.strip_prefix("5113;").expect("introducer");
            for item in body.split(';') {
                let (key, _) = item.split_once('=').expect("key=value");
                assert!(known.contains(&key), "{key} in {text}");
            }
        }
    }

    #[test]
    fn reply_class_matches_the_quiet_rules() {
        let status = |status| FtReply::Status {
            id: safe("s"),
            file_id: None,
            status,
            size: None,
            transmission: None,
            name: None,
        };
        for acknowledgement in [
            FtStatus::Ok,
            FtStatus::Started,
            FtStatus::Progress,
            FtStatus::Canceled,
        ] {
            assert_eq!(
                status(acknowledgement).class(),
                FtReplyClass::Acknowledgement
            );
        }
        assert_eq!(
            status(FtStatus::Error(FtError::NoFiles)).class(),
            FtReplyClass::Error
        );
        assert_eq!(
            FtReply::ListingDone {
                id: safe("s"),
                home: "/".to_owned()
            }
            .class(),
            FtReplyClass::Data
        );
        assert_eq!(
            FtReply::Data {
                id: safe("s"),
                file_id: safe("f"),
                chunk: Vec::new(),
                end: FtDataEnd::Last
            }
            .class(),
            FtReplyClass::Data
        );
        assert_eq!(
            FtReply::ListingEntry {
                id: safe("s"),
                file_id: safe("f"),
                entry_id: safe("0"),
                parent: None,
                name: "/".to_owned(),
                size: 0,
                mtime: 0,
                permissions: 0,
                file_type: FtFileType::Directory,
                link_target: None
            }
            .class(),
            FtReplyClass::Data
        );
    }

    #[test]
    fn new_command_has_every_default() {
        let command = FtCommand::new(FtAction::Cancel);
        assert_eq!(command.action, FtAction::Cancel);
        assert!(command.id.is_none() && command.file_id.is_none() && command.parent.is_none());
        assert_eq!(command.compression, FtCompression::None);
        assert_eq!(command.file_type, FtFileType::Regular);
        assert_eq!(command.transmission, FtTransmission::Simple);
        assert_eq!(command.quiet, FtQuiet::Verbose);
        assert!(command.bypass.is_none());
        assert_eq!(
            (command.mtime, command.permissions, command.size),
            (None, None, None)
        );
        assert_eq!(command.name, FtName::Absent);
        assert!(command.status.is_none());
        assert_eq!(command.data, FtData::Absent);
    }
}
