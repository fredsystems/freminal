// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Host-filesystem checks shared by the protocols that read or write files on
//! the host at a program's request.
//!
//! Terminal output is untrusted input, so a path a program names is never
//! used as given: the helpers here refuse the prefixes that expose live kernel
//! state, open a file without blocking and without following a final symlink,
//! require the opened handle to be a regular file, and identify an object by
//! device and inode so a later check can tell whether a path still names it.

/// Why a host file could not be opened as a regular file.
///
/// Never sent to a client; it exists for the debug log.
#[derive(Debug, thiserror::Error)]
pub(super) enum HostFileError {
    #[error("failed to open file: {0}")]
    Open(std::io::Error),
    #[error("not a regular file")]
    NotRegularFile,
}

/// Why a host file could not be opened as a regular file with one link.
///
/// Never sent to a client; it exists for the debug log.
#[cfg(unix)]
#[derive(Debug, thiserror::Error)]
pub(super) enum SingleLinkError {
    #[error("{0}")]
    Host(#[from] HostFileError),
    #[error("not a file with exactly one link")]
    NotSingleLink,
}

/// The identity of a filesystem object: device and inode.
///
/// Two handles refer to the same object exactly when their identities are
/// equal. Unix only: other platforms have no `(dev, ino)` pair in `std`, and
/// need none, because the prefixes this module refuses (`/proc`, `/sys`,
/// `/dev`) only exist on unix.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct FileIdentity {
    dev: u64,
    ino: u64,
}

#[cfg(unix)]
impl FileIdentity {
    /// The identity of the object `metadata` was taken from.
    pub(super) fn of(metadata: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
        }
    }
}

/// Whether `canonical` lies under a prefix that must never be read.
///
/// `/proc`, `/sys` and `/dev` expose live kernel state and device nodes
/// (`/dev/zero`, `/proc/self/mem`, ...). `/dev/shm` is the one exception:
/// it is an ordinary tmpfs that kitty clients legitimately use. The test is
/// component-wise, so `/procfoo` is not matched.
pub(super) fn is_refused_kitty_path(canonical: &std::path::Path) -> bool {
    use std::path::Path;

    if canonical.starts_with("/dev/shm") {
        return false;
    }
    ["/proc", "/sys", "/dev"]
        .iter()
        .any(|prefix| canonical.starts_with(Path::new(prefix)))
}

/// Whether `path` lies under a prefix that must never be read: those of
/// [`is_refused_kitty_path`], plus `/net` and `/misc`.
///
/// `/net` and `/misc` are the autofs defaults: looking at a path below them
/// (even only to see whether it exists) can make this machine mount, and
/// contact, another host, and a program that names such a path must not be
/// able to start that. Only reads are refused here; a destination is checked
/// by [`is_refused_kitty_path`] alone, so a home that is itself on such a
/// mount still works.
pub(super) fn is_refused_read_path(path: &std::path::Path) -> bool {
    use std::path::Path;

    is_refused_kitty_path(path)
        || ["/net", "/misc"]
            .iter()
            .any(|prefix| path.starts_with(Path::new(prefix)))
}

/// Open `canonical` read-only and confirm the handle is a regular file.
///
/// On unix the file is opened `O_NONBLOCK` so that opening a FIFO cannot
/// block the PTY thread, and `O_NOFOLLOW` so that a final component swapped
/// for a symlink after canonicalisation fails to open instead of being
/// followed. The type check is done on the opened handle (`fstat`), not on
/// the path, so it cannot be raced.
pub(super) fn open_regular_kitty_file(
    canonical: &std::path::Path,
) -> Result<std::fs::File, HostFileError> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);

    #[cfg(unix)]
    {
        use nix::fcntl::OFlag;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW).bits());
    }

    let file = options.open(canonical).map_err(HostFileError::Open)?;
    require_regular_file(file)
}

/// A regular file with exactly one link, opened without following a symlink,
/// and what identifies it.
///
/// Unix only: `std` has no stable link count on other platforms, so there a
/// file is never known to have a single link.
#[cfg(unix)]
#[derive(Debug)]
pub(super) struct SingleLinkFile {
    /// The open, read-only handle.
    pub(super) file: std::fs::File,
    /// The device and inode of the file, as opened.
    pub(super) identity: FileIdentity,
    /// The length of the file, as opened.
    pub(super) len: u64,
}

/// Open `path` as [`open_regular_kitty_file`] does and require the opened
/// file to have exactly one hard link.
///
/// The link count is read from the handle, so it describes the file that was
/// opened and cannot be raced. A file with other links shares its content with
/// names this session did not choose.
#[cfg(unix)]
pub(super) fn open_single_link_file(
    path: &std::path::Path,
) -> Result<SingleLinkFile, SingleLinkError> {
    use std::os::unix::fs::MetadataExt;

    let file = open_regular_kitty_file(path)?;
    let metadata = file.metadata().map_err(HostFileError::Open)?;
    if metadata.nlink() != 1 {
        return Err(SingleLinkError::NotSingleLink);
    }
    Ok(SingleLinkFile {
        identity: FileIdentity::of(&metadata),
        len: metadata.len(),
        file,
    })
}

/// Confirm that `file` is a regular file, judging by the handle itself.
fn require_regular_file(file: std::fs::File) -> Result<std::fs::File, HostFileError> {
    let metadata = file.metadata().map_err(HostFileError::Open)?;
    if metadata.is_file() {
        Ok(file)
    } else {
        Err(HostFileError::NotRegularFile)
    }
}

#[cfg(test)]
mod tests {
    use super::{is_refused_kitty_path, is_refused_read_path};

    #[test]
    fn autofs_prefixes_are_refused_for_reads_only_and_component_wise() {
        use std::path::Path;

        for refused in ["/net", "/net/host/x", "/misc", "/misc/y/z", "/proc/self"] {
            assert!(is_refused_read_path(Path::new(refused)), "{refused}");
        }
        for allowed in ["/network/x", "/miscellany", "/tmp/net", "/home/me/net/x"] {
            assert!(!is_refused_read_path(Path::new(allowed)), "{allowed}");
        }
        assert!(
            !is_refused_kitty_path(Path::new("/net/host/x")),
            "a destination is not refused by the read rule"
        );
    }

    #[test]
    fn refused_prefix_is_component_wise() {
        use std::path::Path;

        assert!(is_refused_kitty_path(Path::new("/proc/self/status")));
        assert!(is_refused_kitty_path(Path::new("/sys/kernel")));
        assert!(is_refused_kitty_path(Path::new("/dev/zero")));
        assert!(!is_refused_kitty_path(Path::new("/dev/shm/img")));
        assert!(!is_refused_kitty_path(Path::new("/procfoo/img")));
        assert!(!is_refused_kitty_path(Path::new("/devices/img")));
        assert!(!is_refused_kitty_path(Path::new("/tmp/img")));
    }

    #[test]
    #[cfg(unix)]
    fn file_identity_distinguishes_files() {
        use super::FileIdentity;

        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::write(&a, b"a").expect("write a");
        std::fs::write(&b, b"b").expect("write b");

        let id_a1 = FileIdentity::of(&std::fs::File::open(&a).unwrap().metadata().unwrap());
        let id_a2 = FileIdentity::of(&std::fs::File::open(&a).unwrap().metadata().unwrap());
        let id_b = FileIdentity::of(&std::fs::File::open(&b).unwrap().metadata().unwrap());

        assert_eq!(id_a1, id_a2, "the same file has one identity");
        assert_ne!(id_a1, id_b, "different files have different identities");
    }

    #[test]
    #[cfg(unix)]
    fn a_single_link_file_opens_and_reports_what_it_is() {
        use super::{FileIdentity, open_single_link_file};

        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("one");
        std::fs::write(&path, b"abcd").expect("write");

        let found = open_single_link_file(&path).expect("a lone file opens");

        assert_eq!(found.len, 4);
        assert_eq!(
            found.identity,
            FileIdentity::of(&std::fs::metadata(&path).expect("metadata"))
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_file_with_a_second_link_or_that_is_a_symlink_or_a_directory_is_refused() {
        use super::{SingleLinkError, open_single_link_file};

        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("one");
        std::fs::write(&path, b"abcd").expect("write");
        let other = dir.path().join("two");
        std::fs::hard_link(&path, &other).expect("hard link");
        assert!(
            matches!(
                open_single_link_file(&path),
                Err(SingleLinkError::NotSingleLink)
            ),
            "the name has a second link"
        );

        let lone = dir.path().join("lone");
        std::fs::write(&lone, b"x").expect("write");
        let link = dir.path().join("sym");
        std::os::unix::fs::symlink(&lone, &link).expect("symlink");
        assert!(open_single_link_file(&link).is_err(), "a symlink");
        assert!(open_single_link_file(dir.path()).is_err(), "a directory");
        assert!(
            open_single_link_file(&dir.path().join("missing")).is_err(),
            "nothing there"
        );
    }
}
