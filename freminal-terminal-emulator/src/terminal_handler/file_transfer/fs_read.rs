// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a receive session reads from the local filesystem: the paths the
//! client asked for, and the listing of everything they name.
//!
//! The client sees the paths it asked for in the consent prompt, so a read is
//! not confined to the home directory the way a write is. It is still not
//! trusted: a name is resolved lexically ([`resolve_request`]), the prefixes
//! that expose live kernel state are refused, and on Windows UNC and device
//! paths are refused.
//!
//! [`Traversal`] walks the resolved paths depth first without ever following a
//! symlink (every look at the filesystem is `symlink_metadata`, the top-level
//! path included, so a symlink that was asked for is listed as a symlink). It
//! is resumable: a call to [`Traversal::advance`] spends a bounded number of
//! filesystem calls and then gives the thread back, so a large tree never
//! stalls the PTY thread. Both the number of entries and the bytes of path text
//! held are capped, because the whole listing is held until it is sent. A
//! directory with more names than the cap has room for is not read to its end
//! (that would hold them all): the names read first are listed, in name order,
//! and the listing ends as truncated. Which names those are is up to the
//! filesystem's own order.
//!
//! The walk is checked against what the prompt showed only at its roots: the
//! parent directory of each requested path is compared with the one the user
//! was shown ([`resolve_request_as_shown`]). Below a root, each name is
//! looked at as it is reached, without following links, and the children of a
//! directory are built from the path being walked. A process running as the
//! same user could swap a path component between a look and the read that
//! follows; that is outside what the protocol guards against (see the
//! file-transfer section of `KITTY_PROTOCOL_REFERENCE.md`).
//!
//! Every failure to read something is logged by its error kind alone; no path
//! or name reaches a log.

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::fs::{self, Metadata, ReadDir};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use conv2::ValueFrom;
use freminal_common::buffer_states::{
    consent::{PathFit, RequestedKind, ShownPath},
    file_transfer::{FtError, FtFileType, FtName, MAX_FT_PATH_BYTES},
};

#[cfg(unix)]
use super::super::host_fs::FileIdentity;
use super::super::host_fs::is_refused_read_path;
use super::budget::BudgetHold;
#[cfg(any(windows, test))]
use super::fs_write::windows_native_name_refused;
use super::fs_write::{DestinationRoot, lexical_target};

/// The most entries one listing holds. Every entry is kept in memory until the
/// listing has been sent, so the walk stops here (the pane's byte budget may stop it sooner); a walk that would go past it
/// ends the listing with an error.
pub const MAX_FT_LISTING_ENTRIES: usize = 100_000;

/// The most bytes of path text and entry records all the listings of one pane
/// hold together. An entry's path can be 4096 bytes and its record is a
/// hundred bytes or more, so the entry cap alone would allow hundreds of
/// megabytes, and several sessions each held to the cap alone would hold that
/// many times over. Each admitted entry is charged its path bytes plus
/// [`entry_record_bytes`].
pub const MAX_FT_LISTING_MEMORY_BYTES: u64 = 64 * 1024 * 1024;

/// What an entry costs besides its path text: its [`ListedEntry`] record and
/// its slot in the listing's path index.
#[must_use]
pub fn entry_record_bytes() -> u64 {
    let record = u64::value_from(std::mem::size_of::<ListedEntry>()).unwrap_or(u64::MAX);
    let slot = u64::value_from(std::mem::size_of::<usize>()).unwrap_or(u64::MAX);
    record.saturating_add(slot)
}

/// What a name buffered by the walk costs besides its text: its slot in the
/// directory's name list.
#[must_use]
fn buffered_name_slot_bytes() -> u64 {
    u64::value_from(std::mem::size_of::<OsString>()).unwrap_or(u64::MAX)
}

/// About how many filesystem calls one pump of a listing makes before it gives
/// the thread back. A call on a slow or network filesystem can block, so the
/// work between two yields is bounded by calls, not by output bytes.
pub const FT_LISTING_STEPS_PER_PUMP: usize = 512;

/// The caps a listing is held to besides the pane's byte budget (see
/// [`MAX_FT_LISTING_MEMORY_BYTES`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListingLimits {
    /// The most entries.
    pub max_entries: usize,
}

impl Default for ListingLimits {
    fn default() -> Self {
        Self {
            max_entries: MAX_FT_LISTING_ENTRIES,
        }
    }
}

/// Whether a listing holds everything the client asked for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Completeness {
    /// Every path asked for was walked to its end.
    #[default]
    Complete,
    /// A cap in [`ListingLimits`] stopped the walk.
    Truncated,
}

/// One file, directory or link of a listing. Its position in the listing is its
/// `st` (the id the client names it by).
pub struct ListedEntry {
    /// Which requested path this entry came from (an index into the request).
    pub spec: usize,
    /// The position of the directory that contains this entry, for entries
    /// found below a requested directory; `None` for a requested path itself.
    pub parent: Option<usize>,
    /// The absolute path, as the terminal reads it.
    pub path: PathBuf,
    /// The size in bytes the filesystem reports: a regular file's length, a
    /// symlink's target length, and a directory's own `st_size` (as kitty
    /// sends it; what it means depends on the filesystem).
    pub size: u64,
    /// The modification time in nanoseconds since the epoch, as near as the
    /// filesystem says.
    pub mtime: i64,
    /// The permission bits.
    pub permissions: u32,
    /// What the entry is. A regular file that shares its inode with an earlier
    /// entry is [`FtFileType::Link`].
    pub kind: FtFileType,
    /// For a link, the position of the entry it points at, when that entry is
    /// listed.
    pub link_target: Option<usize>,
    /// The device and inode the entry had when it was listed, so a later read
    /// can tell that the path still names the same object. Unix only: other
    /// platforms have no such pair in `std`.
    #[cfg(unix)]
    pub(super) identity: FileIdentity,
    /// What a symlink points at, until [`Traversal::finish`] has matched it
    /// against the listed paths.
    symlink_target: Option<PathBuf>,
}

/// What a walk found.
#[derive(Default)]
pub struct Listing {
    /// Every entry, in the order they are sent. An entry's position is its
    /// `st`.
    pub entries: Vec<ListedEntry>,
    /// The requested paths that could not be listed (they do not exist, are
    /// refused or are not something that can be sent), in request order.
    pub failed: Vec<usize>,
    /// Whether a cap stopped the walk.
    pub completeness: Completeness,
    /// The positions of `entries`, ordered by path, so a request can find its
    /// entry without a walk through all of them.
    by_path: Vec<usize>,
    /// The path text and records of `entries`, taken from the pane's byte budget and given
    /// back when the listing is dropped.
    hold: BudgetHold,
}

impl Listing {
    /// The entry listed at the absolute wire path `wire`, with its position.
    ///
    /// Nothing is checked against the filesystem: the text is mapped to a path
    /// the way a requested name is and compared with the listed paths, so a
    /// spelling that means the same path (`/a//b`) finds the same entry, and
    /// nothing that was not listed is found.
    pub fn find(&self, wire: &str) -> Option<(usize, &ListedEntry)> {
        if !wire.starts_with('/') {
            return None;
        }
        let wanted = lexical_target(wire, Path::new("")).ok()?;
        let slot = self
            .by_path
            .binary_search_by(|&position| {
                self.entries
                    .get(position)
                    .map_or(std::cmp::Ordering::Less, |entry| {
                        entry.path.as_path().cmp(wanted.as_path())
                    })
            })
            .ok()?;
        let position = *self.by_path.get(slot)?;
        Some((position, self.entries.get(position)?))
    }
}

impl std::fmt::Debug for Listing {
    /// Counts only: the entries are local paths.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listing")
            .field("entries", &self.entries.len())
            .field("failed", &self.failed.len())
            .field("completeness", &self.completeness)
            .field("path_bytes", &self.hold.held())
            .finish_non_exhaustive()
    }
}

// ── resolving what the client asked for ─────────────────────────────────────

/// The absolute path a requested name stands for.
///
/// `~`, `~/rest` and any relative name are relative to the home directory (or
/// refused, when there is none); an absolute name is its own base. `.` and
/// empty components are dropped and `..` removes the component before it, so
/// nothing is checked against the filesystem except the one question that
/// matters for a read: whether the path, with its directories resolved, lies
/// under a prefix that must never be read. The error is for the debug log; the
/// client is told only that the path does not exist.
pub fn resolve_request(name: &FtName, root: Option<&DestinationRoot>) -> Result<PathBuf, FtError> {
    let FtName::Valid(text) = name else {
        return Err(FtError::InvalidName);
    };
    resolve_with_parent(text, root).map(|(path, _)| path)
}

/// [`resolve_request`], also giving the canonical form of the path's directory
/// part (`None` when it cannot be resolved, for instance because it does not
/// exist). It is looked up once and serves both the refused-prefix check and
/// the "reached through a symbolic link" marker.
fn resolve_with_parent(
    text: &str,
    root: Option<&DestinationRoot>,
) -> Result<(PathBuf, Option<PathBuf>), FtError> {
    let home = root.map_or_else(|| Path::new(""), |root| root.home.as_path());
    let path = lexical_target(text, home)?;
    if !path.is_absolute() || is_refused_read_path(&path) {
        return Err(FtError::PathRefused);
    }
    let canonical_parent = path
        .parent()
        .and_then(|parent| fs::canonicalize(parent).ok());
    if resolves_to_refused(&path, canonical_parent.as_deref()) {
        return Err(FtError::PathRefused);
    }
    Ok((path, canonical_parent))
}

/// What a requested name resolved to and what was there when it was looked at:
/// what the consent prompt shows, and what the listing later checks again.
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedRequest {
    /// The resolved absolute path as it travels on the wire. When the name
    /// could not be resolved this is the name as the client wrote it.
    pub shown: String,
    /// What was there.
    pub kind: RequestedKind,
    /// Whether the directory part of the path was a symbolic link, and where
    /// the path really is when it was.
    pub parent: ShownParent,
}

/// Where the parent directory of a requested path led when the user was shown
/// the request. The listing resolves it again and refuses the path when the
/// answer is different, so a link retargeted after consent is not followed.
#[derive(Clone, PartialEq, Eq)]
pub enum ShownParent {
    /// The directory part is as written, or the path is the link itself (it is
    /// sent as a link and not followed), or the path is skipped.
    Direct,
    /// A directory above the path is a symbolic link: the full path that is
    /// really read (the canonical parent joined with the final name).
    Through(String),
}

impl ShownParent {
    /// The real path, when the parent was a link.
    #[must_use]
    pub fn through(&self) -> Option<&str> {
        match self {
            Self::Direct => None,
            Self::Through(canonical) => Some(canonical),
        }
    }
}

impl std::fmt::Debug for ShownParent {
    /// The variant only: the real path is a local path.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Direct => f.write_str("Direct"),
            Self::Through(_) => f.write_str("Through(..)"),
        }
    }
}

impl std::fmt::Debug for ResolvedRequest {
    /// The kind only: `shown` and `parent` are local paths.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedRequest")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// The kind of requested path a listed `kind` is.
const fn requested_kind(kind: FtFileType) -> RequestedKind {
    match kind {
        FtFileType::Directory => RequestedKind::Directory,
        FtFileType::Symlink => RequestedKind::Symlink,
        FtFileType::Regular | FtFileType::Link => RequestedKind::File,
    }
}

/// Resolve `name` the way the listing will and look at what is there, without
/// following a symlink. `None` for a name that is absent or invalid: there is
/// nothing to show, and nothing will be read.
///
/// A name that cannot be resolved, a path that is not there, one with no wire
/// form or longer than [`MAX_FT_PATH_BYTES`] as a wire path is
/// [`RequestedKind::Skipped`]; so is one the listing would not send. In those
/// cases the name as written is what is shown.
pub fn look_at_request(name: &FtName, root: Option<&DestinationRoot>) -> Option<ResolvedRequest> {
    let mut found = look_at_valid(name, root)?;
    // A path whose escaped form cannot be shown in full is never read: the
    // listing compares against this kind and refuses it.
    let resolved_cut = found
        .parent
        .through()
        .is_some_and(|canonical| ShownPath::new(canonical).fit() == PathFit::Cut);
    if resolved_cut || ShownPath::new(&found.shown).fit() == PathFit::Cut {
        found.kind = RequestedKind::TooLongToShow;
    }
    Some(found)
}

/// [`look_at_request`] before the check that the path can be shown in full.
fn look_at_valid(name: &FtName, root: Option<&DestinationRoot>) -> Option<ResolvedRequest> {
    let FtName::Valid(text) = name else {
        return None;
    };
    let skipped = || ResolvedRequest {
        shown: text.clone(),
        kind: RequestedKind::Skipped,
        parent: ShownParent::Direct,
    };
    let Ok((path, canonical_parent)) = resolve_with_parent(text, root) else {
        return Some(skipped());
    };
    let Some(shown) = wire_path(&path).filter(|wire| wire.len() <= MAX_FT_PATH_BYTES) else {
        return Some(skipped());
    };
    let kind = match fs::symlink_metadata(&path) {
        Ok(metadata) => kind_of(&metadata).map_or(RequestedKind::Other, requested_kind),
        Err(error) => {
            tracing::debug!("OSC 5113 request: stat failed: {:?}", error.kind());
            RequestedKind::Skipped
        }
    };
    let parent = match (
        kind,
        reached_through_link(&path, canonical_parent.as_deref()),
    ) {
        (RequestedKind::Skipped, _) | (_, ThroughLink::No) => ShownParent::Direct,
        (_, ThroughLink::To(canonical)) => ShownParent::Through(canonical),
        // Reading it would read a path the user cannot be shown.
        (_, ThroughLink::Unshowable) => return Some(skipped()),
    };
    Some(ResolvedRequest {
        shown,
        kind,
        parent,
    })
}

/// [`resolve_request`] for a path the user was shown: the same path, unless
/// its parent directory leads somewhere other than `shown` says. A link
/// retargeted (or put in place) after the prompt would otherwise make the
/// listing read a file the user never saw. The error is for the debug log;
/// the client is told only that the path does not exist.
pub fn resolve_request_as_shown(
    name: &FtName,
    root: Option<&DestinationRoot>,
    shown: &ShownParent,
) -> Result<PathBuf, FtError> {
    let FtName::Valid(text) = name else {
        return Err(FtError::InvalidName);
    };
    let (path, canonical_parent) = resolve_with_parent(text, root)?;
    if !parent_is_as_shown(&path, canonical_parent.as_deref(), shown) {
        return Err(FtError::PathRefused);
    }
    Ok(path)
}

/// Whether the directory part of `path`, whose canonical form is
/// `canonical_parent`, leads where `shown` says, and not to a prefix that must
/// never be read. `false` also for a parent that can no longer be shown.
fn parent_is_as_shown(path: &Path, canonical_parent: Option<&Path>, shown: &ShownParent) -> bool {
    if resolves_to_refused(path, canonical_parent) {
        return false;
    }
    let now = match reached_through_link(path, canonical_parent) {
        ThroughLink::No => ShownParent::Direct,
        ThroughLink::To(canonical) => ShownParent::Through(canonical),
        ThroughLink::Unshowable => return false,
    };
    now == *shown
}

/// Whether the directory part of a requested path is a symbolic link, and
/// where the path really is when it is.
enum ThroughLink {
    /// The directory part is as written, or cannot be resolved (nothing is
    /// there to read).
    No,
    /// A directory above the path is a link: the path really read, as it
    /// travels on the wire.
    To(String),
    /// A link, but the real path has no wire form (not UTF-8, or on Windows a
    /// network or device path): the user cannot be shown what would be read.
    Unshowable,
}

/// Whether `path` is reached through a symbolic link (or, on Windows, a
/// junction): its canonical parent differs from its lexical one, compared as
/// wire paths. A final component that is itself a link does not count; it is
/// listed as a link and never followed.
fn reached_through_link(path: &Path, canonical_parent: Option<&Path>) -> ThroughLink {
    let (Some(parent), Some(name), Some(canonical)) =
        (path.parent(), path.file_name(), canonical_parent)
    else {
        return ThroughLink::No;
    };
    let Some(lexical) = wire_path(parent) else {
        return ThroughLink::No;
    };
    let Some(name) = name.to_str() else {
        return ThroughLink::Unshowable;
    };
    link_decision(&lexical, canonical_wire(canonical).as_deref(), name)
}

/// The decision of [`reached_through_link`] on wire forms: `lexical` is the
/// path's directory part as written, `canonical` its resolved form (`None`
/// when it has no wire form), `name` the final component.
fn link_decision(lexical: &str, canonical: Option<&str>, name: &str) -> ThroughLink {
    let Some(canonical) = canonical else {
        return ThroughLink::Unshowable;
    };
    if same_wire_directory(lexical, canonical) {
        return ThroughLink::No;
    }
    ThroughLink::To(format!("{}/{name}", canonical.trim_end_matches('/')))
}

/// The `/C:` head and the rest of a wire path that starts with a drive.
fn drive(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    let has_drive = bytes.first() == Some(&b'/')
        && bytes.get(1).is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(2) == Some(&b':');
    if has_drive {
        text.get(..3).zip(text.get(3..))
    } else {
        None
    }
}

/// Whether two wire directory paths are the same. Drive letters (`/C:`) are
/// compared without regard to case; the rest exactly.
fn same_wire_directory(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (drive(a), drive(b)) {
        (Some((letter_a, rest_a)), Some((letter_b, rest_b))) => {
            letter_a.eq_ignore_ascii_case(letter_b) && rest_a == rest_b
        }
        _ => false,
    }
}

/// The wire form of a canonical directory path.
#[cfg(windows)]
fn canonical_wire(path: &Path) -> Option<String> {
    windows_canonical_wire_form(path.to_str()?)
}

/// The wire form of a canonical directory path.
#[cfg(not(windows))]
fn canonical_wire(path: &Path) -> Option<String> {
    path.to_str().map(str::to_owned)
}

/// The wire form of a path `canonicalize` returned on Windows: `\\?\C:\a` is
/// `/C:/a`. UNC (`\\?\UNC\…`, `\\server\…`) and other verbatim forms have none.
#[cfg(any(windows, test))]
fn windows_canonical_wire_form(text: &str) -> Option<String> {
    windows_wire_form(text.strip_prefix(r"\\?\").unwrap_or(text))
}

/// Whether the directory part of `path`, with symlinks resolved
/// (`canonical_parent`), puts the final component under a refused prefix:
/// `/tmp/link/self` where `link` is a symlink to `/proc`.
///
/// The final component is not resolved: a symlink there is listed as a
/// symlink and never followed. A parent that does not exist is not refused;
/// the walk will find nothing there.
#[cfg(unix)]
fn resolves_to_refused(path: &Path, canonical_parent: Option<&Path>) -> bool {
    let (Some(name), Some(canonical)) = (path.file_name(), canonical_parent) else {
        return false;
    };
    is_refused_read_path(&canonical.join(name))
}

/// The refused prefixes only exist on unix.
#[cfg(not(unix))]
const fn resolves_to_refused(_path: &Path, _canonical_parent: Option<&Path>) -> bool {
    false
}

// ── how a path and its metadata appear on the wire ──────────────────────────

/// The path as it travels in `n`: UTF-8 with `/` as the separator, and on
/// Windows the drive letter as the first component (`C:\a\b` is `/C:/a/b`).
/// `None` when the path cannot be written that way.
pub fn wire_path(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    #[cfg(windows)]
    {
        windows_wire_form(text)
    }
    #[cfg(not(windows))]
    {
        Some(text.to_owned())
    }
}

/// The text of a symlink's target as it travels in a `path:` reply, or `None`
/// when it cannot be sent: it is not UTF-8, or on Windows it is a form the
/// destination rules refuse (UNC, verbatim and device paths, a drive-relative
/// path, one rooted at the current drive), so the client is never handed a
/// host to contact.
pub fn wire_link_target(target: &Path) -> Option<String> {
    let text = target.to_str()?;
    #[cfg(windows)]
    {
        windows_link_wire_form(text)
    }
    #[cfg(not(windows))]
    {
        Some(text.to_owned())
    }
}

/// The wire form of a Windows link target, the inverse of the mapping the
/// send direction applies to a `path:` target: a drive path `C:\x` is
/// `/C:/x`, and a relative target has `\` turned into `/` (`..\a\b` is
/// `../a/b`). Every other native form is `None`.
#[cfg(any(windows, test))]
pub(super) fn windows_link_wire_form(text: &str) -> Option<String> {
    if text.is_empty() || text.contains('\0') {
        return None;
    }
    // `C:` alone is the current directory of drive C, not its root (which
    // `C:\` is), so it has no wire form as a link target.
    let mut chars = text.chars();
    if let (Some(letter), Some(':'), None) = (chars.next(), chars.next(), chars.next())
        && letter.is_ascii_alphabetic()
    {
        return None;
    }
    if let Some(drive) = windows_wire_form(text) {
        return Some(drive);
    }
    if text.starts_with('/') || windows_native_name_refused(text) {
        return None;
    }
    Some(text.replace('\\', "/"))
}

/// `C:\dir\file` as `/C:/dir/file`. Only a plain drive path is converted:
/// verbatim, UNC and drive-relative forms are `None`.
#[cfg(any(windows, test))]
fn windows_wire_form(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    if chars.next() != Some(':') {
        return None;
    }
    let rest = chars.as_str();
    if !(rest.is_empty() || rest.starts_with(['\\', '/'])) {
        return None;
    }
    let mut wire = format!("/{letter}:");
    wire.extend(rest.chars().map(|ch| if ch == '\\' { '/' } else { ch }));
    Some(wire)
}

/// Whether a Windows file is read-only.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Writability {
    /// The read-only attribute is set.
    ReadOnly,
    /// It is not.
    Writable,
}

/// Whether `path`'s extension names something Windows runs directly:
/// `exe`, `com`, `bat` or `cmd`, in any letter case. The environment's
/// executable-extension list is deliberately not consulted.
#[cfg(any(windows, test))]
fn is_directly_executable(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        ["exe", "com", "bat", "cmd"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// The permission bits a Windows entry is reported with, from the one thing
/// Windows has: the read-only attribute. Every read bit is set; every write
/// bit is set unless the file is read-only; every execute bit is set for a
/// file directly executable by Windows. A directory always has the execute
/// bits, our reading of the spec: a directory is traversable.
#[cfg(any(windows, test))]
fn windows_permissions(kind: FtFileType, writability: Writability, path: &Path) -> u32 {
    let write = match writability {
        Writability::ReadOnly => 0,
        Writability::Writable => 0o222,
    };
    let execute = match kind {
        FtFileType::Directory => 0o111,
        FtFileType::Regular | FtFileType::Symlink | FtFileType::Link => {
            if is_directly_executable(path) {
                0o111
            } else {
                0
            }
        }
    };
    0o444 | write | execute
}

/// The permission bits of a Unix `mode`: its low twelve bits, setuid, setgid
/// and sticky included, the file-type bits dropped.
#[cfg(any(unix, test))]
const fn unix_permissions(mode: u32) -> u32 {
    mode & 0o7777
}

/// The permission bits of `metadata`, from its mode.
#[cfg(unix)]
fn permission_bits(metadata: &Metadata, _kind: FtFileType, _path: &Path) -> u32 {
    use std::os::unix::fs::MetadataExt;

    unix_permissions(metadata.mode())
}

/// The permission bits of `metadata`, from the read-only attribute.
#[cfg(not(unix))]
fn permission_bits(metadata: &Metadata, kind: FtFileType, path: &Path) -> u32 {
    let writability = if metadata.permissions().readonly() {
        Writability::ReadOnly
    } else {
        Writability::Writable
    };
    windows_permissions(kind, writability, path)
}

/// `time` as nanoseconds since the epoch, negative before it, saturating where
/// an `i64` cannot hold it.
fn nanos_since_epoch(time: SystemTime) -> i64 {
    let to_i64 = |nanos: u128| {
        u64::try_from(nanos)
            .ok()
            .and_then(|n| i64::value_from(n).ok())
    };
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => to_i64(after.as_nanos()).unwrap_or(i64::MAX),
        Err(before) => to_i64(before.duration().as_nanos()).map_or(i64::MIN, |n| -n),
    }
}

/// The modification time of `metadata` in nanoseconds since the epoch, `0`
/// when the filesystem does not say.
fn modified_nanos(metadata: &Metadata) -> i64 {
    metadata.modified().map_or(0, nanos_since_epoch)
}

/// The kind of file `metadata` describes, or `None` for something that cannot
/// be sent (a FIFO, a socket, a device).
fn kind_of(metadata: &Metadata) -> Option<FtFileType> {
    let file_type = metadata.file_type();
    if file_type.is_dir() {
        Some(FtFileType::Directory)
    } else if file_type.is_symlink() {
        Some(FtFileType::Symlink)
    } else if file_type.is_file() {
        Some(FtFileType::Regular)
    } else {
        None
    }
}

// ── links ───────────────────────────────────────────────────────────────────

/// `path` with `.` and `..` resolved lexically, without touching the
/// filesystem. A `..` at the root stays at the root.
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The absolute path a symlink at `link` points at: an absolute `target` as
/// it is, a relative one relative to the link's directory, both normalised
/// lexically so they can be compared with listed paths.
fn symlink_destination(link: &Path, target: &Path) -> PathBuf {
    if target.is_absolute() {
        normalize_lexically(target)
    } else {
        let directory = link.parent().unwrap_or_else(|| Path::new(""));
        normalize_lexically(&directory.join(target))
    }
}

/// The `(device, inode)` of a regular file that has more than one name, or
/// `None` for a file with one name.
#[cfg(unix)]
fn shared_inode(metadata: &Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;

    (metadata.nlink() >= 2).then(|| (metadata.dev(), metadata.ino()))
}

/// `std` has no inode on other platforms, so a hard link is never recognised
/// there.
#[cfg(not(unix))]
const fn shared_inode(_metadata: &Metadata) -> Option<(u64, u64)> {
    None
}

/// Which regular files already listed share an inode with another name.
#[derive(Default)]
struct HardLinks {
    /// The inode of a file with more than one name, and the position of the
    /// first entry that had it.
    seen: HashMap<(u64, u64), usize>,
}

impl HardLinks {
    /// The position of the first listed entry with the same inode as the
    /// regular file `metadata` describes, or `None` when this is the first
    /// (it is then remembered as entry `index`) or the file has only one name.
    fn first_listed(&mut self, metadata: &Metadata, index: usize) -> Option<usize> {
        use std::collections::hash_map::Entry;

        match self.seen.entry(shared_inode(metadata)?) {
            Entry::Occupied(first) => Some(*first.get()),
            Entry::Vacant(slot) => {
                slot.insert(index);
                None
            }
        }
    }
}

// ── the walk ────────────────────────────────────────────────────────────────

/// How many filesystem calls a [`Traversal::advance`] may still make.
#[derive(Debug, Clone, Copy)]
pub struct StepBudget(usize);

impl StepBudget {
    /// A budget of `steps` filesystem calls.
    #[must_use]
    pub const fn new(steps: usize) -> Self {
        Self(steps)
    }

    /// Count one filesystem call.
    pub const fn spend(&mut self) {
        self.0 = self.0.saturating_sub(1);
    }

    /// Whether no call is left.
    #[must_use]
    pub const fn is_spent(self) -> bool {
        self.0 == 0
    }

    /// How many calls are left.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub const fn remaining(self) -> usize {
        self.0
    }
}

/// How far a call to [`Traversal::advance`] got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advance {
    /// The budget ran out with more to walk.
    Yielded,
    /// The walk is over: every path was walked, or a cap stopped it.
    Finished,
}

/// Why something was not listed.
enum Skip {
    /// It is gone, unreadable, refused or not a thing that can be sent.
    Unavailable,
    /// A cap in [`ListingLimits`] stopped the walk.
    Capped,
}

/// Whether the names held for a directory are all of its names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NamesRead {
    /// The whole directory was read.
    All,
    /// The entry cap left no room to hold more names, so the rest of the
    /// directory was not read.
    Cut,
}

/// Whether a directory being walked is one the client asked for or one found
/// inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameOrigin {
    /// A requested path: failing to read it fails the request.
    Requested,
    /// Found inside a requested directory: failing to read it is not an error
    /// of the walk.
    Nested,
}

/// An open directory the walk reads names from.
///
/// It is [`ReadDir`] and nothing more, except that a test can make the first
/// read of one directory fail after a number of good ones (see
/// `inject_read_fault`), since no portable
/// way exists to make a real one do that.
struct DirReader {
    inner: ReadDir,
    #[cfg(test)]
    fault: ReadFault,
}

/// Whether a read of a [`DirReader`] is made to fail.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadFault {
    None,
    /// This many reads succeed, and the one after them fails.
    After(usize),
}

impl DirReader {
    fn open(path: &Path) -> std::io::Result<Self> {
        Ok(Self {
            inner: fs::read_dir(path)?,
            #[cfg(test)]
            fault: read_fault_set()
                .get(path)
                .map_or(ReadFault::None, |good| ReadFault::After(*good)),
        })
    }

    fn next(&mut self) -> Option<std::io::Result<fs::DirEntry>> {
        #[cfg(test)]
        match self.fault {
            ReadFault::After(0) => {
                self.fault = ReadFault::None;
                return Some(Err(std::io::Error::other("injected")));
            }
            ReadFault::After(left) => self.fault = ReadFault::After(left - 1),
            ReadFault::None => {}
        }
        self.inner.next()
    }
}

/// The directories, by path, whose reading fails in this test's thread, with
/// how many reads succeed first.
#[cfg(test)]
fn read_fault_set() -> std::collections::HashMap<PathBuf, usize> {
    READ_FAULTS.with(|faults| faults.borrow().clone())
}

#[cfg(test)]
thread_local! {
    static READ_FAULTS: std::cell::RefCell<std::collections::HashMap<PathBuf, usize>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// A directory being walked.
struct Frame {
    /// The position of the directory's own entry.
    directory: usize,
    /// Which requested path the directory belongs to.
    spec: usize,
    path: PathBuf,
    /// The open directory, while its names are still being read.
    reader: Option<DirReader>,
    /// Whether the client asked for the directory.
    origin: FrameOrigin,
    /// The names found so far; sorted once the directory has been read, so the
    /// order of a listing does not depend on the filesystem.
    names: Vec<OsString>,
    /// What the names still buffered are charged to the listing's budget: each
    /// one's text and [`buffered_name_slot_bytes`], taken as it is read and
    /// given back as it is visited, or with the frame.
    charged: u64,
    /// Whether `names` is everything the directory holds.
    coverage: NamesRead,
    /// The next name to visit.
    next: usize,
}

/// What the user was shown about a requested path, to be checked again when
/// the walk gets to it.
struct ShownRoot {
    kind: RequestedKind,
    parent: ShownParent,
}

/// A resumable, bounded, depth-first walk of the requested paths.
pub struct Traversal {
    limits: ListingLimits,
    /// Requested paths not yet started, in request order, with the kind each
    /// was shown to the user as (`None` when nothing was shown).
    roots: VecDeque<(usize, PathBuf, Option<ShownRoot>)>,
    /// The directories being walked, outermost first.
    stack: Vec<Frame>,
    entries: Vec<ListedEntry>,
    /// Bytes of path text and entry records in `entries`, taken from the
    /// pane's budget.
    hold: BudgetHold,
    /// Names read from directories and not yet visited. They count against the
    /// entry cap before they are entries, so a huge directory is refused as it
    /// is read instead of after it has all been held.
    pending_names: usize,
    failed: Vec<usize>,
    hard_links: HardLinks,
    completeness: Completeness,
}

impl Traversal {
    /// A walk with nothing to walk yet, held to `limits` and to the default
    /// byte cap on a budget of its own.
    #[cfg(test)]
    #[must_use]
    pub fn new(limits: ListingLimits) -> Self {
        Self::with_hold(
            limits,
            super::budget::ByteBudget::new(MAX_FT_LISTING_MEMORY_BYTES).hold(),
        )
    }

    /// A walk with nothing to walk yet, held to `limits` and to the room
    /// `hold`'s budget has left: it takes the path text it lists from `hold`.
    #[must_use]
    pub fn with_hold(limits: ListingLimits, hold: BudgetHold) -> Self {
        Self {
            limits,
            roots: VecDeque::new(),
            stack: Vec::new(),
            entries: Vec::new(),
            hold,
            pending_names: 0,
            failed: Vec::new(),
            hard_links: HardLinks::default(),
            completeness: Completeness::Complete,
        }
    }

    /// Walk `path` for requested path `spec` after the ones already added.
    pub fn add_root(&mut self, spec: usize, path: PathBuf) {
        self.roots.push_back((spec, path, None));
    }

    /// Walk `path` for requested path `spec` after the ones already added,
    /// but only if it is still what the user was shown when asked: the kind
    /// `shown`, and a parent directory that still leads where `parent` says.
    /// Both are checked when the path is visited, which may be pumps after it
    /// was added, and a path that has become something else is not listed.
    pub fn add_shown_root(
        &mut self,
        spec: usize,
        path: PathBuf,
        shown: RequestedKind,
        parent: ShownParent,
    ) {
        self.roots.push_back((
            spec,
            path,
            Some(ShownRoot {
                kind: shown,
                parent,
            }),
        ));
    }

    /// Requested path `spec` cannot be listed.
    pub fn fail(&mut self, spec: usize) {
        self.failed.push(spec);
    }

    /// Walk until `budget` is spent or the walk is over.
    ///
    /// A step is one filesystem call; a visit may take one or two past the end
    /// of the budget, so the bound is the budget plus a small constant.
    pub fn advance(&mut self, budget: &mut StepBudget) -> Advance {
        while self.completeness == Completeness::Complete {
            if budget.is_spent() {
                return Advance::Yielded;
            }
            if self.stack.is_empty() {
                let Some((spec, path, shown)) = self.roots.pop_front() else {
                    return Advance::Finished;
                };
                // The parent is looked at again now, just before the visit
                // records the identity of the root and before any child is
                // walked: a link retargeted since the prompt, or since the
                // path was gathered, must not be followed.
                if let Some(shown) = &shown {
                    budget.spend();
                    let canonical_parent = path
                        .parent()
                        .and_then(|parent| fs::canonicalize(parent).ok());
                    if !parent_is_as_shown(&path, canonical_parent.as_deref(), &shown.parent) {
                        tracing::debug!("OSC 5113 listing: a parent no longer leads where shown");
                        self.failed.push(spec);
                        continue;
                    }
                }
                let shown = shown.map(|shown| shown.kind);
                if matches!(
                    self.visit(path, spec, None, shown, budget),
                    Err(Skip::Unavailable)
                ) {
                    self.failed.push(spec);
                }
            } else {
                self.step_directory(budget);
            }
        }
        // A cap stopped the walk: what is held is all there will be.
        self.release_buffered_names();
        self.stack.clear();
        self.roots.clear();
        self.pending_names = 0;
        Advance::Finished
    }

    /// Give back what the names still buffered in the open directories were
    /// charged.
    fn release_buffered_names(&mut self) {
        for frame in &mut self.stack {
            self.hold.release(frame.charged);
            frame.charged = 0;
        }
    }

    /// Fail the requested path whose directory is at the top of the stack,
    /// because reading its names went wrong: nothing of it is listed.
    ///
    /// Its names have only just been read, so none was visited and its own
    /// entry is the last one listed. What it was charged goes back.
    fn fail_requested_directory(&mut self) {
        let Some(frame) = self.stack.pop() else {
            return;
        };
        self.hold.release(frame.charged);
        self.pending_names = self.pending_names.saturating_sub(frame.names.len());
        if self.entries.len() == frame.directory.saturating_add(1)
            && let Some(entry) = self.entries.pop()
        {
            let bytes = u64::value_from(entry.path.as_os_str().len())
                .unwrap_or(u64::MAX)
                .saturating_add(entry_record_bytes());
            self.hold.release(bytes);
        }
        self.failed.push(frame.spec);
    }

    /// One step in the directory at the top of the stack: read one more name,
    /// or visit the next one, or finish the directory.
    fn step_directory(&mut self, budget: &mut StepBudget) {
        let Some(frame) = self.stack.last_mut() else {
            return;
        };
        if let Some(reader) = frame.reader.as_mut() {
            budget.spend();
            match reader.next() {
                None => {
                    frame.reader = None;
                    frame.names.sort_unstable();
                }
                Some(Err(error)) => {
                    tracing::debug!(
                        "OSC 5113 listing: read directory failed: {:?}",
                        error.kind()
                    );
                    // A requested directory that cannot be read through is a
                    // failed request, as one that cannot be opened is; one
                    // inside it is skipped in silence, as kitty does.
                    if frame.origin == FrameOrigin::Requested {
                        self.fail_requested_directory();
                    }
                }
                Some(Ok(found)) => {
                    let name = found.file_name();
                    let cost = u64::value_from(name.len())
                        .unwrap_or(u64::MAX)
                        .saturating_add(buffered_name_slot_bytes());
                    if self.entries.len().saturating_add(self.pending_names)
                        >= self.limits.max_entries
                        || self.hold.try_take(cost).is_err()
                    {
                        // No room for another entry or another name: list the
                        // names already held, then end the walk.
                        frame.reader = None;
                        frame.names.sort_unstable();
                        frame.coverage = NamesRead::Cut;
                        return;
                    }
                    frame.charged = frame.charged.saturating_add(cost);
                    frame.names.push(name);
                    self.pending_names += 1;
                }
            }
            return;
        }
        // The text is taken out of the list, so it is freed when the visit is
        // done and not with the directory.
        let Some(name) = frame.names.get_mut(frame.next).map(std::mem::take) else {
            if frame.coverage == NamesRead::Cut {
                self.completeness = Completeness::Truncated;
            }
            self.hold.release(frame.charged);
            self.stack.pop();
            return;
        };
        let child = frame.path.join(&name);
        // The name is visited now: its text goes back to the budget, and what
        // the visit keeps of it is charged as the entry's path.
        let text_bytes = u64::value_from(name.len()).unwrap_or(u64::MAX);
        drop(name);
        frame.charged = frame.charged.saturating_sub(text_bytes);
        self.hold.release(text_bytes);
        let (directory, spec) = (frame.directory, frame.spec);
        frame.next += 1;
        self.pending_names = self.pending_names.saturating_sub(1);
        // A child that is not listed is not an error of the walk.
        let _ = self.visit(child, spec, Some(directory), None, budget);
    }

    /// List `path`, and start walking it when it is a directory.
    ///
    /// `shown` is the kind the user was told `path` is; when it is given and
    /// `path` is something else now, nothing is listed.
    fn visit(
        &mut self,
        path: PathBuf,
        spec: usize,
        parent: Option<usize>,
        shown: Option<RequestedKind>,
        budget: &mut StepBudget,
    ) -> Result<(), Skip> {
        if is_refused_read_path(&path) {
            return Err(Skip::Unavailable);
        }
        budget.spend();
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            tracing::debug!("OSC 5113 listing: stat failed: {:?}", error.kind());
            Skip::Unavailable
        })?;
        let Some(kind) = kind_of(&metadata) else {
            tracing::debug!("OSC 5113 listing: not a file, directory or link; skipped");
            return Err(Skip::Unavailable);
        };
        if shown.is_some_and(|shown| shown != requested_kind(kind)) {
            tracing::debug!("OSC 5113 listing: a path changed kind since it was shown; skipped");
            return Err(Skip::Unavailable);
        }
        if wire_path(&path).is_none() {
            tracing::debug!("OSC 5113 listing: a path with no wire form; skipped");
            return Err(Skip::Unavailable);
        }
        // A requested directory that cannot be read is a failed request, as
        // for kitty; one inside it is skipped in silence, the walk goes on.
        let reader = if kind == FtFileType::Directory {
            budget.spend();
            match DirReader::open(&path) {
                Ok(reader) => Some(reader),
                Err(error) => {
                    tracing::debug!(
                        "OSC 5113 listing: open directory failed: {:?}",
                        error.kind()
                    );
                    if parent.is_none() {
                        return Err(Skip::Unavailable);
                    }
                    None
                }
            }
        } else {
            None
        };
        self.admit(&path)?;

        let index = self.entries.len();
        let (kind, link_target) = match kind {
            FtFileType::Regular => self
                .hard_links
                .first_listed(&metadata, index)
                .map_or((FtFileType::Regular, None), |first| {
                    (FtFileType::Link, Some(first))
                }),
            other => (other, None),
        };
        let symlink_target = if kind == FtFileType::Symlink {
            budget.spend();
            fs::read_link(&path)
                .inspect_err(|error| {
                    tracing::debug!("OSC 5113 listing: read link failed: {:?}", error.kind());
                })
                .ok()
        } else {
            None
        };
        let size = metadata.len();
        if let Some(reader) = reader {
            self.stack.push(Frame {
                directory: index,
                spec,
                path: path.clone(),
                reader: Some(reader),
                origin: if parent.is_none() {
                    FrameOrigin::Requested
                } else {
                    FrameOrigin::Nested
                },
                names: Vec::new(),
                charged: 0,
                coverage: NamesRead::All,
                next: 0,
            });
        }
        let permissions = permission_bits(&metadata, kind, &path);
        self.entries.push(ListedEntry {
            spec,
            parent,
            path,
            size,
            mtime: modified_nanos(&metadata),
            permissions,
            kind,
            link_target,
            #[cfg(unix)]
            identity: FileIdentity::of(&metadata),
            symlink_target,
        });
        Ok(())
    }

    /// Check that an entry for `path` fits the caps, take its path text from
    /// the budget, and stop the walk when either does not allow it.
    ///
    /// Nothing after this can refuse the entry, so what is taken is held by
    /// an entry that will be listed.
    fn admit(&mut self, path: &Path) -> Result<(), Skip> {
        let bytes = u64::value_from(path.as_os_str().len())
            .unwrap_or(u64::MAX)
            .saturating_add(entry_record_bytes());
        if self.entries.len() >= self.limits.max_entries || self.hold.try_take(bytes).is_err() {
            self.completeness = Completeness::Truncated;
            return Err(Skip::Capped);
        }
        Ok(())
    }

    /// End the walk and hand over the listing, with every symlink matched to
    /// the entry it points at.
    #[must_use]
    pub fn finish(mut self) -> Listing {
        self.release_buffered_names();
        link_symlink_targets(&mut self.entries);
        self.failed.sort_unstable();
        self.failed.dedup();
        tracing::debug!(
            "OSC 5113 listing: {} entries, {} failed requests, {} path bytes",
            self.entries.len(),
            self.failed.len(),
            self.hold.held()
        );
        let mut by_path: Vec<usize> = (0..self.entries.len()).collect();
        by_path.sort_unstable_by(|&a, &b| {
            let path = |position: usize| self.entries.get(position).map(|entry| &entry.path);
            path(a).cmp(&path(b))
        });
        Listing {
            entries: self.entries,
            failed: self.failed,
            completeness: self.completeness,
            by_path,
            hold: self.hold,
        }
    }
}

/// Set [`ListedEntry::link_target`] of every symlink whose target is itself
/// listed.
///
/// A target is matched by its normalised absolute path, so a symlink to a
/// directory matches that directory's entry (and never its contents, which
/// were not followed). All in memory and bounded by the entry cap.
fn link_symlink_targets(entries: &mut [ListedEntry]) {
    let mut wanted: HashMap<PathBuf, Option<usize>> = HashMap::new();
    let mut destinations: Vec<(usize, PathBuf)> = Vec::new();
    for (index, entry) in entries.iter_mut().enumerate() {
        if let Some(target) = entry.symlink_target.take() {
            let destination = symlink_destination(&entry.path, &target);
            wanted.entry(destination.clone()).or_insert(None);
            destinations.push((index, destination));
        }
    }
    if destinations.is_empty() {
        return;
    }
    for (index, entry) in entries.iter().enumerate() {
        if let Some(slot) = wanted.get_mut(&entry.path)
            && slot.is_none()
        {
            *slot = Some(index);
        }
    }
    tracing::debug!("OSC 5113 listing: matching {} symlinks", destinations.len());
    for (index, destination) in destinations {
        if let Some(entry) = entries.get_mut(index) {
            entry.link_target = wanted.get(&destination).copied().flatten();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::budget::ByteBudget;
    use super::*;
    use freminal_common::test_temp::tempdir;

    fn root_of(dir: &tempfile::TempDir) -> DestinationRoot {
        DestinationRoot::new(dir.path()).expect("an existing absolute directory")
    }

    fn walk_with(limits: ListingLimits, paths: &[&Path]) -> Listing {
        let mut traversal = Traversal::new(limits);
        for (spec, path) in paths.iter().enumerate() {
            traversal.add_root(spec, (*path).to_path_buf());
        }
        let mut budget = StepBudget::new(usize::MAX);
        assert_eq!(traversal.advance(&mut budget), Advance::Finished);
        traversal.finish()
    }

    fn walk(paths: &[&Path]) -> Listing {
        walk_with(ListingLimits::default(), paths)
    }

    fn names(listing: &Listing) -> Vec<String> {
        listing
            .entries
            .iter()
            .map(|entry| {
                entry
                    .path
                    .file_name()
                    .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
            })
            .collect()
    }

    // ── resolving requests ──────────────────────────────────────────────────

    #[test]
    fn a_tilde_and_a_relative_name_are_relative_to_home() {
        let home = tempdir().expect("home");
        let root = root_of(&home);

        for (name, tail) in [
            ("~", ""),
            ("~/a/b", "a/b"),
            ("a/b", "a/b"),
            ("./a//b", "a/b"),
        ] {
            assert_eq!(
                resolve_request(&FtName::Valid(name.to_owned()), Some(&root)),
                Ok(home.path().join(tail)),
                "{name}"
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn an_absolute_name_is_not_confined_to_home_and_dotdot_is_lexical() {
        let home = tempdir().expect("home");
        let root = root_of(&home);

        assert_eq!(
            resolve_request(&FtName::Valid("/usr/lib/../bin".to_owned()), Some(&root)),
            Ok(PathBuf::from("/usr/bin"))
        );
        assert_eq!(
            resolve_request(&FtName::Valid("/a/../../b".to_owned()), Some(&root)),
            Err(FtError::PathRefused),
            "a .. past the root is refused"
        );
    }

    #[test]
    fn an_unusable_name_is_refused() {
        let home = tempdir().expect("home");
        let root = root_of(&home);

        for name in [FtName::Absent, FtName::Invalid] {
            assert_eq!(
                resolve_request(&name, Some(&root)),
                Err(FtError::InvalidName)
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn without_a_home_only_absolute_names_resolve() {
        assert_eq!(
            resolve_request(&FtName::Valid("/usr".to_owned()), None),
            Ok(PathBuf::from("/usr"))
        );
        for name in ["~", "~/a", "a"] {
            assert_eq!(
                resolve_request(&FtName::Valid(name.to_owned()), None),
                Err(FtError::PathRefused),
                "{name}"
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn the_refused_prefixes_are_refused_even_through_a_symlinked_directory() {
        let home = tempdir().expect("home");
        let root = root_of(&home);
        for name in ["/proc", "/proc/self/status", "/sys/kernel", "/dev/zero"] {
            assert_eq!(
                resolve_request(&FtName::Valid(name.to_owned()), Some(&root)),
                Err(FtError::PathRefused),
                "{name}"
            );
        }

        // `/dev` exists on every unix; `/proc` only on Linux.
        let link = home.path().join("p");
        std::os::unix::fs::symlink("/dev", &link).expect("symlink");
        assert_eq!(
            resolve_request(&FtName::Valid("~/p/zero".to_owned()), Some(&root)),
            Err(FtError::PathRefused),
            "a directory that is a symlink to /dev"
        );
        #[cfg(target_os = "linux")]
        {
            let proc_link = home.path().join("q");
            std::os::unix::fs::symlink("/proc", &proc_link).expect("symlink");
            assert_eq!(
                resolve_request(&FtName::Valid("~/q/self".to_owned()), Some(&root)),
                Err(FtError::PathRefused),
                "a directory that is a symlink to /proc"
            );
        }
        assert_eq!(
            resolve_request(&FtName::Valid("~/p".to_owned()), Some(&root)),
            Ok(link),
            "the symlink itself is listed as a symlink, never followed"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_path_under_a_link_that_leads_nowhere_resolves_and_finds_nothing() {
        let home = tempdir().expect("home");
        let root = root_of(&home);
        let link = home.path().join("gone");
        std::os::unix::fs::symlink("/no/such/place/at/all", &link).expect("symlink");

        // Its parent cannot be resolved, so the refused-prefix check has
        // nothing to apply; the open that follows fails.
        let path = resolve_request(&FtName::Valid("~/gone/x".to_owned()), Some(&root))
            .expect("not refused");
        assert_eq!(path, link.join("x"));
        assert!(fs::symlink_metadata(&path).is_err(), "nothing is there");
    }

    // ── wire forms ──────────────────────────────────────────────────────────

    #[test]
    fn a_windows_link_target_is_sent_with_forward_slashes() {
        for (local, wire) in [
            ("..\\a\\b", "../a/b"),
            ("a\\b\\c", "a/b/c"),
            ("a/b", "a/b"),
            ("target.txt", "target.txt"),
            ("C:\\x\\y", "/C:/x/y"),
            ("d:\\", "/d:/"),
        ] {
            assert_eq!(
                windows_link_wire_form(local).as_deref(),
                Some(wire),
                "{local}"
            );
        }
    }

    #[test]
    fn a_drive_relative_link_target_is_not_the_drive_root() {
        assert_eq!(windows_link_wire_form("C:"), None);
        assert_eq!(windows_link_wire_form("d:"), None);
        assert_eq!(windows_link_wire_form("C:\\").as_deref(), Some("/C:/"));
    }

    #[test]
    fn a_windows_link_target_that_names_a_host_or_is_native_only_is_not_sent() {
        for refused in [
            "",
            "a\0b",
            "\\\\server\\share\\x",
            "\\\\?\\C:\\x",
            "C:x",
            "\\x",
            "/etc/x",
        ] {
            assert_eq!(windows_link_wire_form(refused), None, "{refused:?}");
        }
    }

    #[test]
    #[cfg(not(windows))]
    fn a_unix_link_target_is_sent_as_it_is_unless_it_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;

        for target in ["a/b", "../x", "/etc/x", "a\\b"] {
            assert_eq!(wire_link_target(Path::new(target)).as_deref(), Some(target));
        }
        let bad = Path::new(std::ffi::OsStr::from_bytes(b"\xff\xfe"));
        assert_eq!(wire_link_target(bad), None);
    }

    #[test]
    fn a_canonical_windows_path_is_sent_as_a_drive_path_and_network_forms_have_none() {
        assert_eq!(
            windows_canonical_wire_form("\\\\?\\C:\\a\\b").as_deref(),
            Some("/C:/a/b")
        );
        assert_eq!(
            windows_canonical_wire_form("\\\\?\\d:\\").as_deref(),
            Some("/d:/")
        );
        assert_eq!(
            windows_canonical_wire_form("C:\\a").as_deref(),
            Some("/C:/a")
        );
        for none in [
            "\\\\?\\UNC\\server\\share\\x",
            "\\\\server\\share\\x",
            "\\\\?\\Volume{1234}\\x",
            "\\\\.\\COM1",
            "",
        ] {
            assert_eq!(windows_canonical_wire_form(none), None, "{none:?}");
        }
    }

    #[test]
    fn the_link_decision_compares_wire_directories_and_joins_the_name() {
        let to = |decision: ThroughLink| match decision {
            ThroughLink::To(path) => Some(path),
            ThroughLink::No | ThroughLink::Unshowable => None,
        };

        assert!(matches!(
            link_decision("/home/u/proj", Some("/home/u/proj"), "k"),
            ThroughLink::No
        ));
        assert_eq!(
            to(link_decision("/home/u/proj", Some("/home/u/.ssh"), "k")).as_deref(),
            Some("/home/u/.ssh/k")
        );
        assert_eq!(
            to(link_decision("/C:/Users/u", Some("/D:/data/"), "k")).as_deref(),
            Some("/D:/data/k")
        );
        assert_eq!(
            to(link_decision("/C:/Users/u", Some("/"), "k")).as_deref(),
            Some("/k")
        );
        assert!(matches!(
            link_decision("/home/u", None, "k"),
            ThroughLink::Unshowable
        ));
    }

    #[test]
    fn a_drive_letter_differing_only_in_case_is_the_same_directory() {
        assert!(same_wire_directory("/c:/Users/u", "/C:/Users/u"));
        assert!(same_wire_directory("/C:/", "/c:/"));
        assert!(!same_wire_directory("/c:/Users/u", "/C:/users/u"));
        assert!(!same_wire_directory("/c:/a", "/d:/a"));
        assert!(!same_wire_directory("/a/b", "/A/b"));
    }

    #[test]
    fn a_windows_path_is_sent_with_the_drive_as_its_first_component() {
        assert_eq!(
            windows_wire_form("C:\\a\\b.txt").as_deref(),
            Some("/C:/a/b.txt")
        );
        assert_eq!(windows_wire_form("d:\\").as_deref(), Some("/d:/"));
        assert_eq!(windows_wire_form("C:").as_deref(), Some("/C:"));
        assert_eq!(windows_wire_form("C:/a").as_deref(), Some("/C:/a"));
        for refused in [
            "\\\\?\\C:\\a",
            "\\\\host\\share",
            "C:a",
            "a\\b",
            "",
            "1:\\a",
        ] {
            assert_eq!(windows_wire_form(refused), None, "{refused}");
        }
    }

    #[test]
    fn windows_permissions_come_from_the_read_only_attribute_and_the_extension() {
        use FtFileType::{Directory, Link, Regular, Symlink};
        use Writability::{ReadOnly, Writable};

        let plain = Path::new("a.txt");
        assert_eq!(windows_permissions(Regular, Writable, plain), 0o666);
        assert_eq!(windows_permissions(Regular, ReadOnly, plain), 0o444);
        assert_eq!(
            windows_permissions(Regular, Writable, Path::new("noext")),
            0o666
        );
        assert_eq!(
            windows_permissions(Regular, Writable, Path::new("run.EXE")),
            0o777
        );
        assert_eq!(
            windows_permissions(Regular, ReadOnly, Path::new("x.Bat")),
            0o555
        );
        assert_eq!(windows_permissions(Symlink, Writable, plain), 0o666);
        assert_eq!(
            windows_permissions(Link, ReadOnly, Path::new("a.cmd")),
            0o555
        );
        assert_eq!(windows_permissions(Directory, Writable, plain), 0o777);
        assert_eq!(windows_permissions(Directory, ReadOnly, plain), 0o555);
    }

    // Setuid, setgid and sticky are read from the mode rather than from a file
    // given them: a build sandbox (Nix's on Linux and on macOS) refuses or
    // drops setuid and setgid on files it creates.
    #[test]
    fn unix_permissions_keep_setuid_setgid_and_sticky_and_drop_the_file_type() {
        assert_eq!(unix_permissions(0o4751), 0o4751, "setuid");
        assert_eq!(unix_permissions(0o2751), 0o2751, "setgid");
        assert_eq!(unix_permissions(0o1777), 0o1777, "sticky");
        assert_eq!(unix_permissions(0o7777), 0o7777, "all three");
        assert_eq!(unix_permissions(0o751), 0o751, "none of them");
        assert_eq!(unix_permissions(0o10_4751), 0o4751, "a regular file");
        assert_eq!(unix_permissions(0o04_1777), 0o1777, "a directory");
        assert_eq!(unix_permissions(0o12_0777), 0o777, "a symlink");
        assert_eq!(unix_permissions(0o17_0000), 0, "only file-type bits");
    }

    #[test]
    fn only_exe_com_bat_and_cmd_are_directly_executable() {
        for yes in ["a.exe", "a.COM", "a.bAt", "dir/a.cmd"] {
            assert!(is_directly_executable(Path::new(yes)), "{yes}");
        }
        for no in ["a.ps1", "a.exe.txt", "exe", "a.", "a.sh"] {
            assert!(!is_directly_executable(Path::new(no)), "{no}");
        }
    }

    #[test]
    fn modification_times_are_nanoseconds_either_side_of_the_epoch() {
        use std::time::Duration;

        assert_eq!(nanos_since_epoch(UNIX_EPOCH), 0);
        assert_eq!(
            nanos_since_epoch(UNIX_EPOCH + Duration::new(3, 500)),
            3_000_000_500
        );
        assert_eq!(
            nanos_since_epoch(UNIX_EPOCH - Duration::from_secs(2)),
            -2_000_000_000
        );
    }

    #[test]
    fn symlink_targets_are_resolved_lexically_from_the_links_directory() {
        let link = Path::new("/h/dir/link");
        assert_eq!(
            symlink_destination(link, Path::new("a.txt")),
            Path::new("/h/dir/a.txt")
        );
        assert_eq!(
            symlink_destination(link, Path::new("../x/./y")),
            Path::new("/h/x/y")
        );
        assert_eq!(
            symlink_destination(link, Path::new("/abs/../t")),
            Path::new("/t")
        );
        assert_eq!(
            symlink_destination(link, Path::new("../../../..")),
            Path::new("/"),
            "a .. at the root stays there"
        );
    }

    // ── walking ─────────────────────────────────────────────────────────────

    #[test]
    #[cfg(unix)]
    fn a_tree_is_listed_depth_first_in_name_order_with_ids_and_parents() {
        let home = tempdir().expect("home");
        let top = home.path().join("t");
        fs::create_dir_all(top.join("b/c")).expect("dirs");
        fs::write(top.join("b/c/deep"), b"d").expect("file");
        fs::write(top.join("b/z"), b"zz").expect("file");
        fs::write(top.join("a"), b"aaa").expect("file");
        fs::create_dir(top.join("empty")).expect("dir");

        let listing = walk(&[&top]);

        assert_eq!(listing.completeness, Completeness::Complete);
        assert_eq!(names(&listing), ["t", "a", "b", "c", "deep", "z", "empty"]);
        let parents: Vec<Option<usize>> =
            listing.entries.iter().map(|entry| entry.parent).collect();
        assert_eq!(
            parents,
            [None, Some(0), Some(0), Some(2), Some(3), Some(2), Some(0)]
        );
        let sizes: Vec<u64> = listing.entries.iter().map(|entry| entry.size).collect();
        // A directory carries the size its filesystem reports for it, which
        // differs between filesystems (4096 on ext4, 0 on some others).
        let on_disk = |position: usize| {
            fs::symlink_metadata(&listing.entries[position].path)
                .expect("stat")
                .len()
        };
        assert_eq!(
            sizes,
            [on_disk(0), 3, on_disk(2), on_disk(3), 1, 2, on_disk(6)],
            "a directory's own st_size, a file's length"
        );
        assert!(listing.entries.iter().all(|entry| entry.spec == 0));
    }

    #[test]
    #[cfg(unix)]
    fn a_symlink_is_listed_not_followed_and_points_at_its_listed_target() {
        let home = tempdir().expect("home");
        let top = home.path().join("t");
        fs::create_dir_all(top.join("sub")).expect("dirs");
        fs::write(top.join("sub/in"), b"x").expect("file");
        fs::write(top.join("file"), b"abc").expect("file");
        std::os::unix::fs::symlink("file", top.join("rel")).expect("rel");
        std::os::unix::fs::symlink(top.join("file"), top.join("abs")).expect("abs");
        std::os::unix::fs::symlink("sub", top.join("dirlink")).expect("dirlink");
        std::os::unix::fs::symlink("nowhere", top.join("broken")).expect("broken");
        std::os::unix::fs::symlink("../outside", top.join("outside")).expect("outside");

        let listing = walk(&[&top]);

        assert_eq!(
            names(&listing),
            [
                "t", "abs", "broken", "dirlink", "file", "outside", "rel", "sub", "in"
            ],
            "nothing below dirlink is listed"
        );
        let target = |name: &str| {
            let at = names(&listing)
                .iter()
                .position(|n| n == name)
                .expect("listed");
            let entry = &listing.entries[at];
            (
                entry.kind,
                entry.link_target.map(|t| names(&listing)[t].clone()),
            )
        };
        assert_eq!(
            target("rel"),
            (FtFileType::Symlink, Some("file".to_owned()))
        );
        assert_eq!(
            target("abs"),
            (FtFileType::Symlink, Some("file".to_owned()))
        );
        assert_eq!(
            target("dirlink"),
            (FtFileType::Symlink, Some("sub".to_owned()))
        );
        assert_eq!(target("broken"), (FtFileType::Symlink, None));
        assert_eq!(target("outside"), (FtFileType::Symlink, None));
        let rel = listing
            .entries
            .iter()
            .find(|entry| entry.path.ends_with("rel"))
            .expect("rel");
        assert_eq!(rel.size, 4, "a symlink's size is its target's length");
    }

    #[test]
    #[cfg(unix)]
    fn a_requested_symlink_is_listed_as_a_symlink() {
        let home = tempdir().expect("home");
        let real = home.path().join("real");
        fs::create_dir(&real).expect("dir");
        fs::write(real.join("in"), b"x").expect("file");
        let link = home.path().join("link");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");

        let listing = walk(&[&link]);

        assert_eq!(names(&listing), ["link"]);
        assert_eq!(listing.entries[0].kind, FtFileType::Symlink);
    }

    #[test]
    #[cfg(unix)]
    fn a_second_name_for_a_file_is_a_hard_link_to_the_first_listed() {
        let home = tempdir().expect("home");
        let top = home.path().join("t");
        fs::create_dir(&top).expect("dir");
        fs::write(top.join("a"), b"x").expect("file");
        fs::hard_link(top.join("a"), top.join("b")).expect("link");
        fs::hard_link(top.join("a"), top.join("c")).expect("link");
        fs::write(top.join("lone"), b"y").expect("file");

        let listing = walk(&[&top]);

        let shape: Vec<(FtFileType, Option<usize>)> = listing
            .entries
            .iter()
            .map(|entry| (entry.kind, entry.link_target))
            .collect();
        assert_eq!(
            shape,
            [
                (FtFileType::Directory, None),
                (FtFileType::Regular, None),
                (FtFileType::Link, Some(1)),
                (FtFileType::Link, Some(1)),
                (FtFileType::Regular, None),
            ]
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_regular_file_requested_twice_is_not_a_link() {
        let home = tempdir().expect("home");
        let file = home.path().join("f");
        fs::write(&file, b"x").expect("file");

        let listing = walk(&[&file, &file]);

        assert_eq!(listing.entries.len(), 2);
        assert!(
            listing
                .entries
                .iter()
                .all(|entry| entry.kind == FtFileType::Regular),
            "a file with one name is never a hard link"
        );
        assert_eq!(listing.entries[1].spec, 1);
    }

    #[test]
    fn a_missing_requested_path_fails_its_request_and_the_rest_is_listed() {
        let home = tempdir().expect("home");
        let file = home.path().join("f");
        fs::write(&file, b"x").expect("file");
        let missing = home.path().join("missing");

        let listing = walk(&[&missing, &file, &missing]);

        assert_eq!(names(&listing), ["f"]);
        assert_eq!(listing.entries[0].spec, 1);
        assert_eq!(listing.failed, [0, 2], "in request order");
    }

    #[test]
    #[cfg(unix)]
    fn a_refused_path_is_not_listed_even_when_reached_by_the_walk() {
        let listing = walk(&[Path::new("/proc/self")]);

        assert!(listing.entries.is_empty());
        assert_eq!(listing.failed, [0]);
    }

    // ── looking at requests before asking ───────────────────────────────────

    #[cfg(unix)]
    fn look(home: &Path, name: &str) -> Option<ResolvedRequest> {
        let root = DestinationRoot::new(home).expect("an existing absolute directory");
        look_at_request(&FtName::Valid(name.to_owned()), Some(&root))
    }

    #[test]
    fn a_name_that_is_absent_or_invalid_has_nothing_to_show() {
        let home = tempdir().expect("home");
        let root = root_of(&home);

        assert_eq!(look_at_request(&FtName::Absent, Some(&root)), None);
        assert_eq!(look_at_request(&FtName::Invalid, Some(&root)), None);
    }

    #[test]
    #[cfg(unix)]
    fn each_kind_of_thing_is_named_by_its_resolved_wire_path() {
        // A home with no link in its own path: under one, every path is also
        // marked as reached through a link.
        let (_home, real) = real_home();
        fs::create_dir(real.join("d")).expect("dir");
        fs::write(real.join("f"), b"x").expect("file");
        std::os::unix::fs::symlink("f", real.join("l")).expect("symlink");
        nix::unistd::mkfifo(&real.join("p"), nix::sys::stat::Mode::S_IRWXU).expect("fifo");
        let base = real.to_str().expect("UTF-8").to_owned();

        for (name, tail, kind) in [
            ("~/d", "d", RequestedKind::Directory),
            ("f", "f", RequestedKind::File),
            ("~/l", "l", RequestedKind::Symlink),
            ("~/p", "p", RequestedKind::Other),
            ("~/gone", "gone", RequestedKind::Skipped),
        ] {
            assert_eq!(
                look(&real, name),
                Some(ResolvedRequest {
                    shown: format!("{base}/{tail}"),
                    kind,
                    parent: ShownParent::Direct,
                }),
                "{name}"
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_refused_name_is_shown_as_written_and_skipped() {
        let home = tempdir().expect("home");

        assert_eq!(
            look(home.path(), "/proc/self/mem"),
            Some(ResolvedRequest {
                shown: "/proc/self/mem".to_owned(),
                kind: RequestedKind::Skipped,
                parent: ShownParent::Direct,
            })
        );
    }

    /// A home directory whose own path has no symbolic link in it.
    #[cfg(unix)]
    fn real_home() -> (tempfile::TempDir, std::path::PathBuf) {
        let home = tempdir().expect("home");
        let real = fs::canonicalize(home.path()).expect("canonical home");
        (home, real)
    }

    #[test]
    #[cfg(unix)]
    fn a_parent_that_is_a_symlink_carries_the_canonical_path() {
        let (home, real) = real_home();
        fs::create_dir(real.join("secret")).expect("dir");
        fs::write(real.join("secret/key"), b"x").expect("file");
        std::os::unix::fs::symlink("secret", real.join("proj")).expect("symlink");
        let root = DestinationRoot::new(&real).expect("root");

        let found =
            look_at_request(&FtName::Valid("~/proj/key".to_owned()), Some(&root)).expect("looked");

        assert_eq!(found.shown, format!("{}/proj/key", real.display()));
        assert_eq!(found.kind, RequestedKind::File);
        assert_eq!(
            found.parent,
            ShownParent::Through(format!("{}/secret/key", real.display()))
        );
        drop(home);
    }

    #[test]
    #[cfg(unix)]
    fn a_plain_path_and_a_final_component_symlink_carry_no_canonical_path() {
        let (home, real) = real_home();
        fs::create_dir(real.join("d")).expect("dir");
        fs::write(real.join("d/f"), b"x").expect("file");
        std::os::unix::fs::symlink("d/f", real.join("l")).expect("symlink");
        let root = DestinationRoot::new(&real).expect("root");

        for (name, kind) in [
            ("~/d/f", RequestedKind::File),
            ("~/l", RequestedKind::Symlink),
        ] {
            let found =
                look_at_request(&FtName::Valid(name.to_owned()), Some(&root)).expect("looked");
            assert_eq!(found.kind, kind, "{name}");
            assert_eq!(found.parent, ShownParent::Direct, "{name}");
        }
        drop(home);
    }

    #[test]
    #[cfg(unix)]
    fn a_skipped_path_under_a_symlinked_parent_carries_no_canonical_path() {
        let (home, real) = real_home();
        fs::create_dir(real.join("secret")).expect("dir");
        std::os::unix::fs::symlink("secret", real.join("proj")).expect("symlink");
        let root = DestinationRoot::new(&real).expect("root");

        let found =
            look_at_request(&FtName::Valid("~/proj/gone".to_owned()), Some(&root)).expect("looked");

        assert_eq!(found.kind, RequestedKind::Skipped);
        assert_eq!(found.parent, ShownParent::Direct);
        drop(home);
    }

    #[test]
    #[cfg(unix)]
    fn a_request_resolves_as_shown_only_while_its_parent_leads_where_it_did() {
        let (home, real) = real_home();
        for dir in ["a", "b"] {
            fs::create_dir(real.join(dir)).expect("dir");
            fs::write(real.join(dir).join("key"), b"x").expect("file");
        }
        std::os::unix::fs::symlink("a", real.join("proj")).expect("symlink");
        let root = DestinationRoot::new(&real).expect("root");
        let name = FtName::Valid("~/proj/key".to_owned());
        let shown = look_at_request(&name, Some(&root)).expect("looked").parent;
        assert_eq!(
            shown,
            ShownParent::Through(format!("{}/a/key", real.display()))
        );

        assert!(resolve_request_as_shown(&name, Some(&root), &shown).is_ok());
        assert_eq!(
            resolve_request_as_shown(&name, Some(&root), &ShownParent::Direct),
            Err(FtError::PathRefused),
            "shown direct, now through a link"
        );

        fs::remove_file(real.join("proj")).expect("remove");
        std::os::unix::fs::symlink("b", real.join("proj")).expect("symlink");
        assert_eq!(
            resolve_request_as_shown(&name, Some(&root), &shown),
            Err(FtError::PathRefused),
            "the link now leads elsewhere"
        );

        fs::remove_file(real.join("proj")).expect("remove");
        fs::create_dir(real.join("proj")).expect("dir");
        fs::write(real.join("proj/key"), b"x").expect("file");
        assert_eq!(
            resolve_request_as_shown(&name, Some(&root), &shown),
            Err(FtError::PathRefused),
            "shown through a link, now a plain directory"
        );
        drop(home);
    }

    // Control characters cannot be in a Windows file name, so no such file can
    // be made there; the next test covers the same decision without one.
    #[test]
    #[cfg(unix)]
    fn a_name_too_long_to_show_escaped_is_too_long_to_show_even_when_it_exists() {
        let home = tempdir().expect("home");
        let component = "\x1b".repeat(200);
        let name = vec![component; 3].join("/");
        let on_disk = home.path().join(&name);
        fs::create_dir_all(on_disk.parent().expect("parent")).expect("dirs");
        fs::write(&on_disk, b"x").expect("file");

        let found = look_at_request(&FtName::Valid(name), Some(&root_of(&home))).expect("looked");

        assert_eq!(found.kind, RequestedKind::TooLongToShow);
    }

    #[test]
    fn a_name_too_long_to_show_escaped_is_too_long_to_show_whether_or_not_it_exists() {
        let home = tempdir().expect("home");
        // Each escape character is shown as eight bytes (`\u{001B}`), so three
        // components of 200 are 4800 shown bytes in 600 real ones.
        let escaped = vec!["\x1b".repeat(200); 3].join("/");
        let plain = vec!["a".repeat(200); 3].join("/");

        let long = look_at_request(&FtName::Valid(escaped), Some(&root_of(&home))).expect("looked");
        let same_length =
            look_at_request(&FtName::Valid(plain), Some(&root_of(&home))).expect("looked");

        assert_eq!(long.kind, RequestedKind::TooLongToShow);
        assert_eq!(
            same_length.kind,
            RequestedKind::Skipped,
            "as many bytes of plain text are shown in full, and are not there"
        );
    }

    #[test]
    fn a_verbatim_canonical_parent_is_the_directory_that_was_asked_for() {
        // `canonicalize` on Windows answers with a verbatim path; the parent
        // as the client named it has no such prefix.
        let canonical = windows_canonical_wire_form(r"\\?\C:\Users\u\proj").expect("a drive path");

        assert_eq!(canonical, "/C:/Users/u/proj");
        for lexical in ["/C:/Users/u/proj", "/c:/Users/u/proj"] {
            assert!(
                matches!(
                    link_decision(lexical, Some(&canonical), "k"),
                    ThroughLink::No
                ),
                "{lexical}"
            );
        }
        assert!(matches!(
            link_decision("/C:/Users/u/proj", Some("/C:/Users/u/real"), "k"),
            ThroughLink::To(_)
        ));
        assert_eq!(
            windows_wire_form(r"\\?\C:\Users\u\proj"),
            None,
            "a verbatim path itself has no wire form"
        );
    }

    #[test]
    fn the_debug_form_of_a_looked_at_request_names_no_path() {
        let request = ResolvedRequest {
            shown: "/secret/place".to_owned(),
            kind: RequestedKind::File,
            parent: ShownParent::Through("/hidden/place".to_owned()),
        };

        let text = format!("{request:?} {:?}", request.parent);
        assert!(!text.contains("secret") && !text.contains("hidden"));
    }

    /// `path` with every link resolved, spelled as a client would name it:
    /// without the verbatim prefix `canonicalize` gives on Windows, which has
    /// no wire form (a listed path without one is never sent).
    fn plain_canonical(path: &Path) -> PathBuf {
        let canonical = fs::canonicalize(path).expect("canonical");
        canonical
            .to_str()
            .and_then(|text| text.strip_prefix(r"\\?\"))
            .filter(|rest| windows_wire_form(rest).is_some())
            .map_or_else(|| canonical.clone(), PathBuf::from)
    }

    #[test]
    fn a_root_that_is_no_longer_what_it_was_shown_as_is_not_listed() {
        let home = tempdir().expect("home");
        let base = plain_canonical(home.path());
        let file = base.join("f");
        let dir = base.join("d");
        fs::write(&file, b"x").expect("file");
        fs::create_dir(&dir).expect("dir");
        let mut traversal = Traversal::new(ListingLimits::default());
        traversal.add_shown_root(
            0,
            file.clone(),
            RequestedKind::Directory,
            ShownParent::Direct,
        );
        traversal.add_shown_root(1, dir, RequestedKind::Directory, ShownParent::Direct);
        traversal.add_shown_root(2, file, RequestedKind::File, ShownParent::Direct);

        let mut budget = StepBudget::new(usize::MAX);
        assert_eq!(traversal.advance(&mut budget), Advance::Finished);
        let listing = traversal.finish();

        assert_eq!(listing.failed, [0], "a file shown as a directory");
        assert_eq!(names(&listing), ["d", "f"]);
    }

    #[test]
    #[cfg(unix)]
    fn a_root_whose_parent_was_retargeted_after_it_was_added_is_not_listed() {
        let home = tempdir().expect("home");
        let base = fs::canonicalize(home.path()).expect("canonical");
        for dir in ["real", "other"] {
            fs::create_dir(base.join(dir)).expect("dir");
            fs::write(base.join(dir).join("key"), b"x").expect("file");
        }
        std::os::unix::fs::symlink("real", base.join("proj")).expect("symlink");
        let shown = ShownParent::Through(format!("{}/real/key", base.display()));
        let mut traversal = Traversal::new(ListingLimits::default());
        traversal.add_shown_root(0, base.join("proj/key"), RequestedKind::File, shown.clone());
        traversal.add_shown_root(1, base.join("proj/key"), RequestedKind::File, shown);

        // Spend the budget on the first root, then retarget before the second.
        let mut one = StepBudget::new(1);
        assert_eq!(traversal.advance(&mut one), Advance::Yielded);
        fs::remove_file(base.join("proj")).expect("remove");
        std::os::unix::fs::symlink("other", base.join("proj")).expect("symlink");
        let mut rest = StepBudget::new(usize::MAX);
        assert_eq!(traversal.advance(&mut rest), Advance::Finished);
        let listing = traversal.finish();

        assert_eq!(
            listing.failed,
            [1],
            "only the root visited after the change"
        );
        assert_eq!(listing.entries.len(), 1);
    }

    #[test]
    #[cfg(unix)]
    fn a_fifo_cannot_be_sent_and_is_skipped_without_failing_the_walk() {
        let home = tempdir().expect("home");
        let top = home.path().join("t");
        fs::create_dir(&top).expect("dir");
        fs::write(top.join("a"), b"x").expect("file");
        nix::unistd::mkfifo(&top.join("pipe"), nix::sys::stat::Mode::S_IRWXU).expect("fifo");

        let listing = walk(&[&top]);

        assert_eq!(names(&listing), ["t", "a"]);
        assert_eq!(listing.completeness, Completeness::Complete);
    }

    // macOS's filesystem refuses a name that is not valid UTF-8 (EILSEQ), so
    // there is no such file to skip there.
    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn a_file_name_that_is_not_utf8_is_skipped() {
        use std::os::unix::ffi::OsStrExt;

        let home = tempdir().expect("home");
        let top = home.path().join("t");
        fs::create_dir(&top).expect("dir");
        fs::write(top.join(std::ffi::OsStr::from_bytes(b"bad\xff")), b"x").expect("file");
        fs::write(top.join("good"), b"x").expect("file");

        let listing = walk(&[&top]);

        assert_eq!(names(&listing), ["t", "good"]);
    }

    #[test]
    #[cfg(unix)]
    fn permissions_and_modification_time_are_read_from_the_file() {
        use std::os::unix::fs::PermissionsExt;
        use std::time::Duration;

        let home = tempdir().expect("home");
        let file = home.path().join("f");
        fs::write(&file, b"x").expect("file");
        // No setuid, setgid or sticky bit: a build sandbox refuses or drops
        // them on a file, and how they are read from a mode is tested on the
        // mode itself.
        fs::set_permissions(&file, fs::Permissions::from_mode(0o751)).expect("mode");
        let handle = fs::File::options().write(true).open(&file).expect("open");
        handle
            .set_modified(UNIX_EPOCH + Duration::new(1_700_000_000, 123))
            .expect("mtime");

        let listing = walk(&[&file]);

        assert_eq!(listing.entries[0].permissions, 0o751);
        assert_eq!(listing.entries[0].mtime, 1_700_000_000_000_000_123);
    }

    // ── caps ────────────────────────────────────────────────────────────────

    /// A directory `t` with `count` empty files.
    fn directory_of(home: &Path, count: usize) -> PathBuf {
        let top = home.join("t");
        fs::create_dir(&top).expect("dir");
        for n in 0..count {
            fs::write(top.join(format!("f{n:03}")), b"").expect("file");
        }
        top
    }

    #[test]
    fn the_entry_cap_stops_the_walk_one_past_it_and_not_at_it() {
        let home = tempdir().expect("home");
        let top = directory_of(home.path(), 9);
        let limits = |max_entries| ListingLimits { max_entries };

        let at = walk_with(limits(10), &[&top]);
        assert_eq!(at.entries.len(), 10);
        assert_eq!(at.completeness, Completeness::Complete, "10 fit in 10");

        let over = walk_with(limits(9), &[&top]);
        assert_eq!(over.completeness, Completeness::Truncated);
        assert_eq!(over.entries.len(), 9, "the cap's worth is listed");
        assert_eq!(names(&over)[0], "t", "what was gathered is kept");
    }

    #[test]
    fn the_entry_cap_holds_across_several_requested_paths() {
        let home = tempdir().expect("home");
        let top = directory_of(home.path(), 4);

        let listing = walk_with(ListingLimits { max_entries: 7 }, &[&top, &top]);

        assert_eq!(listing.completeness, Completeness::Truncated);
        assert_eq!(listing.entries.len(), 7);
        assert!(listing.failed.is_empty(), "a cap is not a missing path");
    }

    /// Walk `top` against a pane budget of `cap` bytes.
    fn walk_within(top: &Path, cap: u64) -> Listing {
        let mut traversal =
            Traversal::with_hold(ListingLimits::default(), ByteBudget::new(cap).hold());
        traversal.add_root(0, top.to_path_buf());
        let mut budget = StepBudget::new(usize::MAX);
        assert_eq!(traversal.advance(&mut budget), Advance::Finished);
        traversal.finish()
    }

    /// What the first `count` entries of `listing` are charged: each one's
    /// path bytes plus the fixed per-entry cost.
    fn charged(listing: &Listing, count: usize) -> u64 {
        listing
            .entries
            .iter()
            .take(count)
            .map(|entry| {
                u64::value_from(entry.path.as_os_str().len()).expect("fits") + entry_record_bytes()
            })
            .sum()
    }

    #[test]
    fn the_byte_budget_stops_the_walk_one_byte_past_it_and_not_at_it() {
        let home = tempdir().expect("home");
        let top = directory_of(home.path(), 3);
        // The directory and three files: four entries, each charged its path
        // bytes plus the record cost, and the three names' slots, which stay
        // charged until the directory is done.
        let all = charged(&walk(&[&top]), 4) + 3 * buffered_name_slot_bytes();

        let at = walk_within(&top, all);
        assert_eq!(at.entries.len(), 4);
        assert_eq!(at.completeness, Completeness::Complete);

        let over = walk_within(&top, all - 1);
        assert_eq!(over.completeness, Completeness::Truncated);
        assert_eq!(over.entries.len(), 3, "the last entry did not fit");
    }

    #[test]
    fn many_tiny_names_are_cut_by_the_record_cost_and_not_the_path_text() {
        let home = tempdir().expect("home");
        // As many files as keep the path text of the whole directory within
        // what three entries are charged, whatever the length of the
        // temporary directory's own path: a file's path is the directory's
        // plus a separator and a four-byte name. Ten at most, which every
        // short root reaches.
        let top_len = u64::value_from(home.path().join("t").as_os_str().len()).expect("fits");
        let file_len = top_len + 5;
        let room = (2 * file_len + 3 * entry_record_bytes()) / file_len;
        let count = usize::value_from(room.min(10)).expect("fits");
        assert!(
            count >= 4,
            "a root this long ({top_len}) leaves nothing to cut"
        );
        let top = directory_of(home.path(), count);
        let listed = walk(&[&top]);
        assert_eq!(listed.entries.len(), count + 1);
        let path_text: u64 = listed
            .entries
            .iter()
            .map(|entry| u64::value_from(entry.path.as_os_str().len()).expect("fits"))
            .sum();
        // A budget that holds three entries whole: the directory and two files.
        let three = charged(&listed, 3);
        assert!(
            path_text <= three,
            "the path text of all of them ({path_text}) fits in {three}, so only the records cut"
        );

        // Room besides for every name while it waits to be visited (its text
        // and slot): the budget does not run out on them, so the cut is the
        // fourth entry's record.
        let names = u64::value_from(count).expect("fits") * (4 + buffered_name_slot_bytes());
        let cut = walk_within(&top, three + names);

        assert_eq!(cut.completeness, Completeness::Truncated);
        assert_eq!(cut.entries.len(), 3);
    }

    #[test]
    fn names_buffered_by_the_walk_are_charged_and_a_failed_charge_cuts_the_directory() {
        let home = tempdir().expect("home");
        let top = home.path().join("t");
        fs::create_dir(&top).expect("dir");
        let names = 30_usize;
        for n in 0..names {
            fs::write(top.join(format!("a_name_of_twenty_{n:03}")), b"").expect("file");
        }
        // Room for the directory's own entry and three buffered names, and
        // for nothing else.
        let top_len = u64::value_from(top.as_os_str().len()).expect("fits");
        let name_cost = 20 + u64::value_from(std::mem::size_of::<OsString>()).expect("fits");
        let cap = top_len + entry_record_bytes() + 3 * name_cost + 8;
        let budget = ByteBudget::new(cap);
        let mut traversal = Traversal::with_hold(ListingLimits::default(), budget.hold());
        traversal.add_root(0, top);

        let mut most_buffered = 0_usize;
        let mut least_room = u64::MAX;
        loop {
            let mut one = StepBudget::new(1);
            let outcome = traversal.advance(&mut one);
            most_buffered = most_buffered.max(traversal.pending_names);
            least_room = least_room.min(budget.room());
            if outcome == Advance::Finished {
                break;
            }
        }
        let listing = traversal.finish();

        assert!(least_room < cap, "the names were taken from the budget");
        assert!(
            most_buffered <= 3,
            "{most_buffered} names were held, the budget has room for 3"
        );
        assert_eq!(listing.completeness, Completeness::Truncated);
        assert!(listing.entries.len() < names);
        drop(listing);
        assert_eq!(budget.room(), cap, "everything was given back");
    }

    #[test]
    fn a_walk_that_ends_gives_back_the_names_it_never_visited() {
        let home = tempdir().expect("home");
        let top = directory_of(home.path(), 20);
        let budget = ByteBudget::new(MAX_FT_LISTING_MEMORY_BYTES);
        let mut traversal = Traversal::with_hold(ListingLimits { max_entries: 5 }, budget.hold());
        traversal.add_root(0, top);
        let mut steps = StepBudget::new(usize::MAX);
        assert_eq!(traversal.advance(&mut steps), Advance::Finished);

        let listing = traversal.finish();

        assert_eq!(listing.completeness, Completeness::Truncated);
        assert_eq!(
            listing.hold.held(),
            charged(&listing, listing.entries.len()),
            "only the listed entries are held, no buffered name"
        );
    }

    /// Make the read of the directory `path` fail after `good` reads succeed,
    /// for the walks this test thread starts.
    fn inject_read_fault(path: &Path, good: usize) {
        READ_FAULTS.with(|faults| {
            faults.borrow_mut().insert(path.to_path_buf(), good);
        });
    }

    #[test]
    fn a_requested_directory_whose_reading_fails_after_names_were_read_fails_its_request() {
        let home = tempdir().expect("home");
        let broken = home.path().join("broken");
        fs::create_dir_all(broken.join("sub")).expect("dirs");
        fs::write(broken.join("a.txt"), b"a").expect("file");
        let fine = home.path().join("fine");
        fs::create_dir(&fine).expect("dir");
        fs::write(fine.join("b.txt"), b"b").expect("file");
        // The file and the subdirectory are read, and are held as names the
        // walk has not visited, before the third read fails.
        inject_read_fault(&broken, 2);

        let mut traversal = Traversal::new(ListingLimits::default());
        traversal.add_root(0, broken);
        traversal.add_root(1, fine);
        let mut budget = StepBudget::new(usize::MAX);
        assert_eq!(traversal.advance(&mut budget), Advance::Finished);
        assert_eq!(traversal.pending_names, 0, "the names it held went back");
        let listing = traversal.finish();

        assert_eq!(listing.failed, [0], "the request whose reading failed");
        assert_eq!(
            names(&listing),
            ["fine", "b.txt"],
            "nothing of it is listed"
        );
        assert_eq!(
            listing.hold.held(),
            charged(&listing, listing.entries.len()),
            "what it was charged went back"
        );
        assert_eq!(listing.completeness, Completeness::Complete);
    }

    #[test]
    fn a_nested_directory_whose_reading_fails_stays_silent() {
        let home = tempdir().expect("home");
        let top = home.path().join("top");
        let nested = top.join("nested");
        fs::create_dir_all(&nested).expect("dirs");
        fs::write(top.join("a.txt"), b"a").expect("file");
        fs::write(nested.join("inner.txt"), b"i").expect("file");
        inject_read_fault(&nested, 0);

        let listing = walk(&[&top]);

        assert!(listing.failed.is_empty(), "the request still succeeds");
        let listed = names(&listing);
        assert!(listed.contains(&"a.txt".to_owned()), "{listed:?}");
        assert!(listed.contains(&"nested".to_owned()), "{listed:?}");
        assert_eq!(
            listing.hold.held(),
            charged(&listing, listing.entries.len())
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_requested_directory_that_cannot_be_read_fails_and_an_empty_one_lists() {
        use std::os::unix::fs::PermissionsExt;

        let home = tempdir().expect("home");
        let locked = home.path().join("locked");
        let empty = home.path().join("empty");
        fs::create_dir(&locked).expect("dir");
        fs::create_dir(&empty).expect("dir");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("mode");
        // A directory that is readable whatever its mode is not one this can
        // test with (the superuser).
        let unreadable = fs::read_dir(&locked).is_err();

        let listing = walk(&[&locked, &empty]);

        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).expect("restore");
        if !unreadable {
            return;
        }
        assert_eq!(listing.failed, [0], "the unreadable root fails its request");
        assert_eq!(names(&listing), ["empty"]);
        assert_eq!(listing.completeness, Completeness::Complete);
    }

    #[test]
    #[cfg(unix)]
    fn an_unreadable_directory_inside_a_requested_one_is_listed_in_silence() {
        use std::os::unix::fs::PermissionsExt;

        let home = tempdir().expect("home");
        let top = home.path().join("t");
        let locked = top.join("locked");
        fs::create_dir_all(&locked).expect("dirs");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("mode");

        let listing = walk(&[&top]);

        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).expect("restore");
        assert!(listing.failed.is_empty(), "kitty says nothing of it");
        assert_eq!(names(&listing), ["t", "locked"]);
        assert_eq!(listing.completeness, Completeness::Complete);
    }

    #[test]
    fn a_dropped_listing_gives_its_path_text_back_to_the_budget() {
        let home = tempdir().expect("home");
        let top = directory_of(home.path(), 3);
        let budget = ByteBudget::new(MAX_FT_LISTING_MEMORY_BYTES);
        let mut traversal = Traversal::with_hold(ListingLimits::default(), budget.hold());
        traversal.add_root(0, top);
        let mut steps = StepBudget::new(usize::MAX);
        assert_eq!(traversal.advance(&mut steps), Advance::Finished);

        let listing = traversal.finish();
        assert!(
            budget.room() < MAX_FT_LISTING_MEMORY_BYTES,
            "the text is held"
        );
        drop(listing);
        assert_eq!(budget.room(), MAX_FT_LISTING_MEMORY_BYTES);
    }

    #[test]
    fn a_walk_gives_the_thread_back_after_its_budget_of_calls() {
        let home = tempdir().expect("home");
        let top = directory_of(home.path(), 100);
        let mut traversal = Traversal::new(ListingLimits::default());
        traversal.add_root(0, top);

        let mut yields = 0_usize;
        let mut most_per_call = 0_usize;
        loop {
            let before = traversal.entries.len() + traversal.pending_names;
            let mut budget = StepBudget::new(10);
            let outcome = traversal.advance(&mut budget);
            let progress = (traversal.entries.len() + traversal.pending_names).abs_diff(before);
            most_per_call = most_per_call.max(progress);
            match outcome {
                Advance::Yielded => yields += 1,
                Advance::Finished => break,
            }
            assert!(yields < 1000, "never ends");
        }

        // 100 names read and 101 entries looked at: about 200 calls in tens.
        assert!(yields >= 19, "{yields} yields");
        assert!(
            most_per_call <= 12,
            "one call made {most_per_call} steps of progress"
        );
        assert_eq!(traversal.finish().entries.len(), 101);
    }

    // ── finding what a request names ────────────────────────────────────────

    #[test]
    #[cfg(unix)]
    fn a_listed_path_is_found_by_its_wire_path_and_nothing_else_is() {
        let home = tempdir().expect("home");
        let top = home.path().join("top");
        fs::create_dir_all(top.join("sub")).expect("dirs");
        fs::write(top.join("a"), b"a").expect("file");
        fs::write(top.join("sub/b"), b"b").expect("file");
        fs::write(home.path().join("outside"), b"x").expect("file");
        let listing = walk(&[&top]);
        let wire = |tail: &str| format!("{}{tail}", top.display());

        let (position, entry) = listing.find(&wire("/sub/b")).expect("a listed file");
        assert_eq!(entry.path, top.join("sub/b"));
        assert_eq!(listing.entries[position].path, entry.path);
        assert!(listing.find(&wire("")).is_some(), "the directory itself");
        assert!(
            listing.find(&wire("//sub/./b")).is_some(),
            "an equivalent spelling of a listed path"
        );

        for missing in [
            wire("/missing"),
            wire("/sub/../../outside"),
            format!("{}/outside", home.path().display()),
            "sub/b".to_owned(),
            String::new(),
            "/".to_owned(),
        ] {
            assert!(listing.find(&missing).is_none(), "{missing}");
        }
        assert!(Listing::default().find("/a").is_none(), "an empty listing");
    }

    #[test]
    #[cfg(unix)]
    fn a_listed_entry_remembers_the_object_it_was() {
        use std::os::unix::fs::MetadataExt;

        let home = tempdir().expect("home");
        fs::write(home.path().join("a"), b"a").expect("file");
        let listing = walk(&[&home.path().join("a")]);

        let metadata = fs::symlink_metadata(home.path().join("a")).expect("lstat");
        assert_eq!(
            listing.entries[0].identity,
            FileIdentity::of(&metadata),
            "device {} inode {}",
            metadata.dev(),
            metadata.ino()
        );
    }
}
