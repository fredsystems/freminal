// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The permissions and modification times a transfer sets, and how.
//!
//! A file's own metadata is set on its open temporary file before the rename;
//! a directory's on a handle opened without following symlinks and re-checked
//! against home; a symlink's modification time on the link itself. Only the
//! bits in [`APPLIED_MODE_BITS`] are ever set, and a value the client left out
//! is never applied. Failures are best effort and logged by error kind alone.

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use conv2::ValueFrom;

#[cfg(unix)]
use super::super::host_fs::FileIdentity;
#[cfg(unix)]
use super::fs_write::confined_canonical;
use super::fs_write::{DestinationRoot, DirectoryKey};

/// Log a metadata or link step that failed and was not fatal, by the error's
/// kind alone.
pub(super) fn ignored(step: &'static str, error: &std::io::Error) {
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
pub(super) fn system_time_from_nanos(nanos: i64) -> Option<SystemTime> {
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

/// The bits of `mode` a transfer applies (see [`APPLIED_MODE_BITS`]), whether
/// the mode came from the client or from the file being replaced.
const fn applied_bits(mode: u32) -> u32 {
    mode & APPLIED_MODE_BITS
}

/// The bits of `raw` a transfer applies (see [`APPLIED_MODE_BITS`]), or `None`
/// when it is negative or does not fit a mode.
pub(super) fn permission_bits(raw: i64) -> Option<u32> {
    u32::value_from(raw).ok().map(applied_bits)
}

/// Set `bits` as the mode of the open `file`.
#[cfg(unix)]
pub(super) fn set_handle_permissions(file: &std::fs::File, bits: u32) {
    use std::os::unix::fs::PermissionsExt;

    if let Err(error) = file.set_permissions(std::fs::Permissions::from_mode(bits)) {
        ignored("set permissions", &error);
    }
}

/// Only the read-only attribute exists here, and it is set after the rename.
#[cfg(not(unix))]
pub(super) const fn set_handle_permissions(_file: &std::fs::File, _bits: u32) {}

/// Give the open temporary `file` the mode of the regular file at `target`
/// that its rename is about to replace, so replacing a file does not change
/// who can read it. Nothing is done when there is no such file.
#[cfg(unix)]
pub(super) fn inherit_replaced_permissions(file: &std::fs::File, target: &Path) {
    use std::os::unix::fs::PermissionsExt;

    if let Ok(meta) = std::fs::symlink_metadata(target)
        && meta.is_file()
    {
        set_handle_permissions(file, applied_bits(meta.permissions().mode()));
    }
}

/// A replaced file's mode is only carried over where modes exist.
#[cfg(not(unix))]
pub(super) const fn inherit_replaced_permissions(_file: &std::fs::File, _target: &Path) {}

/// Whether permission `bits` make a Windows file read-only: the owner's write
/// bit is clear. The other bits are ignored.
#[cfg(any(windows, test))]
const fn is_read_only(bits: u32) -> bool {
    bits & 0o200 == 0
}

/// Set the read-only attribute of the committed file at `path` from the
/// permission `bits`: read-only when the owner's write bit is clear.
#[cfg(windows)]
pub(super) fn apply_read_only(path: &Path, bits: u32) {
    let result = std::fs::metadata(path).and_then(|meta| {
        let mut permissions = meta.permissions();
        permissions.set_readonly(is_read_only(bits));
        std::fs::set_permissions(path, permissions)
    });
    if let Err(error) = result {
        ignored("set read-only", &error);
    }
}

/// Set the permissions and modification time of the directory at `path`.
///
/// The path is checked against home again and opened without following a
/// symlink and only if it is a directory, and the changes are made on that
/// handle. Two things follow: nothing outside home is touched, and a
/// directory replaced since this session made it is skipped, because the
/// opened handle's device and inode are looked up in `created`, the
/// identities of the directories the session made, and the metadata is not
/// applied when they are absent. The checks before the open are made on the
/// path's name, so they do not by themselves stop a process running as the
/// same user from swapping a path component between the check and the open;
/// the identity comparison is what covers a replaced final directory. Errors
/// are only logged; a directory with neither value given is not opened.
#[cfg(unix)]
pub fn apply_directory_metadata(
    path: &Path,
    root: &DestinationRoot,
    created: &HashSet<DirectoryKey>,
    metadata: EntryMetadata,
) {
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
    let Ok(opened) = directory.metadata() else {
        return;
    };
    if !created.contains(&FileIdentity::of(&opened)) {
        ignored(
            "directory identity",
            &std::io::Error::from(std::io::ErrorKind::NotFound),
        );
        return;
    }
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
    _created: &HashSet<DirectoryKey>,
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
        sys::stat::{UtimensatFlags, utimensat},
    };

    let Some(stamp) = timespec_from_nanos(nanos) else {
        ignored(
            "set symlink modification time",
            &std::io::Error::from(std::io::ErrorKind::InvalidInput),
        );
        return;
    };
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

/// The `timespec` for `nanos` nanoseconds after the epoch (before it, when
/// negative), or `None` when it is not a time the file and directory paths
/// accept (see [`system_time_from_nanos`]) or the platform's `timespec` fields
/// cannot hold it. On unix `SystemTime` holds every `i64` of nanoseconds, so
/// in practice only the `timespec` conversion can fail, on a 32-bit `time_t`;
/// on a 64-bit `time_t` every value converts, and a file system that cannot
/// store it clamps it or refuses it. The split floors, so the nanosecond part
/// is never negative and never one of the `UTIME_*` markers.
/// nix's own nanosecond constructor panics on seconds near the `i64` limits,
/// which a client controls, so it is not used.
#[cfg(unix)]
fn timespec_from_nanos(nanos: i64) -> Option<nix::sys::time::TimeSpec> {
    use conv2::ValueInto;
    use nix::sys::time::TimeSpec;

    const NANOS_PER_SECOND: i64 = 1_000_000_000;

    system_time_from_nanos(nanos)?;
    let seconds = nanos.div_euclid(NANOS_PER_SECOND);
    let sub_second = nanos.rem_euclid(NANOS_PER_SECOND);
    Some(TimeSpec::new(
        seconds.value_into().ok()?,
        sub_second.value_into().ok()?,
    ))
}

/// A symlink's modification time is not set on this platform.
#[cfg(not(unix))]
pub const fn apply_symlink_mtime(_path: &Path, _nanos: i64) {}

#[cfg(test)]
mod tests {
    #[test]
    fn the_read_only_attribute_follows_the_owner_write_bit_alone() {
        use super::is_read_only;

        assert!(is_read_only(0o444));
        assert!(is_read_only(0o000));
        assert!(is_read_only(0o070 | 0o002));
        assert!(!is_read_only(0o200));
        assert!(!is_read_only(0o644));
        assert!(!is_read_only(0o200 | 0o4000));
    }

    #[cfg(unix)]
    use std::path::{Path, PathBuf};

    use super::*;
    #[cfg(unix)]
    use crate::terminal_handler::file_transfer::fs_write::{DirectoryOrigin, ensure_directory};

    #[cfg(unix)]
    fn fresh_root() -> (tempfile::TempDir, DestinationRoot) {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let root = DestinationRoot::new(dir.path()).expect("root");
        (dir, root)
    }

    #[cfg(unix)]
    fn dest_of(root: &DestinationRoot, relative: &str) -> PathBuf {
        root.home.join(relative)
    }

    /// Make the directory `relative` below home as a session would, and the
    /// set of identities that session recorded.
    #[cfg(unix)]
    fn made_directory(root: &DestinationRoot, relative: &str) -> (PathBuf, HashSet<DirectoryKey>) {
        let made = ensure_directory(&dest_of(root, relative), root, &[]).expect("create");
        assert_eq!(made.origin, DirectoryOrigin::Created);
        (made.path, made.key.into_iter().collect())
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

    // The mode a replaced file passes on, tested on the mode rather than on a
    // file given setuid or setgid: a build sandbox (Nix's on Linux and on
    // macOS) refuses or drops those bits on files it creates.
    #[test]
    fn a_replaced_files_setuid_and_setgid_are_not_passed_on_and_sticky_is() {
        assert_eq!(applied_bits(0o4755), 0o755, "setuid");
        assert_eq!(applied_bits(0o2750), 0o750, "setgid");
        assert_eq!(applied_bits(0o6755), 0o755, "both");
        assert_eq!(applied_bits(0o1755), 0o1755, "sticky");
        assert_eq!(applied_bits(0o10_4755), 0o755, "a regular file's mode");
        assert_eq!(applied_bits(0o640), 0o640, "plain bits");
    }

    // ---- directory metadata ----

    #[test]
    #[cfg(unix)]
    fn directory_metadata_is_applied_to_the_directory() {
        use super::apply_directory_metadata;

        let (_dir, root) = fresh_root();
        let (made, created) = made_directory(&root, "d");
        apply_directory_metadata(
            &made,
            &root,
            &created,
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
        let (made, created) = made_directory(&root, "d");
        let before = mode_of(&made);
        let modified = std::fs::metadata(&made)
            .expect("metadata")
            .modified()
            .expect("modified");
        apply_directory_metadata(&made, &root, &created, EntryMetadata::default());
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
            &HashSet::new(),
            EntryMetadata {
                mtime: None,
                permissions: Some(0o700),
            },
        );

        assert_eq!(mode_of(outside.path()), 0o755);
    }
    #[test]
    #[cfg(unix)]
    fn a_directory_replaced_by_a_link_to_another_directory_in_home_is_skipped() {
        use std::os::unix::fs::PermissionsExt;

        let (_dir, root) = fresh_root();
        let (made, created) = made_directory(&root, "d");
        let other = root.home.join("other");
        std::fs::create_dir(&other).expect("other");
        std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let other_modified = std::fs::metadata(&other)
            .expect("metadata")
            .modified()
            .expect("modified");
        // Before the commit, something running as the user swaps the
        // directory for a link to another directory inside home.
        std::fs::remove_dir(&made).expect("remove");
        std::os::unix::fs::symlink(&other, &made).expect("symlink");

        apply_directory_metadata(
            &made,
            &root,
            &created,
            EntryMetadata {
                mtime: Some(1_600_000_000_000_000_000),
                permissions: Some(0o700),
            },
        );

        assert_eq!(mode_of(&other), 0o755);
        assert_eq!(
            std::fs::metadata(&other)
                .expect("metadata")
                .modified()
                .expect("modified"),
            other_modified
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_directory_replaced_by_another_directory_is_skipped() {
        let (_dir, root) = fresh_root();
        let (made, created) = made_directory(&root, "d");
        // The session's directory is moved aside, not removed, so its inode is
        // still taken and the new one at the path cannot reuse it.
        std::fs::rename(&made, root.home.join("moved")).expect("move aside");
        std::fs::create_dir(&made).expect("recreate");
        let before = mode_of(&made);

        apply_directory_metadata(
            &made,
            &root,
            &created,
            EntryMetadata {
                mtime: None,
                permissions: Some(0o700),
            },
        );

        assert_eq!(mode_of(&made), before);
    }

    // ---- symlink modification time ----

    // The pointer-width gate stands in for a 64-bit `time_t`, where every
    // value converts; it conservatively also skips x32.
    #[cfg(all(unix, target_pointer_width = "64"))]
    #[test]
    fn the_timespec_split_floors_and_holds_the_whole_i64_range() {
        use nix::sys::time::TimeSpec;

        fn split(nanos: i64) -> (i64, i64) {
            let stamp: TimeSpec = timespec_from_nanos(nanos).expect("representable");
            (stamp.tv_sec(), stamp.tv_nsec())
        }

        assert_eq!(split(0), (0, 0));
        assert_eq!(split(-1_500_000_000), (-2, 500_000_000));
        assert_eq!(split(i64::MAX), (9_223_372_036, 854_775_807));
        assert_eq!(split(i64::MIN), (-9_223_372_037, 145_224_192));
        // The bounds nix's constructor used to accept, and the first values
        // beyond each.
        assert_eq!(
            split(9_223_372_035_999_999_999),
            (9_223_372_035, 999_999_999)
        );
        assert_eq!(split(9_223_372_036_000_000_000), (9_223_372_036, 0));
        assert_eq!(split(-9_223_372_035_000_000_000), (-9_223_372_035, 0));
        assert_eq!(
            split(-9_223_372_035_000_000_001),
            (-9_223_372_036, 999_999_999)
        );
    }

    #[cfg(unix)]
    #[test]
    fn extreme_symlink_times_do_not_panic() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let target = dir.path().join("target");
        let link = dir.path().join("link");
        std::fs::write(&target, b"x").expect("write");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        let target_before = std::fs::metadata(&target)
            .expect("metadata")
            .modified()
            .expect("modified");

        apply_symlink_mtime(&link, i64::MAX);
        apply_symlink_mtime(&link, i64::MIN);

        assert!(
            std::fs::symlink_metadata(&link)
                .expect("metadata")
                .file_type()
                .is_symlink()
        );
        let target_after = std::fs::metadata(&target)
            .expect("metadata")
            .modified()
            .expect("modified");
        assert_eq!(target_before, target_after);
    }

    #[cfg(unix)]
    #[test]
    fn a_representable_symlink_time_is_set_on_the_link_not_its_target() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let target = dir.path().join("target");
        let link = dir.path().join("link");
        std::fs::write(&target, b"x").expect("write");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        let target_before = std::fs::metadata(&target)
            .expect("metadata")
            .modified()
            .expect("modified");

        let nanos = 1_600_000_000_123_456_789;
        apply_symlink_mtime(&link, nanos);

        let link_time = std::fs::symlink_metadata(&link)
            .expect("metadata")
            .modified()
            .expect("modified");
        // Within a second, so a file system with coarser timestamps than
        // nanoseconds still passes; a time left unset would be decades away.
        let expected = system_time_from_nanos(nanos).expect("representable");
        let gap = link_time
            .duration_since(expected)
            .unwrap_or_else(|before| before.duration());
        assert!(gap < std::time::Duration::from_secs(1), "{gap:?}");
        let target_after = std::fs::metadata(&target)
            .expect("metadata")
            .modified()
            .expect("modified");
        assert_eq!(target_before, target_after);
    }
}
