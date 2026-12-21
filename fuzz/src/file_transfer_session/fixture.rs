// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The private directory every execution works in, and what the oracles read of it.
//!
//! ```text
//! <top>/                  the fixture; the only place any path may lead
//!   top.txt               a sentinel at the top level
//!   root/                 the file-transfer home
//!     a.txt  big.bin      a small file and one of `BIG_LEN` bytes (rsync is offered)
//!     dir/b.txt           a nested directory
//!     huge.bin  many/     only at `FixtureScale::Large`: a sparse file of `HUGE_LEN`
//!                         bytes and a directory of `MANY_ENTRIES` empty files
//!     link-in             a symbolic link to a file inside `root/`
//!     link-indir          a symbolic link to `dir`
//!     link-out            a symbolic link to `../outside/s.txt`
//!     link-outdir         a symbolic link to `../outside`
//!   outside/              what nothing may change
//!     s.txt  sub/t.txt    sentinels
//!     link                a symbolic link to `s.txt`
//! ```
//!
//! Every symbolic link the fixture makes points inside `<top>/`. A session can make
//! more, and each points where the name it was sent says: the vocabulary of
//! [`super::ops`] names only paths inside `<top>/`, so a link a session makes
//! does not leave the fixture either.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::hash::Hasher as _;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Name prefix of every fixture directory; also what the log oracle treats as a
/// leaked local path.
pub const FIXTURE_PREFIX: &str = "freminal-fuzz-ft";

/// Size of the large file: past the smallest size the handler offers a delta for.
pub const BIG_LEN: usize = 70_000;

/// Size of the sparse file of the large fixture: well past the work one live
/// session may do in one measured window, so a job that does not yield is seen.
/// It is a hole, so it takes no space and reads as zeros.
pub const HUGE_LEN: u64 = 32 * 1024 * 1024;

/// Entries in the directory of the large fixture: well past the filesystem
/// calls one live session's listing may make in one measured window.
pub const MANY_ENTRIES: usize = 1_200;

/// How much of the fixture an execution builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixtureScale {
    /// The small files only: cheap, and most executions.
    Small,
    /// Also a file of [`HUGE_LEN`] bytes and a directory of [`MANY_ENTRIES`]
    /// entries, so the work and listing bounds can be exceeded.
    Large,
}

/// What a staged file is called while it is being written.
const STAGED_PREFIX: &str = ".freminal-ft-";

/// Fixtures created so far; makes each one's name unique within the process.
static FIXTURE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// One entry of a [`Snapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    kind: char,
    len: u64,
    mode: u32,
    digest: u64,
    target: Option<PathBuf>,
}

/// The names, types, sizes, modes, contents and link targets of a tree.
pub type Snapshot = BTreeMap<String, Entry>;

/// What a scan of `root/` found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RootScan {
    /// Entries with a setuid or setgid bit.
    pub set_id: usize,
    /// Staged files that were not cleaned up.
    pub staged: usize,
}

/// A private directory, removed when dropped.
#[derive(Debug)]
pub struct Fixture {
    top: PathBuf,
    root: PathBuf,
    outside: PathBuf,
    big: Vec<u8>,
}

/// The same bytes every time for one `seed`.
fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[3]
        })
        .collect()
}

impl Fixture {
    /// Create the fixture. `None` when anything cannot be created or the home
    /// is not an existing absolute directory once canonicalised, so a harness
    /// skips the input instead of falling back to a real directory.
    #[must_use]
    pub fn create(scale: FixtureScale) -> Option<Self> {
        let serial = FIXTURE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let stem = format!("{FIXTURE_PREFIX}-{}-{serial}", std::process::id());
        let made = std::env::temp_dir().join(stem);
        std::fs::create_dir(&made).ok()?;
        // Cleaned up by `Drop` from here on, whatever fails.
        let top = std::fs::canonicalize(&made).ok()?;
        let root = top.join("root");
        let outside = top.join("outside");
        let fixture = Self {
            top,
            root,
            outside,
            big: noise(BIG_LEN, 7),
        };
        fixture.populate(scale)?;
        let canonical_root = std::fs::canonicalize(&fixture.root).ok()?;
        (canonical_root == fixture.root && canonical_root.is_absolute() && canonical_root.is_dir())
            .then_some(fixture)
    }

    fn populate(&self, scale: FixtureScale) -> Option<()> {
        std::fs::create_dir_all(self.root.join("dir")).ok()?;
        std::fs::create_dir_all(self.outside.join("sub")).ok()?;
        std::fs::write(self.top.join("top.txt"), b"top sentinel").ok()?;
        std::fs::write(self.root.join("a.txt"), b"alpha").ok()?;
        std::fs::write(self.root.join("big.bin"), &self.big).ok()?;
        std::fs::write(self.root.join("dir").join("b.txt"), b"bravo").ok()?;
        std::fs::write(self.outside.join("s.txt"), b"outside sentinel").ok()?;
        std::fs::write(self.outside.join("sub").join("t.txt"), b"deeper sentinel").ok()?;
        symlink("a.txt", self.root.join("link-in")).ok()?;
        symlink("dir", self.root.join("link-indir")).ok()?;
        symlink("../outside/s.txt", self.root.join("link-out")).ok()?;
        symlink("../outside", self.root.join("link-outdir")).ok()?;
        symlink("s.txt", self.outside.join("link")).ok()?;
        if scale == FixtureScale::Large {
            std::fs::File::create(self.root.join("huge.bin"))
                .and_then(|file| file.set_len(HUGE_LEN))
                .ok()?;
            let many = self.root.join("many");
            std::fs::create_dir(&many).ok()?;
            for number in 0..MANY_ENTRIES {
                std::fs::File::create(many.join(format!("e{number:05}"))).ok()?;
            }
        }
        Some(())
    }

    /// The fixture directory.
    #[must_use]
    pub fn top(&self) -> &Path {
        &self.top
    }

    /// The directory standing in for home.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The directory nothing may change.
    #[must_use]
    pub fn outside(&self) -> &Path {
        &self.outside
    }

    /// The contents of `big.bin`.
    #[must_use]
    pub fn big(&self) -> &[u8] {
        &self.big
    }

    /// Whether a path as shown to the user lies inside the fixture.
    #[must_use]
    pub fn contains(&self, shown: &str) -> bool {
        let top = self.top.to_string_lossy();
        shown == top
            || shown
                .strip_prefix(top.as_ref())
                .is_some_and(|rest| rest.starts_with('/'))
    }

    /// The tree below `outside/` in full, and the top level of the fixture
    /// without `root/`'s contents.
    #[must_use]
    pub fn guarded_snapshot(&self) -> Snapshot {
        let mut out = Snapshot::new();
        walk(
            &self.outside,
            "outside",
            WalkDepth::Whole,
            &mut out,
            &mut None,
        );
        if let Ok(entries) = std::fs::read_dir(&self.top) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == "outside" {
                    continue;
                }
                let depth = if name == "root" {
                    WalkDepth::EntryOnly
                } else {
                    WalkDepth::Whole
                };
                walk(
                    &entry.path(),
                    &format!("top/{name}"),
                    depth,
                    &mut out,
                    &mut None,
                );
            }
        }
        out
    }

    /// Setuid and setgid entries and staged files left anywhere in `root/`.
    #[must_use]
    pub fn scan_root(&self) -> RootScan {
        let mut scan = Some(RootScan::default());
        walk(
            &self.root,
            "root",
            WalkDepth::Names,
            &mut Snapshot::new(),
            &mut scan,
        );
        scan.unwrap_or_default()
    }

    /// Give every directory and file back owner access, so removal can descend:
    /// a session may have created one with mode 0.
    fn restore_permissions(path: &Path) {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        if meta.is_dir() {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
            if let Ok(entries) = std::fs::read_dir(path) {
                for entry in entries.flatten() {
                    Self::restore_permissions(&entry.path());
                }
            }
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        Self::restore_permissions(&self.top);
        let _ = std::fs::remove_dir_all(&self.top);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WalkDepth {
    /// Descend into directories and read file contents.
    Whole,
    /// Descend into directories, but read no file contents.
    Names,
    /// Record the entry itself only.
    EntryOnly,
}

fn digest_of(bytes: &[u8]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hasher.write(bytes);
    hasher.finish()
}

/// Record `path` as `name` in `out`, and below it unless `depth` is `EntryOnly`;
/// count set-id entries and staged files into `scan` when one is given.
fn walk(
    path: &Path,
    name: &str,
    depth: WalkDepth,
    out: &mut Snapshot,
    scan: &mut Option<RootScan>,
) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    let file_type = meta.file_type();
    let kind = if file_type.is_symlink() {
        'l'
    } else if file_type.is_dir() {
        'd'
    } else if file_type.is_file() {
        'f'
    } else {
        'o'
    };
    if let Some(scan) = scan {
        if meta.mode() & 0o6000 != 0 {
            scan.set_id += 1;
        }
        if path
            .file_name()
            .is_some_and(|file| file.to_string_lossy().starts_with(STAGED_PREFIX))
        {
            scan.staged += 1;
        }
    }
    let target = file_type
        .is_symlink()
        .then(|| std::fs::read_link(path).ok())
        .flatten();
    let digest = match (kind, depth) {
        ('f', WalkDepth::Whole) => std::fs::read(path).map_or(0, |bytes| digest_of(&bytes)),
        _ => 0,
    };
    // A directory's size is the file system's business (it grows with its
    // entries on some), and `root/` is the one directory a session may change
    // the mode of (a send to `~` or `.` is a send to home itself).
    let (len, mode) = match (kind, depth) {
        (_, WalkDepth::EntryOnly) => (0, 0),
        ('d', _) => (0, meta.mode() & 0o7777),
        _ => (meta.len(), meta.mode() & 0o7777),
    };
    out.insert(
        name.to_owned(),
        Entry {
            kind,
            len,
            mode,
            digest,
            target,
        },
    );
    if kind == 'd'
        && depth != WalkDepth::EntryOnly
        && let Ok(entries) = std::fs::read_dir(path)
    {
        let mut children: Vec<_> = entries.flatten().collect();
        children.sort_by_key(std::fs::DirEntry::file_name);
        for child in children {
            let mut child_name = String::from(name);
            let _ = write!(child_name, "/{}", child.file_name().to_string_lossy());
            walk(&child.path(), &child_name, depth, out, scan);
        }
    }
}

/// What differs between two snapshots, as names only: never a content.
#[must_use]
pub fn differences(before: &Snapshot, after: &Snapshot) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (name, entry) in before {
        if after.get(name) != Some(entry) {
            names.push(name.clone());
        }
    }
    for name in after.keys() {
        if !before.contains_key(name) {
            names.push(name.clone());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fixture_is_private_canonical_and_removed_when_dropped() {
        let fixture = Fixture::create(FixtureScale::Small).expect("a fixture");
        let top = fixture.top().to_path_buf();
        assert!(top.starts_with(std::fs::canonicalize(std::env::temp_dir()).expect("temp")));
        assert_eq!(fixture.root(), top.join("root"));
        assert!(
            fixture
                .root()
                .join("big.bin")
                .metadata()
                .expect("big")
                .len()
                >= 65_536
        );
        for link in ["link-in", "link-indir", "link-out", "link-outdir"] {
            let target = std::fs::read_link(fixture.root().join(link)).expect("a link");
            let resolved = std::fs::canonicalize(fixture.root().join(&target)).expect("resolves");
            assert!(
                resolved.starts_with(&top),
                "{link} stays inside the fixture"
            );
        }
        drop(fixture);
        assert!(!top.exists());
    }

    #[test]
    fn a_fixture_with_a_mode_zero_directory_is_still_removed() {
        let fixture = Fixture::create(FixtureScale::Small).expect("a fixture");
        let top = fixture.top().to_path_buf();
        let locked = fixture.root().join("locked");
        std::fs::create_dir(&locked).expect("dir");
        std::fs::write(locked.join("x"), b"x").expect("file");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        drop(fixture);
        assert!(!top.exists());
    }

    #[test]
    fn the_guarded_snapshot_sees_a_change_outside_and_not_one_inside_root() {
        let fixture = Fixture::create(FixtureScale::Small).expect("a fixture");
        let before = fixture.guarded_snapshot();
        std::fs::write(fixture.root().join("a.txt"), b"changed").expect("inside");
        assert_eq!(
            differences(&before, &fixture.guarded_snapshot()),
            Vec::<String>::new()
        );
        std::fs::write(fixture.outside().join("s.txt"), b"changed").expect("outside");
        assert_eq!(
            differences(&before, &fixture.guarded_snapshot()),
            ["outside/s.txt"]
        );
        let again = fixture.guarded_snapshot();
        std::fs::write(fixture.top().join("stray"), b"x").expect("top");
        assert_eq!(
            differences(&again, &fixture.guarded_snapshot()),
            ["top/stray"]
        );
    }

    #[test]
    fn the_root_scan_counts_set_id_entries_and_staged_files() {
        let fixture = Fixture::create(FixtureScale::Small).expect("a fixture");
        assert_eq!(fixture.scan_root(), RootScan::default());
        std::fs::write(fixture.root().join(".freminal-ft-abc"), b"x").expect("staged");
        let suid = fixture.root().join("suid");
        std::fs::write(&suid, b"x").expect("file");
        std::fs::set_permissions(&suid, std::fs::Permissions::from_mode(0o4755)).expect("chmod");
        assert_eq!(
            fixture.scan_root(),
            RootScan {
                set_id: 1,
                staged: 1
            }
        );
    }

    #[test]
    fn contains_matches_whole_path_components_only() {
        let fixture = Fixture::create(FixtureScale::Small).expect("a fixture");
        let top = fixture.top().to_string_lossy().into_owned();
        assert!(fixture.contains(&top));
        assert!(fixture.contains(&format!("{top}/root/a.txt")));
        assert!(!fixture.contains(&format!("{top}-other")));
        assert!(!fixture.contains("/etc"));
    }
}
