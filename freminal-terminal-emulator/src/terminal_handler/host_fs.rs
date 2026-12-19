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

/// The identity of a filesystem object: device and inode.
///
/// Two handles refer to the same object exactly when their identities are
/// equal. Unix only: other platforms have no `(dev, ino)` pair in `std`, and
/// need none, because the prefixes this module refuses (`/proc`, `/sys`,
/// `/dev`) only exist on unix.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    use super::is_refused_kitty_path;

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
}
