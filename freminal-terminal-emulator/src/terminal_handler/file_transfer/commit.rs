// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The commit of a send session: what `finish` does with the files received.
//!
//! The finished temporary files are renamed into place, the hard links and then
//! the symbolic links are made, and directory and symlink metadata is applied.
//! Every step runs even after another failed; any number of failures is one
//! session-level error.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use freminal_common::buffer_states::file_transfer::{FtError, SafeString};

use super::fs_links::{
    StagedLink, land_staged_link, relative_link_target, replace_with_symlink, stage_hard_link,
};
use super::fs_metadata::{apply_directory_metadata, apply_symlink_mtime};
use super::fs_write::{DestinationRoot, DirectoryKey, DirectoryOrigin};
use super::send::{Entry, FileTable, LinkSource, Placement, SendFile};

/// How many steps of a commit failed. Each step is attempted whatever the
/// others did, so one bad file does not strand the rest, and the client hears
/// of any number of failures as one session-level error.
#[derive(Debug, Default)]
struct CommitFailures(usize);

impl CommitFailures {
    /// Note that `step` failed. The reason, an operating-system error kind,
    /// was logged where it happened.
    fn note(&mut self, step: &'static str) {
        self.0 = self.0.saturating_add(1);
        tracing::debug!("OSC 5113 send: commit step failed: {step}");
    }

    const fn into_result(self) -> Result<(), FtError> {
        if self.0 == 0 {
            Ok(())
        } else {
            Err(FtError::CommitFailed)
        }
    }
}

/// What the first step of a commit left on disk, which the later steps work
/// from.
#[derive(Default)]
struct Landed {
    /// Every entry that exists now: committed files, directories, and links
    /// still to be made. Symlinks name their targets from here.
    places: HashMap<SafeString, Placement>,
    /// The regular files that were renamed into place, by canonical path.
    files: HashMap<SafeString, PathBuf>,
    /// Hard links to make: the link's place and its target's `fid`.
    hard_links: Vec<(Placement, SafeString)>,
    /// Symlinks to make.
    symlinks: Vec<(Placement, LinkSource)>,
    /// Directories this session made, for their metadata.
    directories: Vec<Placement>,
}

impl fmt::Debug for Landed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Landed")
            .field("places", &self.places.len())
            .field("files", &self.files.len())
            .field("hard_links", &self.hard_links.len())
            .field("symlinks", &self.symlinks.len())
            .field("directories", &self.directories.len())
            .finish()
    }
}

/// Carry out `finish`, in this order:
///
/// 1. the finished temporary files are renamed onto their destinations, in
///    arrival order, so the later of two files with one destination wins;
/// 2. hard links;
/// 3. symbolic links;
/// 4. metadata of directories (deepest first) and of symlinks.
///
/// A regular file's metadata was already set on its temporary file, and a hard
/// link shares its target's, so neither is touched again. Files that never
/// finished are dropped, which deletes their temporary files.
///
/// Every step runs even after another failed. Any number of failures is one
/// [`FtError::CommitFailed`].
pub(super) fn commit(
    table: FileTable,
    root: Option<&DestinationRoot>,
    created_directories: &HashSet<DirectoryKey>,
    session_symlinks: &mut Vec<PathBuf>,
) -> Result<(), FtError> {
    let mut failures = CommitFailures::default();
    let landed = land_files(table, &mut failures);
    make_hard_links(&landed, &mut failures);
    let made = make_symlinks(&landed, session_symlinks, &mut failures);
    apply_metadata(&landed, &made, root, created_directories, session_symlinks);
    failures.into_result()
}

/// Rename every finished file onto its destination and sort the rest of the
/// table into what the later steps need.
fn land_files(table: FileTable, failures: &mut CommitFailures) -> Landed {
    let mut landed = Landed::default();
    for Entry { fid, file, place } in table.entries {
        let Some(place) = place else { continue };
        match file {
            SendFile::Finished { staged } => match staged.commit() {
                Ok(()) => {
                    landed.files.insert(fid.clone(), place.canonical.clone());
                    landed.places.insert(fid, place);
                }
                Err(_) => failures.note("rename"),
            },
            SendFile::Directory { origin } => {
                landed.places.insert(fid, place.clone());
                // A directory that was there before is left as it is.
                if origin == DirectoryOrigin::Created {
                    landed.directories.push(place);
                }
            }
            SendFile::LinkReady {
                source: LinkSource::Hard(target),
            } => {
                landed.places.insert(fid, place.clone());
                landed.hard_links.push((place, target));
            }
            SendFile::LinkReady { source } => {
                landed.places.insert(fid, place.clone());
                landed.symlinks.push((place, source));
            }
            // Unfinished or failed: dropping it deletes its temporary file.
            SendFile::Prepared { .. }
            | SendFile::Staged { .. }
            | SendFile::Link { .. }
            | SendFile::Failed => {}
        }
    }
    landed
}

/// Make the hard links, each to the file its target landed as.
///
/// A link whose target was not renamed into place is not made, and does not
/// count as naming its destination. The link replaces what is at its
/// destination and never writes through it. A destination named by more than
/// one entry is linked once, the first whose target is known. A link is made
/// under a temporary name, and one put over a name of the file it is to is
/// left out and its temporary name deleted, so no temporary name is left
/// behind.
///
/// This is done in two passes so that a link keeps the identity of its
/// target. First every link is made under a temporary name beside its
/// destination, while each landed path still names its own file; only then are
/// they renamed into place, in order. Linking each in turn from the path would
/// let an earlier link that replaced a landed path redirect a later one to the
/// wrong file.
fn make_hard_links(landed: &Landed, failures: &mut CommitFailures) {
    let mut claimed: HashSet<&Path> = HashSet::new();
    let mut staged: Vec<(StagedLink, &Path)> = Vec::new();
    for (place, target) in &landed.hard_links {
        let Some(existing) = landed.files.get(target) else {
            failures.note("hard link target missing");
            continue;
        };
        // Claimed only once the target is known, so a link to a missing target
        // does not keep a valid one to the same destination from being made.
        if !claimed.insert(place.canonical.as_path()) {
            continue;
        }
        // Renaming a link over the file it links to leaves a stray link
        // behind and replaces nothing.
        if *existing == place.canonical {
            failures.note("hard link onto its own target");
            continue;
        }
        match stage_hard_link(existing, &place.canonical) {
            Ok(link) => staged.push((link, place.canonical.as_path())),
            Err(_) => failures.note("hard link"),
        }
    }
    for (link, destination) in staged {
        if land_staged_link(link, destination).is_err() {
            failures.note("hard link");
        }
    }
}

/// Whether the sorted `paths`, which include `path`, hold another path equal
/// to or below it.
///
/// Paths sort component by component, so everything below `path` comes
/// straight after it.
fn another_at_or_below(paths: &[&Path], path: &Path) -> bool {
    let first = paths.partition_point(|other| *other < path);
    paths
        .get(first.saturating_add(1))
        .is_some_and(|other| other.starts_with(path))
}

/// The paths of every landed entry, sorted, as [`another_at_or_below`] needs.
fn sorted_paths<'a>(
    landed: &'a Landed,
    path_of: impl Fn(&'a Placement) -> &'a Path,
) -> Vec<&'a Path> {
    let mut paths: Vec<&Path> = landed.places.values().map(path_of).collect();
    paths.sort_unstable();
    paths
}

/// The path a symlink holds, or `None` when it cannot be worked out.
fn symlink_target(
    source: &LinkSource,
    place: &Placement,
    places: &HashMap<SafeString, Placement>,
) -> Option<PathBuf> {
    match source {
        LinkSource::Relative(target) => {
            relative_link_target(place.canonical.parent()?, &places.get(target)?.canonical)
        }
        LinkSource::Absolute(target) => Some(places.get(target)?.lexical.clone()),
        LinkSource::Path(path) => Some(path.clone()),
        LinkSource::Hard(_) => None,
    }
}

/// Make the symbolic links, and record each one made in `session_symlinks`.
/// Returns the places of the links that were made.
///
/// A symlink whose destination is, or contains, the destination of another
/// entry would redirect where that entry was written, so it is refused: the
/// entry was already written through the path the symlink would now stand on.
fn make_symlinks<'a>(
    landed: &'a Landed,
    session_symlinks: &mut Vec<PathBuf>,
    failures: &mut CommitFailures,
) -> Vec<&'a Placement> {
    let lexical = sorted_paths(landed, |place| place.lexical.as_path());
    let canonical = sorted_paths(landed, |place| place.canonical.as_path());
    let mut made = Vec::new();
    for (place, source) in &landed.symlinks {
        if another_at_or_below(&lexical, &place.lexical)
            || another_at_or_below(&canonical, &place.canonical)
        {
            failures.note("symlink over another entry");
            continue;
        }
        let Some(target) = symlink_target(source, place, &landed.places) else {
            failures.note("symlink target");
            continue;
        };
        if replace_with_symlink(&target, &place.canonical).is_err() {
            failures.note("symlink");
            continue;
        }
        session_symlinks.push(place.lexical.clone());
        made.push(place);
    }
    made
}

/// Apply the metadata that is not set on a file's own handle: directories,
/// deepest first (by canonical path, so an alias inside home cannot put a
/// parent ahead of its real child) so a directory's mode never stops its
/// contents being set,
/// and the modification time of the symlinks made. Errors are ignored; a
/// directory is skipped if it is, or lies below, a symlink this session made,
/// or (on Unix) is no longer a directory this session made.
fn apply_metadata(
    landed: &Landed,
    made: &[&Placement],
    root: Option<&DestinationRoot>,
    created_directories: &HashSet<DirectoryKey>,
    session_symlinks: &[PathBuf],
) {
    for place in made {
        if let Some(nanos) = place.metadata.mtime {
            apply_symlink_mtime(&place.canonical, nanos);
        }
    }
    let Some(root) = root else { return };
    let links: HashSet<&Path> = session_symlinks.iter().map(PathBuf::as_path).collect();
    let mut directories: Vec<&Placement> = landed.directories.iter().collect();
    directories.sort_by_key(|place| Reverse(place.canonical.components().count()));
    for place in directories {
        if place
            .lexical
            .ancestors()
            .any(|ancestor| links.contains(ancestor))
        {
            continue;
        }
        apply_directory_metadata(&place.canonical, root, created_directories, place.metadata);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    use freminal_common::buffer_states::file_transfer::SafeString;

    use super::*;
    use crate::terminal_handler::file_transfer::fs_metadata::EntryMetadata;

    fn sid(text: &str) -> SafeString {
        SafeString::new(text).expect("safe string")
    }

    #[test]
    fn a_path_below_another_is_found_but_a_longer_sibling_name_is_not() {
        let mut paths: Vec<&Path> = [
            "/h/a", "/h/a/b", "/h/a/b/c", "/h/a.txt", "/h/ab", "/h/b", "/h/b/f",
        ]
        .map(Path::new)
        .to_vec();
        paths.sort_unstable();
        let below = |path: &str| another_at_or_below(&paths, Path::new(path));
        assert!(below("/h/a"));
        assert!(below("/h/a/b"));
        assert!(!below("/h/a/b/c"), "nothing below the deepest");
        assert!(!below("/h/a.txt"), "a name that only starts like it");
        assert!(!below("/h/ab"));
        assert!(below("/h/b"));
    }

    #[test]
    fn a_second_entry_at_the_same_path_counts_as_another() {
        let mut paths: Vec<&Path> = ["/h/x", "/h/x", "/h/y"].map(Path::new).to_vec();
        paths.sort_unstable();
        assert!(another_at_or_below(&paths, Path::new("/h/x")));
        assert!(!another_at_or_below(&paths, Path::new("/h/y")));
    }

    #[test]
    fn symlink_targets_are_worked_out_from_the_files_they_name() {
        let place = |lexical: &str, canonical: &str| Placement {
            lexical: PathBuf::from(lexical),
            canonical: PathBuf::from(canonical),
            metadata: EntryMetadata::default(),
        };
        let mut places = HashMap::new();
        places.insert(sid("t"), place("/home/u/data/t", "/real/u/data/t"));
        let link = place("/home/u/links/l", "/real/u/links/l");

        assert_eq!(
            symlink_target(&LinkSource::Relative(sid("t")), &link, &places),
            Some(PathBuf::from("../data/t")),
            "from the directory the link is really in"
        );
        assert_eq!(
            symlink_target(&LinkSource::Absolute(sid("t")), &link, &places),
            Some(PathBuf::from("/home/u/data/t")),
            "the path the user would type"
        );
        assert_eq!(
            symlink_target(&LinkSource::Path(PathBuf::from("a/b")), &link, &places),
            Some(PathBuf::from("a/b"))
        );
        assert_eq!(
            symlink_target(&LinkSource::Relative(sid("missing")), &link, &places),
            None
        );
        assert_eq!(
            symlink_target(&LinkSource::Hard(sid("t")), &link, &places),
            None
        );
    }
}
