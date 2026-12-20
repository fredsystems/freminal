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
use super::super::host_fs::is_refused_kitty_path;
#[cfg(any(windows, test))]
use super::fs_write::windows_native_name_refused;
use super::fs_write::{DestinationRoot, lexical_target};

/// The most entries one listing holds. Every entry is kept in memory until the
/// listing has been sent, so the walk stops here; a walk that would go past it
/// ends the listing with an error.
pub const MAX_FT_LISTING_ENTRIES: usize = 100_000;

/// The most bytes of path text one listing holds. An entry's path can be 4096
/// bytes, so the entry cap alone would allow hundreds of megabytes.
pub const MAX_FT_LISTING_BYTES: usize = 64 * 1024 * 1024;

/// About how many filesystem calls one pump of a listing makes before it gives
/// the thread back. A call on a slow or network filesystem can block, so the
/// work between two yields is bounded by calls, not by output bytes.
pub const FT_LISTING_STEPS_PER_PUMP: usize = 512;

/// The caps a listing is held to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListingLimits {
    /// The most entries.
    pub max_entries: usize,
    /// The most bytes of path text across all entries.
    pub max_path_bytes: usize,
}

impl Default for ListingLimits {
    fn default() -> Self {
        Self {
            max_entries: MAX_FT_LISTING_ENTRIES,
            max_path_bytes: MAX_FT_LISTING_BYTES,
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
    let home = root.map_or_else(|| Path::new(""), |root| root.home.as_path());
    let path = lexical_target(text, home)?;
    if !path.is_absolute() || is_refused_kitty_path(&path) || resolves_to_refused(&path) {
        return Err(FtError::PathRefused);
    }
    Ok(path)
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
}

impl std::fmt::Debug for ResolvedRequest {
    /// The kind only: `shown` is a local path.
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
    if ShownPath::new(&found.shown).fit() == PathFit::Cut {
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
    };
    let Ok(path) = resolve_request(name, root) else {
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
    Some(ResolvedRequest { shown, kind })
}

/// Whether the directory part of `path`, with symlinks resolved, puts the
/// final component under a refused prefix: `/tmp/link/self` where `link` is a
/// symlink to `/proc`.
///
/// The final component is not resolved: a symlink there is listed as a
/// symlink and never followed. A parent that does not exist is not refused;
/// the walk will find nothing there.
#[cfg(unix)]
fn resolves_to_refused(path: &Path) -> bool {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    fs::canonicalize(parent).is_ok_and(|canonical| is_refused_kitty_path(&canonical.join(name)))
}

/// The refused prefixes only exist on unix.
#[cfg(not(unix))]
const fn resolves_to_refused(_path: &Path) -> bool {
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

/// The permission bits of `metadata`: the low twelve bits of the mode,
/// setuid, setgid and sticky included.
#[cfg(unix)]
fn permission_bits(metadata: &Metadata, _kind: FtFileType, _path: &Path) -> u32 {
    use std::os::unix::fs::MetadataExt;

    metadata.mode() & 0o7777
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

/// A directory being walked.
struct Frame {
    /// The position of the directory's own entry.
    directory: usize,
    /// Which requested path the directory belongs to.
    spec: usize,
    path: PathBuf,
    /// The open directory, while its names are still being read.
    reader: Option<ReadDir>,
    /// The names found so far; sorted once the directory has been read, so the
    /// order of a listing does not depend on the filesystem.
    names: Vec<OsString>,
    /// Whether `names` is everything the directory holds.
    coverage: NamesRead,
    /// The next name to visit.
    next: usize,
}

/// A resumable, bounded, depth-first walk of the requested paths.
pub struct Traversal {
    limits: ListingLimits,
    /// Requested paths not yet started, in request order, with the kind each
    /// was shown to the user as (`None` when nothing was shown).
    roots: VecDeque<(usize, PathBuf, Option<RequestedKind>)>,
    /// The directories being walked, outermost first.
    stack: Vec<Frame>,
    entries: Vec<ListedEntry>,
    /// Bytes of path text in `entries`.
    path_bytes: usize,
    /// Names read from directories and not yet visited. They count against the
    /// entry cap before they are entries, so a huge directory is refused as it
    /// is read instead of after it has all been held.
    pending_names: usize,
    failed: Vec<usize>,
    hard_links: HardLinks,
    completeness: Completeness,
}

impl Traversal {
    /// A walk with nothing to walk yet, held to `limits`.
    #[must_use]
    pub fn new(limits: ListingLimits) -> Self {
        Self {
            limits,
            roots: VecDeque::new(),
            stack: Vec::new(),
            entries: Vec::new(),
            path_bytes: 0,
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
    /// but only if it is still `shown`, the kind the user was told it was when
    /// asked: a path that has become something else is not listed.
    pub fn add_shown_root(&mut self, spec: usize, path: PathBuf, shown: RequestedKind) {
        self.roots.push_back((spec, path, Some(shown)));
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
        self.stack.clear();
        self.roots.clear();
        self.pending_names = 0;
        Advance::Finished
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
                }
                Some(Ok(found)) => {
                    if self.entries.len().saturating_add(self.pending_names)
                        >= self.limits.max_entries
                    {
                        // No room for another entry: list the names already
                        // held, then end the walk.
                        frame.reader = None;
                        frame.names.sort_unstable();
                        frame.coverage = NamesRead::Cut;
                        return;
                    }
                    frame.names.push(found.file_name());
                    self.pending_names += 1;
                }
            }
            return;
        }
        let Some(name) = frame.names.get(frame.next) else {
            if frame.coverage == NamesRead::Cut {
                self.completeness = Completeness::Truncated;
            }
            self.stack.pop();
            return;
        };
        let child = frame.path.join(name);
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
        if is_refused_kitty_path(&path) {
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
        let reader = if kind == FtFileType::Directory {
            budget.spend();
            fs::read_dir(&path)
                .inspect_err(|error| {
                    tracing::debug!(
                        "OSC 5113 listing: open directory failed: {:?}",
                        error.kind()
                    );
                })
                .ok()
        } else {
            None
        };
        self.path_bytes += path.as_os_str().len();
        if let Some(reader) = reader {
            self.stack.push(Frame {
                directory: index,
                spec,
                path: path.clone(),
                reader: Some(reader),
                names: Vec::new(),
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

    /// Check that an entry for `path` fits the caps, and stop the walk when it
    /// does not.
    fn admit(&mut self, path: &Path) -> Result<(), Skip> {
        let bytes = self.path_bytes.saturating_add(path.as_os_str().len());
        if self.entries.len() >= self.limits.max_entries || bytes > self.limits.max_path_bytes {
            self.completeness = Completeness::Truncated;
            return Err(Skip::Capped);
        }
        Ok(())
    }

    /// End the walk and hand over the listing, with every symlink matched to
    /// the entry it points at.
    #[must_use]
    pub fn finish(mut self) -> Listing {
        link_symlink_targets(&mut self.entries);
        self.failed.sort_unstable();
        self.failed.dedup();
        tracing::debug!(
            "OSC 5113 listing: {} entries, {} failed requests, {} path bytes",
            self.entries.len(),
            self.failed.len(),
            self.path_bytes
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

        let link = home.path().join("p");
        std::os::unix::fs::symlink("/proc", &link).expect("symlink");
        assert_eq!(
            resolve_request(&FtName::Valid("~/p/self".to_owned()), Some(&root)),
            Err(FtError::PathRefused),
            "a directory that is a symlink to /proc"
        );
        assert_eq!(
            resolve_request(&FtName::Valid("~/p".to_owned()), Some(&root)),
            Ok(link),
            "the symlink itself is listed as a symlink, never followed"
        );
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
            ("C:", "/C:"),
        ] {
            assert_eq!(
                windows_link_wire_form(local).as_deref(),
                Some(wire),
                "{local}"
            );
        }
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
    fn look(home: &tempfile::TempDir, name: &str) -> Option<ResolvedRequest> {
        look_at_request(&FtName::Valid(name.to_owned()), Some(&root_of(home)))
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
        let home = tempdir().expect("home");
        fs::create_dir(home.path().join("d")).expect("dir");
        fs::write(home.path().join("f"), b"x").expect("file");
        std::os::unix::fs::symlink("f", home.path().join("l")).expect("symlink");
        nix::unistd::mkfifo(&home.path().join("p"), nix::sys::stat::Mode::S_IRWXU).expect("fifo");
        let base = home.path().to_str().expect("UTF-8").to_owned();

        for (name, tail, kind) in [
            ("~/d", "d", RequestedKind::Directory),
            ("f", "f", RequestedKind::File),
            ("~/l", "l", RequestedKind::Symlink),
            ("~/p", "p", RequestedKind::Other),
            ("~/gone", "gone", RequestedKind::Skipped),
        ] {
            assert_eq!(
                look(&home, name),
                Some(ResolvedRequest {
                    shown: format!("{base}/{tail}"),
                    kind,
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
            look(&home, "/proc/self/mem"),
            Some(ResolvedRequest {
                shown: "/proc/self/mem".to_owned(),
                kind: RequestedKind::Skipped,
            })
        );
    }

    #[test]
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
    fn the_debug_form_of_a_looked_at_request_names_no_path() {
        let request = ResolvedRequest {
            shown: "/secret/place".to_owned(),
            kind: RequestedKind::File,
        };

        assert!(!format!("{request:?}").contains("secret"));
    }

    #[test]
    fn a_root_that_is_no_longer_what_it_was_shown_as_is_not_listed() {
        let home = tempdir().expect("home");
        let file = home.path().join("f");
        let dir = home.path().join("d");
        fs::write(&file, b"x").expect("file");
        fs::create_dir(&dir).expect("dir");
        let mut traversal = Traversal::new(ListingLimits::default());
        traversal.add_shown_root(0, file.clone(), RequestedKind::Directory);
        traversal.add_shown_root(1, dir, RequestedKind::Directory);
        traversal.add_shown_root(2, file, RequestedKind::File);

        let mut budget = StepBudget::new(usize::MAX);
        assert_eq!(traversal.advance(&mut budget), Advance::Finished);
        let listing = traversal.finish();

        assert_eq!(listing.failed, [0], "a file shown as a directory");
        assert_eq!(names(&listing), ["d", "f"]);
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

    #[test]
    #[cfg(unix)]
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
        fs::set_permissions(&file, fs::Permissions::from_mode(0o4751)).expect("mode");
        let handle = fs::File::options().write(true).open(&file).expect("open");
        handle
            .set_modified(UNIX_EPOCH + Duration::new(1_700_000_000, 123))
            .expect("mtime");

        let listing = walk(&[&file]);

        assert_eq!(listing.entries[0].permissions, 0o4751, "setuid is read");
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
        let limits = |max_entries| ListingLimits {
            max_entries,
            ..ListingLimits::default()
        };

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

        let listing = walk_with(
            ListingLimits {
                max_entries: 7,
                ..ListingLimits::default()
            },
            &[&top, &top],
        );

        assert_eq!(listing.completeness, Completeness::Truncated);
        assert_eq!(listing.entries.len(), 7);
        assert!(listing.failed.is_empty(), "a cap is not a missing path");
    }

    #[test]
    fn the_path_byte_cap_stops_the_walk_one_byte_past_it_and_not_at_it() {
        let home = tempdir().expect("home");
        let top = directory_of(home.path(), 3);
        let all: usize = walk(&[&top])
            .entries
            .iter()
            .map(|entry| entry.path.as_os_str().len())
            .sum();
        let limits = |max_path_bytes| ListingLimits {
            max_path_bytes,
            ..ListingLimits::default()
        };

        let at = walk_with(limits(all), &[&top]);
        assert_eq!(at.entries.len(), 4);
        assert_eq!(at.completeness, Completeness::Complete);

        let over = walk_with(limits(all - 1), &[&top]);
        assert_eq!(over.completeness, Completeness::Truncated);
        assert_eq!(over.entries.len(), 3, "the last entry did not fit");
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
