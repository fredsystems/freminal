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
//! ([`stage_hard_link`] and [`land_staged_link`], [`replace_with_symlink`]), so an existing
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
use std::fmt;
use std::fs::FileTimes;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use conv2::ValueFrom;
use freminal_common::buffer_states::file_transfer::FtError;
use tempfile::{NamedTempFile, TempPath};

#[cfg(unix)]
use super::super::host_fs::FileIdentity;
use super::super::host_fs::is_refused_kitty_path;
#[cfg(windows)]
use super::fs_metadata::apply_read_only;
use super::fs_metadata::{
    EntryMetadata, ignored, inherit_replaced_permissions, permission_bits, set_handle_permissions,
    system_time_from_nanos,
};
use super::redacted::{RedactedName, RedactedPath};

/// The name prefix of a staged file, so a stray one is recognisable.
pub(super) const STAGED_PREFIX: &str = ".freminal-ft-";

/// The directory every destination must stay inside.
#[derive(Clone)]
pub struct DestinationRoot {
    /// The home directory as the environment gave it. Names are resolved and
    /// confined against this lexically.
    pub(super) home: PathBuf,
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

    /// `path`, a normalised absolute path, spelled with home as the
    /// environment gave it. A path under the canonical form of home (home
    /// itself being a symlink) names a place inside home too, and is moved
    /// onto the given spelling; any other path is returned as it was.
    ///
    /// Home is canonicalised once, when the root is made: a home that is
    /// replaced by a different link during a session is not followed, and
    /// every later step is checked against the same canonical form anyway.
    fn in_given_spelling(&self, path: PathBuf) -> PathBuf {
        if path.starts_with(&self.home) {
            return path;
        }
        path.strip_prefix(&self.canonical_home)
            .map_or_else(|_| path.clone(), |rest| self.home.join(rest))
    }
}

/// Log an operating-system failure by its kind alone and report a failed write.
pub(super) fn write_failed(step: &'static str, error: &std::io::Error) -> FtError {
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
pub(super) fn windows_drive_split(name: &str) -> Option<(String, &str)> {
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
pub(super) fn windows_native_name_refused(name: &str) -> bool {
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

/// Whether Windows would not keep `part` as written: an alternate data
/// stream (a colon), a DOS device, or a name ending in a dot or a space,
/// which Windows strips so it names a different file than the one asked for.
#[cfg(any(windows, test))]
fn windows_component_refused(part: &str) -> bool {
    part.contains(':') || is_windows_reserved_name(part) || part.ends_with(['.', ' '])
}

/// Whether one component of a name is acceptable on this platform.
#[cfg(windows)]
fn component_allowed(part: &str) -> bool {
    !windows_component_refused(part)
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
pub(super) fn lexical_target(name: &str, home: &Path) -> Result<PathBuf, FtError> {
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
/// are refused as [`FtError::PathRefused`]. An absolute name spelled with
/// home's canonical form is inside home too and is mapped to the same
/// destination as the name spelled with home as given. Whether a directory on
/// the way is a symlink is decided later, when the directories are made
/// ([`prepare_parent`]).
pub fn resolve_destination(name: &str, root: &DestinationRoot) -> Result<PathBuf, FtError> {
    let path = root.in_given_spelling(lexical_target(name, &root.home)?);
    if !strictly_inside(&path, &root.home) || is_refused_kitty_path(&path) {
        return Err(FtError::PathRefused);
    }
    Ok(path)
}

/// The canonical form of `path`, which must be home or inside it.
pub(super) fn confined_canonical(path: &Path, root: &DestinationRoot) -> Result<PathBuf, FtError> {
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
fn descend_one(dir: &Path, root: &DestinationRoot) -> Result<(PathBuf, DirectoryOrigin), FtError> {
    let mut origin = DirectoryOrigin::Existing;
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
            Ok(()) => origin = DirectoryOrigin::Created,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // Someone else made it first, so it is not this session's; it
                // must be a directory.
                if !std::fs::metadata(dir).is_ok_and(|meta| meta.is_dir()) {
                    return Err(FtError::WriteFailed);
                }
            }
            Err(e) => return Err(write_failed("create directory", &e)),
        },
        Err(e) => return Err(write_failed("stat", &e)),
    }
    Ok((confined_canonical(dir, root)?, origin))
}

/// Whether a directory was made by this session or was there already,
/// decided when `mkdir` was attempted and never by a later look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectoryOrigin {
    /// This session's `mkdir` made it.
    Created,
    /// It existed, or another process made it first.
    Existing,
}

/// What identifies a directory a session made: its device and inode, so a set
/// of them costs sixteen bytes a directory however long the directory's path
/// is, and a lookup is a hash and not a scan of paths.
///
/// A directory the session made, then deleted, can have its inode reused by a
/// new directory, which then counts as made by the session. That is the
/// session's own doing and harmless. A directory that existed before the
/// session has an inode the session never recorded, so it can never count as
/// made by it.
#[cfg(unix)]
pub(super) type DirectoryKey = FileIdentity;

/// What identifies a directory a session made. `std` has no stable volume and
/// file index on this platform, so it is a 64-bit hash of the canonical path
/// text, unchanged.
///
/// The text is not case-folded: Windows decides case equality per directory
/// and by rules `std` does not expose, so any folding of ours could equate two
/// different folders. A spelling that differs only in case therefore gets a
/// different key and is treated as an existing directory, the safe side.
///
/// The hash is keyed with a random state chosen when the process starts, so
/// the program on the other end of the terminal, which chooses the names,
/// cannot craft two distinct path texts with the same hash. A collision by
/// chance has a probability of about 2^-64 a pair, and would only let the
/// read-only attribute and modification time be applied to a directory that
/// existed before. Distinct texts that name one folder do not collide; they
/// fall on the safe side described above.
///
/// As on unix, a directory the session made and deleted can share its key with
/// a new one at the same path, which is the session's own doing.
#[cfg(not(unix))]
pub(super) type DirectoryKey = u64;

/// The hash of `canonical_text`, a canonical directory path, under `state`.
/// Two different texts hash differently except by chance, and one text hashes
/// differently under two states.
#[cfg(any(not(unix), test))]
fn path_hash(state: &std::hash::RandomState, canonical_text: &str) -> u64 {
    std::hash::BuildHasher::hash_one(state, canonical_text)
}

/// The random state every directory key of this process is hashed with.
#[cfg(not(unix))]
fn key_state() -> &'static std::hash::RandomState {
    static STATE: std::sync::OnceLock<std::hash::RandomState> = std::sync::OnceLock::new();
    STATE.get_or_init(std::hash::RandomState::new)
}

/// The key of the directory at the canonical path `canonical`, as it is now.
/// `None` when it cannot be looked at: such a directory is then not counted
/// as the session's, which leaves it with the more careful treatment of an
/// existing one. A link has no key, and nothing is followed to get one.
#[cfg(unix)]
pub(super) fn directory_key(canonical: &Path) -> Option<DirectoryKey> {
    std::fs::symlink_metadata(canonical)
        .ok()
        .filter(std::fs::Metadata::is_dir)
        .map(|metadata| FileIdentity::of(&metadata))
}

/// The key of the directory at the canonical path `canonical`. `None` as on
/// unix, and also when the path is not UTF-8 and so cannot be compared as text.
#[cfg(not(unix))]
pub(super) fn directory_key(canonical: &Path) -> Option<DirectoryKey> {
    std::fs::symlink_metadata(canonical)
        .ok()
        .filter(std::fs::Metadata::is_dir)?;
    canonical.to_str().map(|text| path_hash(key_state(), text))
}

/// The keys of the directories one call made, in the order made.
type CreatedDirectories = Vec<DirectoryKey>;

/// Check `dest` and walk its parent directories from home downward, creating
/// the missing ones. Returns the canonical parent and the final component.
fn walk_to_parent(
    dest: &Path,
    root: &DestinationRoot,
    session_symlinks: &[PathBuf],
) -> Result<(PathBuf, OsString, CreatedDirectories), FtError> {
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
    let mut created = CreatedDirectories::new();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(FtError::PathRefused);
        };
        current.push(part);
        let (path, origin) = descend_one(&current, root)?;
        if origin == DirectoryOrigin::Created {
            created.extend(directory_key(&path));
        }
        canonical = path;
    }
    Ok((canonical, name.to_os_string(), created))
}

/// The directory a file is about to be written into, ready for it.
pub struct PreparedParent {
    /// The canonical parent directory, inside home.
    dir: PathBuf,
    /// The destination's file name.
    file_name: OsString,
    /// The directories above the file that this call made.
    created: CreatedDirectories,
}

impl PreparedParent {
    /// The keys of the directories above the file that this call made.
    pub(super) fn created(&self) -> &[DirectoryKey] {
        &self.created
    }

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
    let (dir, file_name, created) = walk_to_parent(dest, root, session_symlinks)?;
    match std::fs::symlink_metadata(dir.join(&file_name)) {
        Ok(meta) if meta.is_dir() => return Err(FtError::IsDirectory),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(write_failed("stat destination", &e)),
    }
    Ok(PreparedParent {
        dir,
        file_name,
        created,
    })
}

/// A directory named by a `ft=directory` entry, and what this call made of the
/// way to it.
#[derive(PartialEq, Eq)]
pub struct MadeDirectory {
    /// Its canonical path.
    pub path: PathBuf,
    /// Whether this call made the directory itself.
    pub origin: DirectoryOrigin,
    /// The key of the directory itself, as it is now.
    pub(super) key: Option<DirectoryKey>,
    /// The keys of the directories above it that this call made.
    pub(super) created_above: Vec<DirectoryKey>,
}

/// Create `dest` itself as a directory, with the same checks as
/// [`prepare_parent`]. A directory that already exists is fine; anything else
/// at `dest` is not.
pub fn ensure_directory(
    dest: &Path,
    root: &DestinationRoot,
    session_symlinks: &[PathBuf],
) -> Result<MadeDirectory, FtError> {
    let (dir, name, created_above) = walk_to_parent(dest, root, session_symlinks)?;
    let (path, origin) = descend_one(&dir.join(name), root)?;
    Ok(MadeDirectory {
        key: directory_key(&path),
        path,
        origin,
        created_above,
    })
}

/// A file being written to a temporary file beside its destination.
///
/// The temporary file is created exclusively with owner-only permissions, so
/// no other process shares it and nothing is ever written to the destination
/// until [`StagedPath::commit`]. Dropping it deletes the temporary file.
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
        // The access time is set to the same moment, as a symlink's is and as
        // kitty does.
        if let Some(time) = self.metadata.mtime.and_then(system_time_from_nanos)
            && let Err(error) =
                file.set_times(FileTimes::new().set_accessed(time).set_modified(time))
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

impl fmt::Debug for DestinationRoot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DestinationRoot")
            .field("home", &RedactedPath(&self.home))
            .field("canonical_home", &RedactedPath(&self.canonical_home))
            .finish()
    }
}

impl fmt::Debug for PreparedParent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedParent")
            .field("dir", &RedactedPath(&self.dir))
            .field("file_name", &RedactedName(&self.file_name))
            .field("created", &self.created.len())
            .finish()
    }
}

impl fmt::Debug for MadeDirectory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MadeDirectory")
            .field("path", &RedactedPath(&self.path))
            .field("origin", &self.origin)
            .field("created_above", &self.created_above.len())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for StagedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StagedFile")
            .field("temp", &RedactedPath(self.temp.path()))
            .field("target", &RedactedPath(&self.target))
            .field("written", &self.written)
            .field("metadata", &self.metadata)
            .finish()
    }
}

impl fmt::Debug for StagedPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("StagedPath");
        debug
            .field("temp", &RedactedPath(&self.temp))
            .field("target", &RedactedPath(&self.target));
        #[cfg(windows)]
        debug.field("permissions", &self.permissions);
        debug.finish()
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use freminal_common::buffer_states::file_transfer::FtError;

    use super::{
        DestinationRoot, DirectoryKey, DirectoryOrigin, EntryMetadata, STAGED_PREFIX, StagedFile,
        directory_key, ensure_directory, is_windows_reserved_name, lexical_target, path_hash,
        prepare_parent, resolve_destination, windows_component_refused, windows_drive_split,
        windows_native_name_refused,
    };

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

    /// A root whose home is a symlink to a real directory, and that real
    /// directory.
    #[cfg(unix)]
    fn root_behind_a_symlink() -> (tempfile::TempDir, DestinationRoot, PathBuf) {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let real = std::fs::canonicalize(dir.path())
            .expect("canonical")
            .join("real");
        std::fs::create_dir(&real).expect("mkdir");
        let link = dir.path().join("home-link");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");
        let root = DestinationRoot::new(&link).expect("root");
        (dir, root, real)
    }

    #[test]
    #[cfg(unix)]
    fn a_name_spelled_with_the_canonical_home_is_the_same_destination() {
        let (_dir, root, real) = root_behind_a_symlink();
        let wanted = resolve_destination("~/x/y", &root).expect("resolve");
        let spelled = real.join("x").join("y");

        let got = resolve_destination(spelled.to_str().expect("utf-8"), &root);

        assert_eq!(got, Ok(wanted));
        // And it is written to the same file.
        let target = commit_with(&root, "x/y", EntryMetadata::default());
        assert_eq!(std::fs::read(real.join("x").join("y")).expect("read"), b"x");
        assert_eq!(
            std::fs::canonicalize(&target).expect("canonical"),
            real.join("x").join("y")
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_sibling_of_the_canonical_home_is_still_refused() {
        let (_dir, root, real) = root_behind_a_symlink();
        let parent = real.parent().expect("a parent");
        let siblings = [
            parent.join("other").join("x"),
            parent.join("real-not").join("x"),
            parent.join("x"),
            real.clone(),
        ];
        for name in siblings {
            assert_eq!(
                resolve_destination(name.to_str().expect("utf-8"), &root),
                Err(FtError::PathRefused),
                "{name:?}"
            );
        }
        let escape = format!("{}/../x", real.display());
        assert_eq!(
            resolve_destination(&escape, &root),
            Err(FtError::PathRefused)
        );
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
    fn a_windows_component_is_refused_for_a_stream_a_device_or_a_trailing_dot_or_space() {
        for part in ["a:b", "NUL", "con.txt", "name.", "name ", "...", "x. ", " "] {
            assert!(windows_component_refused(part), "{part:?}");
        }
        for part in ["name", ".hidden", "a.b", "a b", "a .b", "COM0"] {
            assert!(!windows_component_refused(part), "{part:?}");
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
    fn different_paths_and_case_only_spellings_have_different_keys() {
        let state = std::hash::RandomState::new();

        assert_ne!(
            path_hash(&state, r"\\?\C:\Users\fred\a"),
            path_hash(&state, r"\\?\C:\Users\fred\b")
        );
        assert_ne!(
            path_hash(&state, r"\\?\C:\Users\fred\Work"),
            path_hash(&state, r"\\?\c:\users\FRED\work"),
            "a case-only spelling is not recognised, which is the safe side"
        );
        assert_eq!(
            path_hash(&state, r"\\?\C:\Users\fred\Work"),
            path_hash(&state, r"\\?\C:\Users\fred\Work"),
            "the same path keeps its key"
        );
    }

    // Whether two states give one path two keys is chance (about 2^-64 that
    // they agree), so it is not asserted: a test of it would be a coin flip
    // with a fixed bias, and the keying is `RandomState`'s to guarantee.

    #[test]
    #[cfg(unix)]
    fn a_link_to_a_directory_gets_no_key_and_a_file_gets_none() {
        let (_dir, root) = fresh_root();
        let real = root.canonical_home.join("real");
        std::fs::create_dir(&real).expect("dir");
        let link = root.canonical_home.join("link");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");
        let file = root.canonical_home.join("file");
        std::fs::write(&file, b"x").expect("file");

        assert!(directory_key(&real).is_some());
        assert_eq!(directory_key(&link), None, "a link is not a directory made");
        assert_eq!(directory_key(&file), None);
    }

    #[test]
    fn ensure_directory_creates_nested_directories_and_accepts_existing() {
        let (_dir, root) = fresh_root();
        let made = ensure_directory(&dest_of(&root, "x/y/z"), &root, &[]).expect("create");
        let x = root.canonical_home.join("x");
        let y = x.join("y");
        let z = y.join("z");
        assert_eq!(made.path, z);
        assert!(made.path.is_dir());
        assert_eq!(made.origin, DirectoryOrigin::Created);
        assert_eq!(
            made.created_above,
            [directory_key(&x).expect("x"), directory_key(&y).expect("y")]
        );
        assert_eq!(made.key, directory_key(&z));
        let again = ensure_directory(&dest_of(&root, "x/y/z"), &root, &[]).expect("again");
        assert_eq!(again.path, z);
        assert_eq!(again.origin, DirectoryOrigin::Existing);
        assert_eq!(again.created_above, Vec::<DirectoryKey>::new());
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
    fn the_access_time_is_set_to_the_given_modification_time() {
        let (_dir, root) = fresh_root();
        let target = commit_with(
            &root,
            "f",
            EntryMetadata {
                mtime: Some(1_700_000_000_123_456_789),
                permissions: None,
            },
        );
        let metadata = std::fs::metadata(&target).expect("metadata");
        let expected = std::time::UNIX_EPOCH + std::time::Duration::new(1_700_000_000, 123_456_789);
        assert_eq!(metadata.modified().expect("modified"), expected);
        assert_eq!(metadata.accessed().expect("accessed"), expected);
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
}
