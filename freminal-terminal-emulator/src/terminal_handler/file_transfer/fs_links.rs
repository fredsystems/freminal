// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Hard links and symbolic links made at the end of a send session.
//!
//! A link is created under a temporary name beside its destination and renamed
//! over it, so an existing entry is replaced and never written through. This
//! module also works out the target a relative symlink must hold and
//! translates a `path:` link target for the platform.

use std::path::{Component, Path, PathBuf};

use freminal_common::buffer_states::file_transfer::FtError;

use super::fs_write::{STAGED_PREFIX, write_failed};
#[cfg(any(windows, test))]
use super::fs_write::{windows_drive_split, windows_native_name_refused};

/// The directory `destination` is in, where an entry that is renamed over it
/// is first created.
fn parent_of(destination: &Path) -> Result<&Path, FtError> {
    destination.parent().ok_or(FtError::WriteFailed)
}

/// A hard link made under a temporary name beside its destination, not yet in
/// place. Dropping it deletes the temporary name.
pub type StagedLink = tempfile::NamedTempFile<()>;

/// Make a hard link to the existing file `existing` under a temporary name in
/// the directory of `destination`, ready to be put over it by
/// [`land_staged_link`].
///
/// The link holds the file's identity from now on: whatever happens to the
/// path `existing` afterwards, the link is to the file that was there.
pub fn stage_hard_link(existing: &Path, destination: &Path) -> Result<StagedLink, FtError> {
    let dir = parent_of(destination)?;
    tempfile::Builder::new()
        .prefix(STAGED_PREFIX)
        .make_in(dir, |temp| std::fs::hard_link(existing, temp))
        .map_err(|e| write_failed("create hard link", &e))
}

/// Put the staged `link` over `destination`, replacing an existing file or
/// symlink there and writing through nothing.
///
/// Renaming a name over another name of the same file does nothing and leaves
/// the temporary name behind, so on Unix a destination that already is the
/// file the link is to is left as it is and the temporary name is deleted.
pub fn land_staged_link(link: StagedLink, destination: &Path) -> Result<(), FtError> {
    // Defensive: `make_hard_links` already drops a second link to one
    // destination and a link onto its own target, so this only guards a
    // caller that does not.
    #[cfg(unix)]
    if is_same_file(link.path(), destination) {
        return Ok(());
    }
    link.persist(destination)
        .map(|_file| ())
        .map_err(|e| write_failed("rename", &e.error))
}

/// Whether `staged` and `destination` are the same file (the device and inode
/// are equal), and `destination` is not a symlink to something else.
#[cfg(unix)]
fn is_same_file(staged: &Path, destination: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    match (
        std::fs::symlink_metadata(staged),
        std::fs::symlink_metadata(destination),
    ) {
        (Ok(staged), Ok(destination)) => {
            !destination.file_type().is_symlink()
                && staged.dev() == destination.dev()
                && staged.ino() == destination.ino()
        }
        _ => false,
    }
}

/// Make `destination` a symbolic link to `target`, replacing whatever is
/// there, by the same temporary-name-then-rename as
/// [`stage_hard_link`] and [`land_staged_link`].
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

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    #[cfg(unix)]
    use freminal_common::buffer_states::file_transfer::FtError;

    use super::*;
    #[cfg(unix)]
    use crate::terminal_handler::file_transfer::fs_write::DestinationRoot;

    #[cfg(unix)]
    fn fresh_root() -> (tempfile::TempDir, DestinationRoot) {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let root = DestinationRoot::new(dir.path()).expect("root");
        (dir, root)
    }

    /// A hard link made and put in place at once.
    #[cfg(unix)]
    fn replace_with_hard_link(existing: &Path, destination: &Path) -> Result<(), FtError> {
        land_staged_link(stage_hard_link(existing, destination)?, destination)
    }

    #[test]
    #[cfg(unix)]
    fn a_staged_link_onto_another_name_of_the_same_file_leaves_no_staged_name() {
        use std::os::unix::fs::MetadataExt;

        let (_dir, root) = fresh_root();
        let existing = root.home.join("x");
        std::fs::write(&existing, b"x").expect("write");
        let destination = root.home.join("other-name");
        std::fs::hard_link(&existing, &destination).expect("link");

        land_staged_link(
            stage_hard_link(&existing, &destination).expect("stage"),
            &destination,
        )
        .expect("land");

        let staged: Vec<_> = std::fs::read_dir(&root.home)
            .expect("read")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(STAGED_PREFIX)
            })
            .collect();
        assert!(staged.is_empty(), "{staged:?}");
        assert_eq!(
            std::fs::metadata(&destination).expect("meta").ino(),
            std::fs::metadata(&existing).expect("meta").ino()
        );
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
    fn the_two_directions_of_the_windows_target_mapping_agree() {
        use crate::terminal_handler::file_transfer::fs_read::windows_link_wire_form;

        for native in ["..\\a\\b", "a\\b", "C:\\x\\y", "d:\\", "plain"] {
            let wire = windows_link_wire_form(native).expect("sendable");
            assert_eq!(
                windows_link_target(&wire).as_deref(),
                Some(native),
                "{native} via {wire}"
            );
        }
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
}
