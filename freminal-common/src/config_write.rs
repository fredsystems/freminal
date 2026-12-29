// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Writing the config file, and who may read it afterwards.
//!
//! On Unix a config file that is created is readable by its owner alone, and
//! an existing one is made so when what is being saved holds secrets: the
//! file-transfer bypass password, or environment variables of a preset. The
//! mode is never changed through a symbolic link (a config linked into a
//! read-only store is left as it is) and never fails the save: a mode that
//! cannot be changed is logged by error kind and the write stands. Elsewhere
//! the file is written as by [`std::fs::write`].

use std::io;
use std::path::Path;

/// What the config being saved holds, as far as who may read the file goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigContents {
    /// Secrets (a non-empty `kitty_file_transfer_password`, or a preset that
    /// sets environment variables): an existing file is made readable by its
    /// owner alone.
    HoldsSecrets,
    /// No secrets: an existing file keeps its mode.
    NoSecrets,
}

/// Write `text` to the config file at `target`, creating it if need be.
///
/// # Errors
///
/// The error of creating or writing the file. A failure to set its mode is
/// not an error.
pub fn write_config_file(target: &Path, text: &str, contents: ConfigContents) -> io::Result<()> {
    write_with_mode(target, text, contents)
}

#[cfg(not(unix))]
fn write_with_mode(target: &Path, text: &str, _contents: ConfigContents) -> io::Result<()> {
    std::fs::write(target, text)
}

/// What is at the config path before it is written.
#[cfg(unix)]
enum Existing {
    /// Nothing: the write creates the file.
    Missing,
    /// A symbolic link, followed by the write and never by a mode change.
    Link,
    /// Something that is not a link.
    Present,
}

#[cfg(unix)]
fn write_with_mode(target: &Path, text: &str, contents: ConfigContents) -> io::Result<()> {
    let existing = match std::fs::symlink_metadata(target) {
        Ok(meta) if meta.file_type().is_symlink() => Existing::Link,
        Ok(_) => Existing::Present,
        Err(_) => Existing::Missing,
    };
    open_and_write(target, text, contents, &existing)
}

/// Open `target` for writing, tighten it if `existing` and `contents` call
/// for it, and write `text`.
///
/// A path that was not a link is tightened whether or not a file was there
/// when it was looked at: one that appeared between the look and the open is
/// the file written, and [`tighten`] confirms that before it changes anything.
#[cfg(unix)]
fn open_and_write(
    target: &Path,
    text: &str,
    contents: ConfigContents,
    existing: &Existing,
) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    // The mode applies only to a file this creates: an existing file keeps its
    // own unless it is tightened below.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(target)?;
    // Tightened before the secrets are written, so the text never sits in a
    // file others can read; the truncating open has already emptied it.
    if !matches!(existing, Existing::Link) && contents == ConfigContents::HoldsSecrets {
        tighten(&file, target);
    }
    file.write_all(text.as_bytes())?;
    // The save is never refused for the mode, so secrets that end up in a
    // file others can read (a link followed, a mode that could not be
    // changed) are said once, with neither the path nor any of them.
    if secrets_are_exposed(&file, contents) {
        tracing::warn!(
            "the config file holds a password or environment variables and other users can read it"
        );
    }
    Ok(())
}

/// Whether the open `file` holds secrets and grants its group or others any
/// access. Asked of the handle that was written, so it describes the file the
/// text went to, whatever the path led through.
#[cfg(unix)]
fn secrets_are_exposed(file: &std::fs::File, contents: ConfigContents) -> bool {
    use std::os::unix::fs::PermissionsExt;

    contents == ConfigContents::HoldsSecrets
        && file
            .metadata()
            .is_ok_and(|meta| meta.permissions().mode() & 0o077 != 0)
}

/// Make the open `file`, found at `target` before it was opened, readable by
/// its owner alone, if it is still the regular file that was there.
///
/// The mode is set on the handle, never by path, so it cannot follow a link.
/// Between the check before the open and the open itself a process running as
/// the same user could put a link at `target`; the handle would then be the
/// link's target. That is compared here (device and inode of the handle
/// against what is at the path now), which narrows the window to the
/// comparison; a process that can win it already has the access to the
/// config that the mode is there to keep from other users.
#[cfg(unix)]
fn tighten(file: &std::fs::File, target: &Path) {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let still_that_file = match (file.metadata(), std::fs::symlink_metadata(target)) {
        (Ok(opened), Ok(path)) => {
            opened.is_file()
                && !path.file_type().is_symlink()
                && opened.dev() == path.dev()
                && opened.ino() == path.ino()
        }
        _ => false,
    };
    if !still_that_file {
        tracing::debug!("config file mode left as it is: the path is not the file written");
        return;
    }
    if let Err(error) = file.set_permissions(std::fs::Permissions::from_mode(0o600)) {
        tracing::debug!("config file mode not changed: {:?}", error.kind());
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o7777
    }

    fn set_mode(path: &Path, bits: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits)).expect("chmod");
    }

    #[test]
    fn a_new_file_is_readable_by_its_owner_alone() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");

        write_config_file(&path, "a = 1\n", ConfigContents::NoSecrets).expect("write");
        assert_eq!(mode(&path), 0o600);
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "a = 1\n");

        let other = dir.path().join("with-secrets.toml");
        write_config_file(&other, "a = 1\n", ConfigContents::HoldsSecrets).expect("write");
        assert_eq!(mode(&other), 0o600);
    }

    #[test]
    fn an_existing_file_saved_without_secrets_keeps_its_mode() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "old = 1\n").expect("write");
        set_mode(&path, 0o644);

        write_config_file(&path, "new = 2\n", ConfigContents::NoSecrets).expect("write");

        assert_eq!(mode(&path), 0o644);
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "new = 2\n");
    }

    #[test]
    fn an_existing_file_saved_with_secrets_becomes_readable_by_its_owner_alone() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "old = 1\n").expect("write");
        set_mode(&path, 0o644);

        write_config_file(&path, "new = 2\n", ConfigContents::HoldsSecrets).expect("write");

        assert_eq!(mode(&path), 0o600);
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "new = 2\n");
    }

    #[test]
    fn a_config_that_is_a_link_keeps_its_targets_mode_and_the_save_succeeds() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let target = dir.path().join("real.toml");
        let link = dir.path().join("config.toml");
        std::fs::write(&target, "old = 1\n").expect("write");
        set_mode(&target, 0o644);
        symlink(&target, &link).expect("symlink");

        write_config_file(&link, "new = 2\n", ConfigContents::HoldsSecrets).expect("write");

        assert_eq!(mode(&target), 0o644, "the target's mode is left alone");
        assert!(
            std::fs::symlink_metadata(&link)
                .expect("metadata")
                .file_type()
                .is_symlink(),
            "the link is still a link"
        );
        assert_eq!(
            std::fs::read_to_string(&target).expect("read"),
            "new = 2\n",
            "the write goes through the link as before"
        );
    }

    #[test]
    fn a_file_that_appeared_after_the_look_is_tightened_when_secrets_are_saved() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        // The path was looked at and found empty, then a file was put there.
        std::fs::write(&path, "other = 1\n").expect("write");
        set_mode(&path, 0o644);

        open_and_write(
            &path,
            "a = 1\n",
            ConfigContents::HoldsSecrets,
            &Existing::Missing,
        )
        .expect("write");
        assert_eq!(mode(&path), 0o600);

        let plain = dir.path().join("plain.toml");
        std::fs::write(&plain, "").expect("write");
        set_mode(&plain, 0o644);
        open_and_write(
            &plain,
            "a = 1\n",
            ConfigContents::NoSecrets,
            &Existing::Missing,
        )
        .expect("write");
        assert_eq!(mode(&plain), 0o644, "no secrets, no change");
    }

    #[test]
    fn a_link_is_never_tightened_even_with_secrets() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let real = dir.path().join("real.toml");
        std::fs::write(&real, "").expect("write");
        set_mode(&real, 0o644);

        open_and_write(
            &real,
            "a = 1\n",
            ConfigContents::HoldsSecrets,
            &Existing::Link,
        )
        .expect("write");
        assert_eq!(mode(&real), 0o644);
    }

    #[test]
    fn secrets_in_a_file_others_can_read_are_reported_and_those_in_a_private_file_are_not() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let open = |path: &Path| {
            std::fs::OpenOptions::new()
                .write(true)
                .open(path)
                .expect("open")
        };
        let real = dir.path().join("real.toml");
        std::fs::write(&real, "").expect("write");
        set_mode(&real, 0o644);
        let link = dir.path().join("config.toml");
        symlink(&real, &link).expect("symlink");

        // Through a link, whose target's mode is never changed.
        assert!(secrets_are_exposed(
            &open(&link),
            ConfigContents::HoldsSecrets
        ));
        // Without secrets the mode is no concern.
        assert!(!secrets_are_exposed(
            &open(&real),
            ConfigContents::NoSecrets
        ));
        set_mode(&real, 0o600);
        assert!(!secrets_are_exposed(
            &open(&real),
            ConfigContents::HoldsSecrets
        ));
        set_mode(&real, 0o640);
        assert!(secrets_are_exposed(
            &open(&real),
            ConfigContents::HoldsSecrets
        ));
    }

    #[test]
    fn a_handle_that_is_not_what_is_at_the_path_is_not_tightened() {
        let dir = crate::test_temp::tempdir().expect("tempdir");
        let real = dir.path().join("real.toml");
        let other = dir.path().join("other.toml");
        std::fs::write(&real, "").expect("write");
        std::fs::write(&other, "").expect("write");
        set_mode(&real, 0o644);
        let handle = std::fs::OpenOptions::new()
            .write(true)
            .open(&real)
            .expect("open");

        let other_before = mode(&other);

        // The path now names a different file than the handle.
        tighten(&handle, &other);

        assert_eq!(mode(&real), 0o644, "the handle's file is left alone");
        assert_eq!(mode(&other), other_before, "so is what the path names");
    }
}
