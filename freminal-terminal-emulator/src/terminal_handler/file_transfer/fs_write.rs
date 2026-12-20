// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Where a received file may go, and how it is written without harm.
//!
//! A receive session names destinations as strings a remote program chose, so
//! nothing here trusts one. [`resolve_destination`] maps a name to a path and
//! confines it to the user's home directory (kitty confines nothing; freminal
//! does, because the program on the other end may be on another machine).
//! [`prepare_parent`] and [`ensure_directory`] create missing directories one
//! component at a time and re-check, through the canonical path, that every
//! directory they touch is still inside home, so a symlinked directory cannot
//! lead a write elsewhere. A file is staged in a temporary file beside its
//! destination ([`StagedFile`]) and moved into place with a single rename
//! ([`StagedPath::commit`]); the rename replaces the directory entry itself,
//! so it never writes through a symlink and never changes the content another
//! hard link sees. Dropping a staged file without committing deletes it.
//!
//! Links and metadata follow the same rule. A hard link or symlink is created
//! under a temporary name beside its destination and renamed over it
//! ([`replace_with_hard_link`], [`replace_with_symlink`]), so an existing
//! entry is replaced and never written through. A file's permissions and
//! modification time are set on its open temporary file before the rename,
//! and a directory's on a handle opened without following symlinks and
//! re-checked against home ([`apply_directory_metadata`]); nothing is changed
//! by path where a handle can be used.
//!
//! Every error is an [`FtError`], whose wire text carries no path and no
//! operating-system message. The operating-system error kind goes to the debug
//! log; the path and the message never do.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use conv2::ValueFrom;
use freminal_common::buffer_states::file_transfer::FtError;
use tempfile::{NamedTempFile, TempPath};

use super::super::host_fs::is_refused_kitty_path;
#[cfg(unix)]
use super::super::host_fs::{FileIdentity, open_single_link_file};
#[cfg(unix)]
use super::rsync::default_block_size;

/// The name prefix of a staged file, so a stray one is recognisable.
const STAGED_PREFIX: &str = ".freminal-ft-";

/// The directory every destination must stay inside.
#[derive(Debug, Clone)]
pub struct DestinationRoot {
    /// The home directory as the environment gave it. Names are resolved and
    /// confined against this lexically.
    home: PathBuf,
    /// `home` with every symlink resolved. A directory is confined by its own
    /// canonical form against this.
    canonical_home: PathBuf,
}

impl DestinationRoot {
    /// The current user's home directory, or `None` when it is unknown or
    /// cannot be resolved: every destination is then refused.
    pub fn from_env() -> Option<Self> {
        Self::new(&std::env::home_dir()?)
    }

    /// A root at `home`, which must be an absolute path to an existing
    /// directory.
    pub fn new(home: &Path) -> Option<Self> {
        if !home.is_absolute() {
            return None;
        }
        let canonical_home = std::fs::canonicalize(home).ok()?;
        Some(Self {
            home: home.to_path_buf(),
            canonical_home,
        })
    }
}

/// Log an operating-system failure by its kind alone and report a failed write.
fn write_failed(step: &'static str, error: &std::io::Error) -> FtError {
    tracing::debug!("OSC 5113 destination: {step} failed: {:?}", error.kind());
    FtError::WriteFailed
}

/// Whether `ch` separates path components in a name from the client.
const fn is_separator(ch: char) -> bool {
    ch == '/' || (cfg!(windows) && ch == '\\')
}

/// Split a name of the form `/C:/rest` into the drive root (`C:\`) and what
/// follows it. `None` for any other name.
#[cfg(any(windows, test))]
fn windows_drive_split(name: &str) -> Option<(String, &str)> {
    match name.as_bytes() {
        [b'/', letter, b':', tail @ ..]
            if letter.is_ascii_alphabetic() && matches!(tail, [] | [b'/', ..]) =>
        {
            Some((
                format!("{}:\\", char::from(*letter)),
                name.get(4..).unwrap_or(""),
            ))
        }
        _ => None,
    }
}

/// Whether a name that does not start with `/` is one Windows would not read
/// as a plain path relative to home: a drive path, a UNC or device path, a
/// drive-relative path, or one rooted at the current drive.
#[cfg(any(windows, test))]
fn windows_native_name_refused(name: &str) -> bool {
    use freminal_common::windows_path::{WindowsPathKind, classify_windows_path};

    classify_windows_path(name) != WindowsPathKind::Relative || name.starts_with('\\')
}

/// Whether `part` names a Windows DOS device, which opens the device wherever
/// it appears in a path (`CON`, `NUL.txt`, `com1`).
#[cfg(any(windows, test))]
fn is_windows_reserved_name(part: &str) -> bool {
    const DEVICES: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    let stem = part.split('.').next().unwrap_or("").trim_end();
    DEVICES
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
}

/// Whether one component of a name is acceptable on this platform.
#[cfg(windows)]
fn component_allowed(part: &str) -> bool {
    // A colon names an alternate data stream.
    !part.contains(':') && !is_windows_reserved_name(part)
}

/// Whether one component of a name is acceptable on this platform.
#[cfg(not(windows))]
const fn component_allowed(_part: &str) -> bool {
    true
}

/// The base an absolute name starts from, and the rest of it; `None` for a
/// name relative to home.
#[cfg(not(windows))]
fn split_absolute(name: &str) -> Option<(PathBuf, &str)> {
    name.strip_prefix('/')
        .map(|rest| (PathBuf::from("/"), rest))
}

/// The base an absolute name starts from, and the rest of it; `None` for a
/// name relative to home. Only a `/C:/` drive path is absolute here.
#[cfg(windows)]
fn split_absolute(name: &str) -> Option<(PathBuf, &str)> {
    windows_drive_split(name).map(|(root, rest)| (PathBuf::from(root), rest))
}

/// Whether the platform's path syntax makes `name` unsafe to map at all.
///
/// On Windows a drive path must classify as a plain local drive path, and every
/// other absolute or native form is refused: UNC and device paths would make
/// Windows contact a remote host. Nowhere else has such a form.
#[cfg(windows)]
fn platform_refuses(name: &str) -> bool {
    use freminal_common::windows_path::classify_windows_path;

    match windows_drive_split(name) {
        Some((root, _)) => !classify_windows_path(&root).is_local_absolute(),
        None => name.starts_with('/') || windows_native_name_refused(name),
    }
}

/// Whether the platform's path syntax makes `name` unsafe to map at all.
#[cfg(not(windows))]
const fn platform_refuses(_name: &str) -> bool {
    false
}

/// Map `name` to a path and normalise it lexically: `.` and empty components
/// are dropped, and `..` removes the component before it. A `..` with nothing
/// before it would climb out of the base and is refused.
///
/// `~` and `~/rest` and any other relative name are relative to `home`; an
/// absolute name is its own base. Nothing is checked against the filesystem
/// and no confinement is applied.
fn lexical_target(name: &str, home: &Path) -> Result<PathBuf, FtError> {
    if name.is_empty() || name.contains('\0') {
        return Err(FtError::InvalidName);
    }
    if platform_refuses(name) {
        return Err(FtError::PathRefused);
    }
    let (base, rest) = if name == "~" {
        (home.to_path_buf(), "")
    } else if let Some(rest) = name.strip_prefix("~/") {
        (home.to_path_buf(), rest)
    } else if let Some(absolute) = split_absolute(name) {
        absolute
    } else {
        (home.to_path_buf(), name)
    };

    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split(is_separator) {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(FtError::PathRefused);
                }
            }
            other => {
                if !component_allowed(other) {
                    return Err(FtError::PathRefused);
                }
                parts.push(other);
            }
        }
    }
    let mut path = base;
    path.extend(parts);
    Ok(path)
}

/// Whether `path` is strictly inside `home`: home itself is not a destination.
fn strictly_inside(path: &Path, home: &Path) -> bool {
    path.starts_with(home) && path != home
}

/// The path a received file named `name` is written to.
///
/// The result is confined to the root's home directory by its normalised
/// components, so a `..` escape, an absolute path elsewhere, and home itself
/// are refused as [`FtError::PathRefused`]. Whether a directory on the way is
/// a symlink is decided later, when the directories are made
/// ([`prepare_parent`]).
pub fn resolve_destination(name: &str, root: &DestinationRoot) -> Result<PathBuf, FtError> {
    let path = lexical_target(name, &root.home)?;
    if !strictly_inside(&path, &root.home) || is_refused_kitty_path(&path) {
        return Err(FtError::PathRefused);
    }
    Ok(path)
}

/// The canonical form of `path`, which must be home or inside it.
fn confined_canonical(path: &Path, root: &DestinationRoot) -> Result<PathBuf, FtError> {
    let canonical = std::fs::canonicalize(path).map_err(|e| write_failed("canonicalise", &e))?;
    if !canonical.starts_with(&root.canonical_home) || is_refused_kitty_path(&canonical) {
        tracing::debug!("OSC 5113 destination: directory resolves outside the allowed root");
        return Err(FtError::PathRefused);
    }
    Ok(canonical)
}

/// Make sure `dir` is a directory inside home, creating it when it is absent,
/// and return its canonical path.
///
/// An existing symlink to a directory is allowed, but only because the
/// canonical path is checked before anything is created below it.
fn descend_one(dir: &Path, root: &DestinationRoot) -> Result<PathBuf, FtError> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(meta) if meta.file_type().is_symlink() => {
            let target = std::fs::metadata(dir).map_err(|e| write_failed("stat", &e))?;
            if !target.is_dir() {
                return Err(FtError::WriteFailed);
            }
        }
        Ok(_) => return Err(FtError::WriteFailed),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match std::fs::create_dir(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // Someone else made it first; it must be a directory.
                if !std::fs::metadata(dir).is_ok_and(|meta| meta.is_dir()) {
                    return Err(FtError::WriteFailed);
                }
            }
            Err(e) => return Err(write_failed("create directory", &e)),
        },
        Err(e) => return Err(write_failed("stat", &e)),
    }
    confined_canonical(dir, root)
}

/// Check `dest` and walk its parent directories from home downward, creating
/// the missing ones. Returns the canonical parent and the final component.
fn walk_to_parent(
    dest: &Path,
    root: &DestinationRoot,
    session_symlinks: &[PathBuf],
) -> Result<(PathBuf, OsString), FtError> {
    // A symlink this session made, or anything below one, is not a place to
    // write: the session's own link would redirect the write.
    if session_symlinks.iter().any(|link| dest.starts_with(link)) {
        return Err(FtError::PathRefused);
    }
    if !strictly_inside(dest, &root.home) || is_refused_kitty_path(dest) {
        return Err(FtError::PathRefused);
    }
    let (Some(parent), Some(name)) = (dest.parent(), dest.file_name()) else {
        return Err(FtError::InvalidName);
    };
    let relative = parent
        .strip_prefix(&root.home)
        .map_err(|_| FtError::PathRefused)?;

    let mut current = root.home.clone();
    let mut canonical = root.canonical_home.clone();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(FtError::PathRefused);
        };
        current.push(part);
        canonical = descend_one(&current, root)?;
    }
    Ok((canonical, name.to_os_string()))
}

/// The directory a file is about to be written into, ready for it.
#[derive(Debug)]
pub struct PreparedParent {
    /// The canonical parent directory, inside home.
    dir: PathBuf,
    /// The destination's file name.
    file_name: OsString,
}

impl PreparedParent {
    /// The path the file will be at once committed.
    pub fn target(&self) -> PathBuf {
        self.dir.join(&self.file_name)
    }
}

/// Create the directories above `dest` that are missing and confirm each is
/// inside home.
///
/// Directories are created one at a time (never `create_dir_all`), and each
/// existing directory is resolved and confined before anything is created
/// below it. `session_symlinks` holds the symlinks this session has created;
/// a destination that is one of them, or below one, is refused.
///
/// The final component may be anything but a directory (`IsDirectory`): an
/// existing file, symlink or multiply-linked file is simply replaced by the
/// commit's rename.
pub fn prepare_parent(
    dest: &Path,
    root: &DestinationRoot,
    session_symlinks: &[PathBuf],
) -> Result<PreparedParent, FtError> {
    let (dir, file_name) = walk_to_parent(dest, root, session_symlinks)?;
    match std::fs::symlink_metadata(dir.join(&file_name)) {
        Ok(meta) if meta.is_dir() => return Err(FtError::IsDirectory),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(write_failed("stat destination", &e)),
    }
    Ok(PreparedParent { dir, file_name })
}

/// Create `dest` itself as a directory, with the same checks as
/// [`prepare_parent`], and return its canonical path. A directory that already
/// exists is fine; anything else at `dest` is not.
pub fn ensure_directory(
    dest: &Path,
    root: &DestinationRoot,
    session_symlinks: &[PathBuf],
) -> Result<PathBuf, FtError> {
    let (dir, name) = walk_to_parent(dest, root, session_symlinks)?;
    descend_one(&dir.join(name), root)
}

/// Log a metadata or link step that failed and was not fatal, by the error's
/// kind alone.
fn ignored(step: &'static str, error: &std::io::Error) {
    tracing::debug!("OSC 5113 destination: {step} failed: {:?}", error.kind());
}

/// The permissions and modification time a `file` command asked for. Each is
/// `None` when the client left it unspecified, and an unspecified value is
/// never applied.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EntryMetadata {
    /// Nanoseconds since the epoch.
    pub mtime: Option<i64>,
    /// The mode the client sent. Only [`APPLIED_MODE_BITS`] of it are set.
    pub permissions: Option<i64>,
}

/// The time `nanos` nanoseconds after the epoch (before it, when negative), or
/// `None` when the platform's time type cannot hold it.
fn system_time_from_nanos(nanos: i64) -> Option<SystemTime> {
    if nanos >= 0 {
        UNIX_EPOCH.checked_add(Duration::from_nanos(u64::value_from(nanos).ok()?))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_nanos(nanos.unsigned_abs()))
    }
}

/// The mode bits a transfer may set: read, write and execute for owner, group
/// and others, plus sticky. Setuid and setgid are never set, whatever the
/// client sends or the replaced file had: a file from a remote host made
/// setuid to the local user would let anyone who can reach it run it as that
/// user.
const APPLIED_MODE_BITS: u32 = 0o1777;

/// The bits of `raw` a transfer applies (see [`APPLIED_MODE_BITS`]), or `None`
/// when it is negative or does not fit a mode.
fn permission_bits(raw: i64) -> Option<u32> {
    u32::value_from(raw)
        .ok()
        .map(|bits| bits & APPLIED_MODE_BITS)
}

/// Set `bits` as the mode of the open `file`.
#[cfg(unix)]
fn set_handle_permissions(file: &std::fs::File, bits: u32) {
    use std::os::unix::fs::PermissionsExt;

    if let Err(error) = file.set_permissions(std::fs::Permissions::from_mode(bits)) {
        ignored("set permissions", &error);
    }
}

/// Only the read-only attribute exists here, and it is set after the rename.
#[cfg(not(unix))]
const fn set_handle_permissions(_file: &std::fs::File, _bits: u32) {}

/// Give the open temporary `file` the mode of the regular file at `target`
/// that its rename is about to replace, so replacing a file does not change
/// who can read it. Nothing is done when there is no such file.
#[cfg(unix)]
fn inherit_replaced_permissions(file: &std::fs::File, target: &Path) {
    use std::os::unix::fs::PermissionsExt;

    if let Ok(meta) = std::fs::symlink_metadata(target)
        && meta.is_file()
    {
        set_handle_permissions(file, meta.permissions().mode() & APPLIED_MODE_BITS);
    }
}

/// A replaced file's mode is only carried over where modes exist.
#[cfg(not(unix))]
const fn inherit_replaced_permissions(_file: &std::fs::File, _target: &Path) {}

/// Set the read-only attribute of the committed file at `path` from the
/// permission `bits`: read-only when no write bit is set.
#[cfg(windows)]
fn apply_read_only(path: &Path, bits: u32) {
    let result = std::fs::metadata(path).and_then(|meta| {
        let mut permissions = meta.permissions();
        permissions.set_readonly(bits & 0o222 == 0);
        std::fs::set_permissions(path, permissions)
    });
    if let Err(error) = result {
        ignored("set read-only", &error);
    }
}

/// A file being written to a temporary file beside its destination.
///
/// The temporary file is created exclusively with owner-only permissions, so
/// no other process shares it and nothing is ever written to the destination
/// until [`StagedPath::commit`]. Dropping it deletes the temporary file.
#[derive(Debug)]
pub struct StagedFile {
    temp: NamedTempFile,
    target: PathBuf,
    written: u64,
    metadata: EntryMetadata,
}

impl StagedFile {
    /// Create the temporary file in the prepared directory.
    pub fn create(prepared: &PreparedParent) -> Result<Self, FtError> {
        let temp = tempfile::Builder::new()
            .prefix(STAGED_PREFIX)
            .tempfile_in(&prepared.dir)
            .map_err(|e| write_failed("create temporary file", &e))?;
        Ok(Self {
            temp,
            target: prepared.target(),
            written: 0,
            metadata: EntryMetadata::default(),
        })
    }

    /// This file with `metadata` to be applied to it when its data is
    /// complete.
    #[must_use]
    pub const fn with_metadata(mut self, metadata: EntryMetadata) -> Self {
        self.metadata = metadata;
        self
    }

    /// Append `bytes`. Returns the total written so far.
    pub fn write_all(&mut self, bytes: &[u8]) -> Result<u64, FtError> {
        let added = u64::value_from(bytes.len()).map_err(|_| FtError::WriteFailed)?;
        let total = self
            .written
            .checked_add(added)
            .ok_or(FtError::WriteFailed)?;
        self.temp
            .write_all(bytes)
            .map_err(|e| write_failed("write", &e))?;
        self.written = total;
        Ok(total)
    }

    /// This file with its writes going to `replacement` instead of the
    /// temporary file, which is still deleted on drop. Lets a test make
    /// writes fail the way a full disk does.
    #[cfg(all(test, target_os = "linux"))]
    pub fn with_file_replaced(self, replacement: std::fs::File) -> Self {
        let (_original, path) = self.temp.into_parts();
        Self {
            temp: NamedTempFile::from_parts(replacement, path),
            target: self.target,
            written: self.written,
            metadata: self.metadata,
        }
    }

    /// The bytes written so far.
    pub const fn written(&self) -> u64 {
        self.written
    }

    /// Set the permissions and modification time the client asked for, on the
    /// open handle. The rename keeps both. Failures are best effort and only
    /// logged.
    ///
    /// A mode the client gave is set as given. One it left out keeps the mode
    /// of the regular file this one replaces, and a new file stays at the
    /// temporary file's owner-only mode.
    fn apply_metadata(&self) {
        let file = self.temp.as_file();
        match self.metadata.permissions {
            Some(raw) => {
                if let Some(bits) = permission_bits(raw) {
                    set_handle_permissions(file, bits);
                }
            }
            None => inherit_replaced_permissions(file, &self.target),
        }
        if let Some(time) = self.metadata.mtime.and_then(system_time_from_nanos)
            && let Err(error) = file.set_modified(time)
        {
            ignored("set modification time", &error);
        }
    }

    /// Flush the data, apply the metadata and close the handle, keeping only
    /// the path. A transfer with many finished files does not hold a
    /// descriptor for each.
    pub fn finish_data(mut self) -> Result<StagedPath, FtError> {
        self.temp.flush().map_err(|e| write_failed("flush", &e))?;
        self.apply_metadata();
        Ok(StagedPath {
            temp: self.temp.into_temp_path(),
            target: self.target,
            #[cfg(windows)]
            permissions: self.metadata.permissions.and_then(permission_bits),
        })
    }
}

/// A fully written temporary file, waiting to be moved into place.
///
/// Dropping it deletes the temporary file, which is how a cancel, an expiry, a
/// policy change and a closed pane clean up.
#[derive(Debug)]
pub struct StagedPath {
    temp: TempPath,
    target: PathBuf,
    /// The mode the client gave. Windows has only a read-only attribute, which
    /// a rename would not carry over a replaced file, so it is set on the
    /// committed file.
    #[cfg(windows)]
    permissions: Option<u32>,
}

impl StagedPath {
    /// Move the file onto its destination with one atomic rename. On failure
    /// the temporary file is removed.
    ///
    /// Windows refuses to replace a read-only file, so replacing one fails.
    pub fn commit(self) -> Result<(), FtError> {
        self.temp
            .persist(&self.target)
            .map_err(|e| write_failed("rename", &e.error))?;
        #[cfg(windows)]
        if let Some(bits) = self.permissions {
            apply_read_only(&self.target, bits);
        }
        Ok(())
    }
}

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
#[derive(Debug, Clone)]
pub struct RsyncBasis {
    path: PathBuf,
    identity: FileIdentity,
    len: u64,
}

#[cfg(unix)]
impl RsyncBasis {
    /// The basis at `path`, or `None` when nothing there may be one: it is
    /// missing, is a symlink, is not a regular file, has more than one link,
    /// or cannot be read. The file is closed again.
    pub fn probe(path: &Path) -> Option<Self> {
        match open_single_link_file(path) {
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

/// The directory `destination` is in, where an entry that is renamed over it
/// is first created.
fn parent_of(destination: &Path) -> Result<&Path, FtError> {
    destination.parent().ok_or(FtError::WriteFailed)
}

/// Make `destination` a hard link to the existing file `existing`, replacing
/// whatever is there.
///
/// The link is created under a temporary name in the destination's directory
/// and renamed over it, so an existing file or symlink at the destination is
/// replaced and nothing is written through it.
pub fn replace_with_hard_link(existing: &Path, destination: &Path) -> Result<(), FtError> {
    let dir = parent_of(destination)?;
    let link = tempfile::Builder::new()
        .prefix(STAGED_PREFIX)
        .make_in(dir, |temp| std::fs::hard_link(existing, temp))
        .map_err(|e| write_failed("create hard link", &e))?;
    link.persist(destination)
        .map_err(|e| write_failed("rename", &e.error))
}

/// Make `destination` a symbolic link to `target`, replacing whatever is
/// there, by the same temporary-name-then-rename as
/// [`replace_with_hard_link`].
pub fn replace_with_symlink(target: &Path, destination: &Path) -> Result<(), FtError> {
    let dir = parent_of(destination)?;
    let link = tempfile::Builder::new()
        .prefix(STAGED_PREFIX)
        .make_in(dir, |temp| make_symlink(target, temp))
        .map_err(|e| write_failed("create symlink", &e))?;
    link.persist(destination)
        .map_err(|e| write_failed("rename", &e.error))
}

#[cfg(unix)]
fn make_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Windows has a symlink type for files and one for directories, so the
/// target is looked at, relative to the link's directory, to choose.
#[cfg(windows)]
fn make_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    let resolved = link
        .parent()
        .map_or_else(|| target.to_path_buf(), |dir| dir.join(target));
    if resolved.is_dir() {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    }
}

/// The path a relative symlink in directory `link_dir` must hold to reach
/// `target`: one `..` for each directory of `link_dir` below the two paths'
/// common ancestor, then what is left of `target`. Both must be absolute and
/// on the same root; otherwise there is no relative path.
pub fn relative_link_target(link_dir: &Path, target: &Path) -> Option<PathBuf> {
    if !link_dir.has_root() || !target.has_root() {
        return None;
    }
    let from: Vec<Component> = link_dir.components().collect();
    let to: Vec<Component> = target.components().collect();
    let common = from
        .iter()
        .zip(to.iter())
        .take_while(|(left, right)| left == right)
        .count();
    if common == 0 {
        return None;
    }
    let mut relative = PathBuf::new();
    for _ in from.iter().skip(common) {
        relative.push("..");
    }
    for part in to.iter().skip(common) {
        relative.push(part.as_os_str());
    }
    if relative.as_os_str().is_empty() {
        relative.push(".");
    }
    Some(relative)
}

/// A `path:` link target as the platform's path, or `None` when it cannot be
/// represented here: it is empty or holds a NUL.
#[cfg(not(windows))]
pub fn translate_link_path(target: &str) -> Option<PathBuf> {
    if target.is_empty() || target.contains('\0') {
        None
    } else {
        Some(PathBuf::from(target))
    }
}

/// A `path:` link target as the platform's path, or `None` when it cannot be
/// represented here.
#[cfg(windows)]
pub fn translate_link_path(target: &str) -> Option<PathBuf> {
    windows_link_target(target).map(PathBuf::from)
}

/// The Windows form of a `path:` link target. `/C:/rest` becomes `C:\rest`
/// and a relative target has its `/` turned into `\`. Every other absolute or
/// native form (UNC and device paths, a drive-relative path, a path rooted at
/// the current drive) is refused, as the destination rules refuse them: an
/// `\\server\share` target would make Windows contact the host.
#[cfg(any(windows, test))]
fn windows_link_target(target: &str) -> Option<String> {
    use freminal_common::windows_path::classify_windows_path;

    if target.is_empty() || target.contains('\0') {
        return None;
    }
    if let Some((root, rest)) = windows_drive_split(target) {
        if !classify_windows_path(&root).is_local_absolute() {
            return None;
        }
        return Some(format!("{root}{}", rest.replace('/', "\\")));
    }
    if target.starts_with('/') || windows_native_name_refused(target) {
        return None;
    }
    Some(target.replace('/', "\\"))
}

/// Set the permissions and modification time of the directory at `path`.
///
/// The path is checked against home again and opened without following a
/// symlink and only if it is a directory, and the changes are made on that
/// handle, so a directory replaced by a link since it was made is not touched
/// and nothing outside home is. Errors are only logged; a directory with
/// neither value given is not opened.
#[cfg(unix)]
pub fn apply_directory_metadata(path: &Path, root: &DestinationRoot, metadata: EntryMetadata) {
    use std::os::unix::fs::OpenOptionsExt;

    if metadata == EntryMetadata::default() {
        return;
    }
    let Ok(canonical) = confined_canonical(path, root) else {
        return;
    };
    let flags = nix::fcntl::OFlag::O_NOFOLLOW.bits() | nix::fcntl::OFlag::O_DIRECTORY.bits();
    let directory = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(&canonical)
    {
        Ok(directory) => directory,
        Err(error) => {
            ignored("open directory", &error);
            return;
        }
    };
    if let Some(bits) = metadata.permissions.and_then(permission_bits) {
        set_handle_permissions(&directory, bits);
    }
    if let Some(time) = metadata.mtime.and_then(system_time_from_nanos)
        && let Err(error) = directory.set_modified(time)
    {
        ignored("set modification time", &error);
    }
}

/// Directory metadata is not applied on this platform.
#[cfg(not(unix))]
pub const fn apply_directory_metadata(
    _path: &Path,
    _root: &DestinationRoot,
    _metadata: EntryMetadata,
) {
}

/// Set the modification time (and access time) of the symlink at `path`
/// itself, not of what it points to. A symlink's permissions are never
/// changed.
#[cfg(unix)]
pub fn apply_symlink_mtime(path: &Path, nanos: i64) {
    use nix::{
        fcntl::AT_FDCWD,
        sys::{
            stat::{UtimensatFlags, utimensat},
            time::{TimeSpec, TimeValLike},
        },
    };

    let stamp = TimeSpec::nanoseconds(nanos);
    if let Err(errno) = utimensat(
        AT_FDCWD,
        path,
        &stamp,
        &stamp,
        UtimensatFlags::NoFollowSymlink,
    ) {
        ignored(
            "set symlink modification time",
            &std::io::Error::from(errno),
        );
    }
}

/// A symlink's modification time is not set on this platform.
#[cfg(not(unix))]
pub const fn apply_symlink_mtime(_path: &Path, _nanos: i64) {}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use freminal_common::buffer_states::file_transfer::FtError;

    use super::{
        DestinationRoot, EntryMetadata, STAGED_PREFIX, StagedFile, ensure_directory,
        is_windows_reserved_name, lexical_target, permission_bits, prepare_parent,
        relative_link_target, resolve_destination, system_time_from_nanos, windows_drive_split,
        windows_link_target, windows_native_name_refused,
    };
    #[cfg(unix)]
    use super::{replace_with_hard_link, replace_with_symlink};

    fn fresh_root() -> (tempfile::TempDir, DestinationRoot) {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let root = DestinationRoot::new(dir.path()).expect("root");
        (dir, root)
    }

    fn dest_of(root: &DestinationRoot, relative: &str) -> PathBuf {
        root.home.join(relative)
    }

    fn stage(root: &DestinationRoot, relative: &str, content: &[u8]) -> super::StagedFile {
        let prepared = prepare_parent(&dest_of(root, relative), root, &[]).expect("prepare");
        let mut staged = StagedFile::create(&prepared).expect("stage");
        staged.write_all(content).expect("write");
        staged
    }

    // ---- name mapping ----

    #[test]
    fn tilde_slash_maps_into_home() {
        let (_dir, root) = fresh_root();
        assert_eq!(
            resolve_destination("~/a/b", &root),
            Ok(root.home.join("a").join("b"))
        );
    }

    #[test]
    fn tilde_alone_maps_to_home_before_confinement() {
        let home = Path::new("/h");
        assert_eq!(lexical_target("~", home), Ok(home.to_path_buf()));
    }

    #[test]
    fn relative_name_is_relative_to_home() {
        let (_dir, root) = fresh_root();
        assert_eq!(
            resolve_destination("a/b", &root),
            Ok(root.home.join("a").join("b"))
        );
    }

    #[test]
    fn dot_and_dotdot_and_empty_components_are_normalised() {
        let (_dir, root) = fresh_root();
        assert_eq!(
            resolve_destination("./x/../y", &root),
            Ok(root.home.join("y"))
        );
        assert_eq!(
            resolve_destination("~/a//b/./c", &root),
            Ok(root.home.join("a").join("b").join("c"))
        );
    }

    #[test]
    #[cfg(unix)]
    fn absolute_name_inside_home_is_accepted() {
        let (_dir, root) = fresh_root();
        let inside = root.home.join("in").join("side");
        let name = inside.to_str().expect("utf-8");
        assert_eq!(resolve_destination(name, &root), Ok(inside.clone()));
    }

    #[test]
    fn empty_and_nul_names_are_invalid() {
        let (_dir, root) = fresh_root();
        assert_eq!(resolve_destination("", &root), Err(FtError::InvalidName));
        assert_eq!(
            resolve_destination("a\0b", &root),
            Err(FtError::InvalidName)
        );
    }

    // ---- confinement ----

    #[test]
    fn dotdot_escapes_are_refused() {
        let (_dir, root) = fresh_root();
        for name in ["~/../x", "~/a/../../x", "../x", ".."] {
            assert_eq!(
                resolve_destination(name, &root),
                Err(FtError::PathRefused),
                "{name}"
            );
        }
    }

    #[test]
    fn home_itself_is_not_a_destination() {
        let (_dir, root) = fresh_root();
        for name in ["~", "~/", "~/.", "~/a/..", "."] {
            assert_eq!(
                resolve_destination(name, &root),
                Err(FtError::PathRefused),
                "{name}"
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn absolute_names_outside_home_are_refused() {
        let (_dir, root) = fresh_root();
        for name in ["/etc/passwd", "/", "/tmp/x", "/proc/self/mem", "/dev/zero"] {
            assert_eq!(
                resolve_destination(name, &root),
                Err(FtError::PathRefused),
                "{name}"
            );
        }
    }

    #[test]
    fn the_environment_root_is_the_canonical_home_directory() {
        let expected = std::env::home_dir()
            .filter(|home| home.is_absolute())
            .and_then(|home| std::fs::canonicalize(home).ok());
        assert_eq!(
            DestinationRoot::from_env().map(|root| root.canonical_home),
            expected
        );
    }

    #[test]
    fn a_root_that_is_not_an_existing_absolute_directory_is_none() {
        assert!(DestinationRoot::new(Path::new("relative/home")).is_none());
        let (dir, _root) = fresh_root();
        assert!(DestinationRoot::new(&dir.path().join("absent")).is_none());
    }

    // ---- Windows name rules, checked on every platform ----

    #[test]
    fn drive_path_name_splits_into_root_and_rest() {
        assert_eq!(
            windows_drive_split("/C:/Users/x"),
            Some((String::from("C:\\"), "Users/x"))
        );
        assert_eq!(
            windows_drive_split("/c:/"),
            Some((String::from("c:\\"), ""))
        );
        assert_eq!(windows_drive_split("/Z:"), Some((String::from("Z:\\"), "")));
    }

    #[test]
    fn only_a_slash_drive_slash_name_is_a_drive_path() {
        for name in [
            "C:/x", "/C:x", "/1:/x", "//C:/x", "/CC:/x", "/", "", "~/C:/x",
        ] {
            assert_eq!(windows_drive_split(name), None, "{name}");
        }
    }

    #[test]
    fn windows_native_forms_are_refused() {
        for name in [
            r"\\server\share\x",
            r"\\?\C:\x",
            r"\\.\pipe\x",
            r"C:\x",
            "C:x",
            r"\x",
        ] {
            assert!(windows_native_name_refused(name), "{name}");
        }
        for name in ["a/b", "x", "dir\\x", "./x"] {
            assert!(!windows_native_name_refused(name), "{name}");
        }
    }

    #[test]
    fn windows_device_names_are_recognised_with_any_extension_and_case() {
        for name in ["CON", "nul", "Com1", "lpt9.txt", "aux.tar.gz", "PRN "] {
            assert!(is_windows_reserved_name(name), "{name}");
        }
        for name in ["console", "COM0", "COM10", "a.con", "", "lpt"] {
            assert!(!is_windows_reserved_name(name), "{name}");
        }
    }

    #[test]
    #[cfg(windows)]
    fn drive_name_maps_into_home_on_windows() {
        let (_dir, root) = fresh_root();
        let home = root.home.to_str().expect("utf-8").replace('\\', "/");
        let name = format!("/{home}/x/y");
        assert_eq!(
            resolve_destination(&name, &root),
            Ok(root.home.join("x").join("y"))
        );
    }

    #[test]
    #[cfg(windows)]
    fn unc_device_and_driveless_names_are_refused_on_windows() {
        let (_dir, root) = fresh_root();
        for name in [
            "//server/share/x",
            r"\\server\share\x",
            r"\\?\C:\x",
            r"\\.\pipe\x",
            r"C:\x",
            "/x",
            "~/CON",
            "~/a:b",
        ] {
            assert_eq!(
                resolve_destination(name, &root),
                Err(FtError::PathRefused),
                "{name}"
            );
        }
    }

    // ---- directories ----

    #[test]
    fn missing_parents_are_created_and_the_result_is_canonical() {
        let (_dir, root) = fresh_root();
        let prepared = prepare_parent(&dest_of(&root, "a/b/c.txt"), &root, &[]).expect("prepare");
        let expected = root.canonical_home.join("a").join("b");
        assert_eq!(prepared.dir, expected);
        assert!(expected.is_dir());
        assert_eq!(prepared.file_name, "c.txt");
        assert_eq!(prepared.target(), expected.join("c.txt"));
    }

    #[test]
    fn a_destination_outside_home_is_refused() {
        let (_dir, root) = fresh_root();
        let (_other, other_root) = fresh_root();
        let outside = other_root.home.join("x");
        assert_eq!(
            prepare_parent(&outside, &root, &[]).unwrap_err(),
            FtError::PathRefused
        );
        assert_eq!(
            prepare_parent(&root.home, &root, &[]).unwrap_err(),
            FtError::PathRefused
        );
    }

    #[test]
    fn a_file_where_a_directory_is_needed_fails_the_write() {
        let (_dir, root) = fresh_root();
        std::fs::write(root.home.join("file"), b"x").expect("write");
        assert_eq!(
            prepare_parent(&dest_of(&root, "file/x"), &root, &[]).unwrap_err(),
            FtError::WriteFailed
        );
    }

    #[test]
    fn an_existing_directory_at_the_destination_is_refused() {
        let (_dir, root) = fresh_root();
        std::fs::create_dir(root.home.join("d")).expect("mkdir");
        assert_eq!(
            prepare_parent(&dest_of(&root, "d"), &root, &[]).unwrap_err(),
            FtError::IsDirectory
        );
    }

    #[test]
    fn session_symlink_destination_and_descendants_are_refused() {
        let (_dir, root) = fresh_root();
        let link = dest_of(&root, "a/link");
        let links = [link.clone()];
        for dest in [link.clone(), link.join("f"), link.join("d").join("f")] {
            assert_eq!(
                prepare_parent(&dest, &root, &links).unwrap_err(),
                FtError::PathRefused,
                "{dest:?}"
            );
        }
        assert!(prepare_parent(&dest_of(&root, "a/other"), &root, &links).is_ok());
        assert!(prepare_parent(&dest_of(&root, "a/linkage"), &root, &links).is_ok());
    }

    #[test]
    fn ensure_directory_creates_nested_directories_and_accepts_existing() {
        let (_dir, root) = fresh_root();
        let made = ensure_directory(&dest_of(&root, "x/y/z"), &root, &[]).expect("create");
        assert_eq!(made, root.canonical_home.join("x").join("y").join("z"));
        assert!(made.is_dir());
        assert_eq!(
            ensure_directory(&dest_of(&root, "x/y/z"), &root, &[]),
            Ok(made)
        );
    }

    #[test]
    fn ensure_directory_refuses_a_file_and_session_symlinks() {
        let (_dir, root) = fresh_root();
        std::fs::write(root.home.join("file"), b"x").expect("write");
        assert_eq!(
            ensure_directory(&dest_of(&root, "file"), &root, &[]).unwrap_err(),
            FtError::WriteFailed
        );
        let link = dest_of(&root, "link");
        assert_eq!(
            ensure_directory(&link, &root, std::slice::from_ref(&link)).unwrap_err(),
            FtError::PathRefused
        );
        assert_eq!(
            ensure_directory(&root.home, &root, &[]).unwrap_err(),
            FtError::PathRefused
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_symlinked_parent_leading_outside_home_is_refused_and_creates_nothing() {
        let (_dir, root) = fresh_root();
        let (outside, _) = fresh_root();
        std::os::unix::fs::symlink(outside.path(), root.home.join("link")).expect("symlink");

        assert_eq!(
            prepare_parent(&dest_of(&root, "link/sub/f"), &root, &[]).unwrap_err(),
            FtError::PathRefused
        );
        assert_eq!(
            ensure_directory(&dest_of(&root, "link/sub"), &root, &[]).unwrap_err(),
            FtError::PathRefused
        );
        assert!(
            !outside.path().join("sub").exists(),
            "nothing may be created through a link that leaves home"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_symlinked_final_directory_leading_outside_home_is_refused() {
        let (_dir, root) = fresh_root();
        let (outside, _) = fresh_root();
        std::os::unix::fs::symlink(outside.path(), root.home.join("link")).expect("symlink");
        assert_eq!(
            ensure_directory(&dest_of(&root, "link"), &root, &[]).unwrap_err(),
            FtError::PathRefused
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_symlinked_parent_that_stays_inside_home_is_followed() {
        let (_dir, root) = fresh_root();
        std::fs::create_dir(root.home.join("real")).expect("mkdir");
        std::os::unix::fs::symlink(root.home.join("real"), root.home.join("alias"))
            .expect("symlink");

        let prepared = prepare_parent(&dest_of(&root, "alias/f"), &root, &[]).expect("prepare");
        assert_eq!(prepared.dir, root.canonical_home.join("real"));
    }

    #[test]
    #[cfg(unix)]
    fn a_dangling_or_file_symlink_as_a_parent_fails_the_write() {
        let (_dir, root) = fresh_root();
        std::os::unix::fs::symlink(root.home.join("absent"), root.home.join("dangling"))
            .expect("symlink");
        std::fs::write(root.home.join("file"), b"x").expect("write");
        std::os::unix::fs::symlink(root.home.join("file"), root.home.join("tofile"))
            .expect("symlink");
        for name in ["dangling/f", "tofile/f"] {
            assert_eq!(
                prepare_parent(&dest_of(&root, name), &root, &[]).unwrap_err(),
                FtError::WriteFailed,
                "{name}"
            );
        }
    }

    // ---- staging and commit ----

    #[test]
    fn the_temporary_file_sits_beside_the_destination() {
        let (_dir, root) = fresh_root();
        let staged = stage(&root, "a/out.txt", b"data");
        let temp = staged.temp.path().to_path_buf();
        assert_eq!(temp.parent(), staged.target.parent());
        let name = temp.file_name().expect("name").to_str().expect("utf-8");
        assert!(name.starts_with(STAGED_PREFIX), "{name}");
        assert!(!staged.target.exists(), "nothing is at the destination yet");
    }

    #[test]
    fn write_all_reports_the_running_total() {
        let (_dir, root) = fresh_root();
        let mut staged = stage(&root, "t.txt", b"");
        assert_eq!(staged.written(), 0);
        assert_eq!(staged.write_all(b"abc"), Ok(3));
        assert_eq!(staged.write_all(b"de"), Ok(5));
        assert_eq!(staged.written(), 5);
        assert_eq!(staged.temp.as_file().metadata().expect("metadata").len(), 5);
    }

    #[test]
    fn commit_moves_the_content_into_place() {
        let (_dir, root) = fresh_root();
        let staged = stage(&root, "a/out.txt", b"hello");
        let target = staged.target.clone();
        staged
            .finish_data()
            .expect("finish")
            .commit()
            .expect("commit");
        assert_eq!(std::fs::read(&target).expect("read"), b"hello");
        let leftovers = std::fs::read_dir(target.parent().expect("parent"))
            .expect("read_dir")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(STAGED_PREFIX)
            })
            .count();
        assert_eq!(leftovers, 0, "the temporary file is gone after the rename");
    }

    #[test]
    fn commit_replaces_an_existing_file() {
        let (_dir, root) = fresh_root();
        std::fs::write(root.home.join("f"), b"old").expect("write");
        let staged = stage(&root, "f", b"new");
        staged
            .finish_data()
            .expect("finish")
            .commit()
            .expect("commit");
        assert_eq!(std::fs::read(root.home.join("f")).expect("read"), b"new");
    }

    #[test]
    fn dropping_a_staged_file_removes_the_temporary_file() {
        let (_dir, root) = fresh_root();
        let staged = stage(&root, "f", b"x");
        let temp = staged.temp.path().to_path_buf();
        let target = staged.target.clone();
        assert!(temp.exists());
        drop(staged);
        assert!(!temp.exists());
        assert!(!target.exists());
    }

    #[test]
    fn dropping_a_finished_path_removes_the_temporary_file() {
        let (_dir, root) = fresh_root();
        let finished = stage(&root, "f", b"x").finish_data().expect("finish");
        let temp = finished.temp.to_path_buf();
        assert!(temp.exists());
        drop(finished);
        assert!(!temp.exists());
        assert!(!root.home.join("f").exists());
    }

    #[test]
    #[cfg(unix)]
    fn the_temporary_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let (_dir, root) = fresh_root();
        let staged = stage(&root, "f", b"x");
        let mode = staged
            .temp
            .as_file()
            .metadata()
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    #[cfg(unix)]
    fn commit_is_a_rename_of_the_staged_inode() {
        use std::os::unix::fs::MetadataExt;

        let (_dir, root) = fresh_root();
        let staged = stage(&root, "f", b"x");
        let staged_inode = staged.temp.as_file().metadata().expect("metadata").ino();
        let target = staged.target.clone();
        staged
            .finish_data()
            .expect("finish")
            .commit()
            .expect("commit");
        assert_eq!(
            std::fs::symlink_metadata(&target).expect("metadata").ino(),
            staged_inode
        );
    }

    #[test]
    #[cfg(unix)]
    fn commit_replaces_a_symlink_and_leaves_its_target_alone() {
        let (_dir, root) = fresh_root();
        let real = root.home.join("real");
        std::fs::write(&real, b"untouched").expect("write");
        let link = root.home.join("link");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");

        let staged = stage(&root, "link", b"new");
        staged
            .finish_data()
            .expect("finish")
            .commit()
            .expect("commit");

        assert!(
            !std::fs::symlink_metadata(&link)
                .expect("metadata")
                .file_type()
                .is_symlink(),
            "the link itself is replaced"
        );
        assert_eq!(std::fs::read(&link).expect("read"), b"new");
        assert_eq!(std::fs::read(&real).expect("read"), b"untouched");
    }

    #[test]
    #[cfg(unix)]
    fn commit_over_a_multi_link_file_does_not_change_the_other_link() {
        let (_dir, root) = fresh_root();
        let first = root.home.join("first");
        let second = root.home.join("second");
        std::fs::write(&first, b"old").expect("write");
        std::fs::hard_link(&first, &second).expect("hard link");

        let staged = stage(&root, "first", b"new");
        staged
            .finish_data()
            .expect("finish")
            .commit()
            .expect("commit");

        assert_eq!(std::fs::read(&first).expect("read"), b"new");
        assert_eq!(std::fs::read(&second).expect("read"), b"old");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn finished_files_hold_no_descriptors() {
        fn descriptors_under(dir: &Path) -> usize {
            std::fs::read_dir("/proc/self/fd")
                .expect("fd directory")
                .filter_map(Result::ok)
                .filter_map(|entry| std::fs::read_link(entry.path()).ok())
                .filter(|target| target.starts_with(dir))
                .count()
        }

        let (_dir, root) = fresh_root();
        let prepared = prepare_parent(&dest_of(&root, "many/f"), &root, &[]).expect("prepare");
        let dir = prepared.dir.clone();

        let mut open = Vec::new();
        for _ in 0..64 {
            open.push(StagedFile::create(&prepared).expect("stage"));
        }
        assert_eq!(descriptors_under(&dir), 64, "open staged files hold fds");

        let finished: Vec<_> = open
            .into_iter()
            .map(|staged| staged.finish_data().expect("finish"))
            .collect();
        assert_eq!(descriptors_under(&dir), 0, "finished files hold none");
        drop(finished);
    }

    // ---- link targets ----

    #[test]
    fn a_windows_drive_target_becomes_a_drive_path() {
        assert_eq!(
            windows_link_target("/C:/Users/x/y"),
            Some(String::from("C:\\Users\\x\\y"))
        );
        assert_eq!(windows_link_target("/d:"), Some(String::from("d:\\")));
    }

    #[test]
    fn a_relative_windows_target_has_its_slashes_turned() {
        assert_eq!(windows_link_target("a/b/c"), Some(String::from("a\\b\\c")));
        assert_eq!(
            windows_link_target("../up/x"),
            Some(String::from("..\\up\\x"))
        );
    }

    #[test]
    fn other_absolute_windows_targets_are_not_translated() {
        for target in [
            "",
            "a\0b",
            "/etc/passwd",
            "//server/share/x",
            r"\\server\share\x",
            r"\\?\C:\x",
            r"C:\x",
            "C:x",
            r"\x",
        ] {
            assert_eq!(windows_link_target(target), None, "{target:?}");
        }
    }

    #[test]
    #[cfg(not(windows))]
    fn a_unix_target_is_used_as_given_unless_empty_or_holding_a_nul() {
        use super::translate_link_path;

        for target in ["a/b", "/etc/x", "../up", "~/x", "C:/x"] {
            assert_eq!(translate_link_path(target), Some(PathBuf::from(target)));
        }
        assert_eq!(translate_link_path(""), None);
        assert_eq!(translate_link_path("a\0b"), None);
    }

    #[test]
    fn a_relative_target_climbs_to_the_common_directory() {
        let rel = |from: &str, to: &str| relative_link_target(Path::new(from), Path::new(to));
        assert_eq!(rel("/h/a", "/h/a/f"), Some(PathBuf::from("f")));
        assert_eq!(rel("/h/a", "/h/b/f"), Some(PathBuf::from("../b/f")));
        assert_eq!(rel("/h/a/b/c", "/h/x"), Some(PathBuf::from("../../../x")));
        assert_eq!(rel("/h/a", "/h/a"), Some(PathBuf::from(".")));
        assert_eq!(rel("/h/a/b", "/h/a"), Some(PathBuf::from("..")));
    }

    #[test]
    fn a_relative_target_needs_two_absolute_paths() {
        assert_eq!(
            relative_link_target(Path::new("h/a"), Path::new("/h/b")),
            None
        );
        assert_eq!(
            relative_link_target(Path::new("/h/a"), Path::new("h/b")),
            None
        );
    }

    // ---- metadata values ----

    #[test]
    fn nanoseconds_become_a_time_before_or_after_the_epoch() {
        use std::time::{Duration, UNIX_EPOCH};

        assert_eq!(system_time_from_nanos(0), Some(UNIX_EPOCH));
        assert_eq!(
            system_time_from_nanos(1_700_000_000_123_456_789),
            Some(UNIX_EPOCH + Duration::from_nanos(1_700_000_000_123_456_789))
        );
        assert_eq!(
            system_time_from_nanos(-5),
            Some(UNIX_EPOCH - Duration::from_nanos(5))
        );
    }

    #[test]
    fn permission_bits_keep_rwx_and_sticky_and_refuse_a_negative_mode() {
        assert_eq!(permission_bits(0o644), Some(0o644));
        assert_eq!(permission_bits(0o1777), Some(0o1777));
        assert_eq!(permission_bits(0o7777), Some(0o1777));
        assert_eq!(permission_bits(0o4755), Some(0o755));
        assert_eq!(permission_bits(0o2755), Some(0o755));
        assert_eq!(permission_bits(0o17_0755), Some(0o755));
        assert_eq!(permission_bits(-2), None);
        assert_eq!(permission_bits(i64::MAX), None);
    }

    // ---- metadata on staged files ----

    /// A staged file with `metadata`, finished and committed to `relative`.
    #[cfg(unix)]
    fn commit_with(root: &DestinationRoot, relative: &str, metadata: EntryMetadata) -> PathBuf {
        let staged = stage(root, relative, b"x").with_metadata(metadata);
        let target = staged.target.clone();
        staged
            .finish_data()
            .expect("finish")
            .commit()
            .expect("commit");
        target
    }

    #[cfg(unix)]
    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;

        std::fs::symlink_metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o7777
    }

    #[test]
    #[cfg(unix)]
    fn given_permissions_and_modification_time_are_applied_to_the_file() {
        let (_dir, root) = fresh_root();
        let target = commit_with(
            &root,
            "f",
            EntryMetadata {
                mtime: Some(1_700_000_000_000_000_000),
                permissions: Some(0o640),
            },
        );
        assert_eq!(mode_of(&target), 0o640);
        let modified = std::fs::metadata(&target)
            .expect("metadata")
            .modified()
            .expect("modified");
        assert_eq!(
            modified,
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)
        );
    }

    #[test]
    #[cfg(unix)]
    fn omitted_metadata_is_not_applied_to_a_new_file() {
        let (_dir, root) = fresh_root();
        let before = std::time::SystemTime::now() - std::time::Duration::from_secs(5);
        let target = commit_with(&root, "f", EntryMetadata::default());
        assert_eq!(mode_of(&target), 0o600, "the temporary file's mode stays");
        let modified = std::fs::metadata(&target)
            .expect("metadata")
            .modified()
            .expect("modified");
        assert!(modified >= before, "the time is when it was written");
    }

    #[test]
    #[cfg(unix)]
    fn omitted_permissions_keep_the_mode_of_the_file_replaced() {
        use std::os::unix::fs::PermissionsExt;

        let (_dir, root) = fresh_root();
        let old = root.home.join("f");
        std::fs::write(&old, b"old").expect("write");
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o754)).expect("chmod");

        let target = commit_with(&root, "f", EntryMetadata::default());
        assert_eq!(mode_of(&target), 0o754);
        assert_eq!(std::fs::read(&target).expect("read"), b"x");
    }

    #[test]
    #[cfg(unix)]
    fn an_omitted_mode_does_not_follow_a_symlink_at_the_destination() {
        let (_dir, root) = fresh_root();
        let real = root.home.join("real");
        std::fs::write(&real, b"r").expect("write");
        let link = root.home.join("link");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");
        let target = commit_with(&root, "link", EntryMetadata::default());
        assert_eq!(
            mode_of(&target),
            0o600,
            "the link's target is not consulted"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_negative_modification_time_is_skipped_not_an_error() {
        let (_dir, root) = fresh_root();
        let target = commit_with(
            &root,
            "f",
            EntryMetadata {
                mtime: Some(i64::MIN),
                permissions: Some(-2),
            },
        );
        assert_eq!(mode_of(&target), 0o600, "an unusable mode is not applied");
        assert!(target.is_file());
    }

    #[test]
    #[cfg(windows)]
    fn a_mode_without_write_bits_makes_the_committed_file_read_only() {
        let (_dir, root) = fresh_root();
        let staged = stage(&root, "ro.txt", b"x").with_metadata(EntryMetadata {
            mtime: None,
            permissions: Some(0o444),
        });
        let target = staged.target.clone();
        staged
            .finish_data()
            .expect("finish")
            .commit()
            .expect("commit");
        let readonly = std::fs::metadata(&target)
            .expect("metadata")
            .permissions()
            .readonly();
        assert!(readonly);

        let writable = stage(&root, "rw.txt", b"x").with_metadata(EntryMetadata {
            mtime: None,
            permissions: Some(0o644),
        });
        let writable_target = writable.target.clone();
        writable
            .finish_data()
            .expect("finish")
            .commit()
            .expect("commit");
        assert!(
            !std::fs::metadata(&writable_target)
                .expect("metadata")
                .permissions()
                .readonly()
        );
    }

    // ---- links ----

    #[cfg(unix)]
    fn leftovers(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .expect("read_dir")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(STAGED_PREFIX)
            })
            .count()
    }

    #[test]
    #[cfg(unix)]
    fn a_hard_link_shares_the_inode_and_replaces_what_was_there() {
        use std::os::unix::fs::MetadataExt;

        let (_dir, root) = fresh_root();
        let existing = root.home.join("target");
        let destination = root.home.join("link");
        std::fs::write(&existing, b"content").expect("write");
        std::fs::write(&destination, b"replaced").expect("write");

        replace_with_hard_link(&existing, &destination).expect("link");

        assert_eq!(std::fs::read(&destination).expect("read"), b"content");
        assert_eq!(
            std::fs::metadata(&destination).expect("metadata").ino(),
            std::fs::metadata(&existing).expect("metadata").ino()
        );
        assert_eq!(leftovers(&root.home), 0);
    }

    #[test]
    #[cfg(unix)]
    fn a_hard_link_over_a_symlink_replaces_the_link_not_what_it_points_to() {
        let (_dir, root) = fresh_root();
        let existing = root.home.join("target");
        let elsewhere = root.home.join("elsewhere");
        let destination = root.home.join("link");
        std::fs::write(&existing, b"content").expect("write");
        std::fs::write(&elsewhere, b"untouched").expect("write");
        std::os::unix::fs::symlink(&elsewhere, &destination).expect("symlink");

        replace_with_hard_link(&existing, &destination).expect("link");

        assert_eq!(std::fs::read(&destination).expect("read"), b"content");
        assert_eq!(std::fs::read(&elsewhere).expect("read"), b"untouched");
    }

    #[test]
    #[cfg(unix)]
    fn a_hard_link_to_a_missing_file_fails_and_leaves_nothing() {
        let (_dir, root) = fresh_root();
        let result = replace_with_hard_link(&root.home.join("absent"), &root.home.join("link"));
        assert_eq!(result, Err(FtError::WriteFailed));
        assert_eq!(leftovers(&root.home), 0);
        assert!(!root.home.join("link").exists());
    }

    #[test]
    #[cfg(unix)]
    fn a_symlink_holds_its_target_as_given_and_replaces_what_was_there() {
        let (_dir, root) = fresh_root();
        let old = root.home.join("old");
        let destination = root.home.join("link");
        std::fs::write(&old, b"untouched").expect("write");
        std::os::unix::fs::symlink(&old, &destination).expect("symlink");

        replace_with_symlink(Path::new("../some/where"), &destination).expect("symlink");

        assert_eq!(
            std::fs::read_link(&destination).expect("read_link"),
            PathBuf::from("../some/where"),
            "a dangling target is made as given"
        );
        assert_eq!(std::fs::read(&old).expect("read"), b"untouched");
        assert_eq!(leftovers(&root.home), 0);
    }

    #[test]
    #[cfg(unix)]
    fn a_symlink_cannot_replace_a_directory() {
        let (_dir, root) = fresh_root();
        std::fs::create_dir(root.home.join("dir")).expect("mkdir");
        assert_eq!(
            replace_with_symlink(Path::new("x"), &root.home.join("dir")),
            Err(FtError::WriteFailed)
        );
        assert!(root.home.join("dir").is_dir());
        assert_eq!(leftovers(&root.home), 0);
    }

    // ---- directory metadata ----

    #[test]
    #[cfg(unix)]
    fn directory_metadata_is_applied_to_the_directory() {
        use super::apply_directory_metadata;

        let (_dir, root) = fresh_root();
        let made = ensure_directory(&dest_of(&root, "d"), &root, &[]).expect("create");
        apply_directory_metadata(
            &made,
            &root,
            EntryMetadata {
                mtime: Some(1_600_000_000_000_000_000),
                permissions: Some(0o750),
            },
        );
        assert_eq!(mode_of(&made), 0o750);
        assert_eq!(
            std::fs::metadata(&made)
                .expect("metadata")
                .modified()
                .expect("modified"),
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000)
        );
    }

    #[test]
    #[cfg(unix)]
    fn omitted_directory_metadata_changes_nothing() {
        use super::apply_directory_metadata;

        let (_dir, root) = fresh_root();
        let made = ensure_directory(&dest_of(&root, "d"), &root, &[]).expect("create");
        let before = mode_of(&made);
        let modified = std::fs::metadata(&made)
            .expect("metadata")
            .modified()
            .expect("modified");
        apply_directory_metadata(&made, &root, EntryMetadata::default());
        assert_eq!(mode_of(&made), before);
        assert_eq!(
            std::fs::metadata(&made)
                .expect("metadata")
                .modified()
                .expect("modified"),
            modified
        );
    }

    #[test]
    #[cfg(unix)]
    fn directory_metadata_does_not_follow_a_symlink_out_of_home() {
        use std::os::unix::fs::PermissionsExt;

        use super::apply_directory_metadata;

        let (_dir, root) = fresh_root();
        let (outside, _) = fresh_root();
        std::fs::set_permissions(outside.path(), std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        let link = root.home.join("d");
        std::os::unix::fs::symlink(outside.path(), &link).expect("symlink");

        apply_directory_metadata(
            &link,
            &root,
            EntryMetadata {
                mtime: None,
                permissions: Some(0o700),
            },
        );

        assert_eq!(mode_of(outside.path()), 0o755);
    }
}
