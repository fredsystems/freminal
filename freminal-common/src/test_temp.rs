//! Temp-file helpers for tests that survive a Windows delete-pending collision.
//!
//! `tempfile` 3.27's `create_helper` retries with a fresh random name only on
//! `ErrorKind::AlreadyExists` and `ErrorKind::AddrInUse`. On Windows,
//! `CreateFile` with `CREATE_NEW` (and `CreateDirectory`) returns
//! `ERROR_ACCESS_DENIED` when the chosen name belongs to a file in the
//! delete-pending state (deleted but still held open by another handle, for
//! example an antivirus scanner), so a collision with such a name surfaces as
//! `PermissionDenied` instead of being retried. A comparable third-party report
//! is <https://github.com/cuttlefisch/mae/issues/830>.
//!
//! The helpers here retry with a fresh name a fixed number of times, only on
//! Windows and only on `PermissionDenied`. Remove this module, and return its
//! callers to `tempfile` directly, once `tempfile` retries this case itself.

use std::io::{self, ErrorKind};
use std::path::Path;

pub use tempfile::{NamedTempFile, TempDir};

/// Maximum number of times a creation is attempted before the error is returned.
pub const DELETE_PENDING_ATTEMPTS: usize = 8;

/// The platform whose error semantics decide whether a failure is retried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TempPlatform {
    Windows,
    Other,
}

impl TempPlatform {
    const CURRENT: Self = if cfg!(windows) {
        Self::Windows
    } else {
        Self::Other
    };
}

/// Runs `create`, calling it again (up to [`DELETE_PENDING_ATTEMPTS`] calls in
/// total) when it fails with `PermissionDenied` on Windows.
///
/// Every call of `create` must make a new `tempfile` call so that each attempt
/// draws a fresh random name.
///
/// # Errors
///
/// Returns the last error from `create`.
pub fn retry_on_delete_pending<T>(create: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    retry_with(TempPlatform::CURRENT, DELETE_PENDING_ATTEMPTS, create)
}

/// Creates a temporary directory, retrying a delete-pending collision.
///
/// # Errors
///
/// Returns the error from `tempfile` once retries are exhausted.
pub fn tempdir() -> io::Result<TempDir> {
    retry_on_delete_pending(tempfile::tempdir)
}

/// Creates a temporary directory inside `dir`, retrying a delete-pending collision.
///
/// # Errors
///
/// Returns the error from `tempfile` once retries are exhausted.
pub fn tempdir_in<P: AsRef<Path>>(dir: P) -> io::Result<TempDir> {
    retry_on_delete_pending(|| tempfile::tempdir_in(dir.as_ref()))
}

/// Creates a named temporary file, retrying a delete-pending collision.
///
/// # Errors
///
/// Returns the error from `tempfile` once retries are exhausted.
pub fn named_temp_file() -> io::Result<NamedTempFile> {
    retry_on_delete_pending(NamedTempFile::new)
}

/// Creates a named temporary file inside `dir`, retrying a delete-pending collision.
///
/// # Errors
///
/// Returns the error from `tempfile` once retries are exhausted.
pub fn named_temp_file_in<P: AsRef<Path>>(dir: P) -> io::Result<NamedTempFile> {
    retry_on_delete_pending(|| NamedTempFile::new_in(dir.as_ref()))
}

/// Creates an anonymous temporary file, retrying a delete-pending collision.
///
/// # Errors
///
/// Returns the error from `tempfile` once retries are exhausted.
pub fn tempfile() -> io::Result<std::fs::File> {
    retry_on_delete_pending(tempfile::tempfile)
}

fn retry_with<T>(
    platform: TempPlatform,
    attempts: usize,
    mut create: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let mut calls = 0;
    loop {
        calls += 1;
        match create() {
            Err(e)
                if platform == TempPlatform::Windows
                    && e.kind() == ErrorKind::PermissionDenied
                    && calls < attempts => {}
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A creator that is denied `denials` times, then succeeds; counts its calls.
    fn run(platform: TempPlatform, denials: usize, kind: ErrorKind) -> (io::Result<()>, usize) {
        let mut calls = 0;
        let result = retry_with(platform, DELETE_PENDING_ATTEMPTS, || {
            calls += 1;
            if calls <= denials {
                Err(io::Error::from(kind))
            } else {
                Ok(())
            }
        });
        (result, calls)
    }

    #[test]
    fn windows_retries_permission_denied_until_success() {
        let (result, calls) = run(TempPlatform::Windows, 3, ErrorKind::PermissionDenied);
        assert!(result.is_ok());
        assert_eq!(calls, 4);
    }

    #[test]
    fn windows_gives_up_after_the_attempt_limit() {
        let (result, calls) = run(
            TempPlatform::Windows,
            usize::MAX,
            ErrorKind::PermissionDenied,
        );
        assert_eq!(
            result.expect_err("always denied").kind(),
            ErrorKind::PermissionDenied
        );
        assert_eq!(calls, DELETE_PENDING_ATTEMPTS);
    }

    #[test]
    fn other_platform_does_not_retry() {
        let (result, calls) = run(TempPlatform::Other, 3, ErrorKind::PermissionDenied);
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }

    #[test]
    fn windows_does_not_retry_other_errors() {
        let (result, calls) = run(TempPlatform::Windows, 3, ErrorKind::NotFound);
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }

    #[test]
    fn immediate_success_makes_one_call() {
        let (result, calls) = run(TempPlatform::Windows, 0, ErrorKind::PermissionDenied);
        assert!(result.is_ok());
        assert_eq!(calls, 1);
    }

    #[test]
    fn helpers_create_existing_paths() {
        let dir = tempdir().expect("tempdir");
        assert!(dir.path().exists());
        let file = named_temp_file().expect("named temp file");
        assert!(file.path().exists());
    }

    #[test]
    fn in_helpers_create_inside_the_given_directory() {
        let parent = tempdir().expect("parent tempdir");

        let dir = tempdir_in(parent.path()).expect("tempdir_in");
        assert!(dir.path().is_dir());
        assert_eq!(dir.path().parent(), Some(parent.path()));

        let file = named_temp_file_in(parent.path()).expect("named_temp_file_in");
        assert!(file.path().is_file());
        assert_eq!(file.path().parent(), Some(parent.path()));
    }

    #[test]
    fn anonymous_tempfile_round_trips_bytes() {
        use std::io::{Read, Seek, SeekFrom, Write};

        let mut file = tempfile().expect("tempfile");
        file.write_all(b"round trip").expect("write");
        file.seek(SeekFrom::Start(0)).expect("seek");
        let mut read_back = Vec::new();
        file.read_to_end(&mut read_back).expect("read");
        assert_eq!(read_back, b"round trip");
    }
}
