// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Copies of a session file that is about to be replaced by something less.
//!
//! Auto-save writes back to the file the last session is restored from. When
//! that file could not be read, or some of its panes did not start, the next
//! save would replace the only record of the user's arrangement, so the file is
//! copied first: beside the original, under a name that says what it is and
//! when it was made.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use freminal_common::layout::Layout;
use time::OffsetDateTime;
use tracing::{error, info, warn};

use super::FreminalGui;

/// How many copies are kept.
const COPIES_KEPT: usize = 5;

/// How a copy's file name begins.
const NAME_PREFIX: &str = "last_session-backup-";

/// How a copy's file name ends. Not `.toml`, so the layout library does not
/// list copies as layouts.
const NAME_SUFFIX: &str = "-UTC.toml.bak";

/// The shape of the time between them; `0` stands for any digit.
const TIME_SHAPE: &[u8] = b"0000-00-00_00-00-00";

/// Whether the session file must be copied before a save replaces it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SessionCopyNeed {
    /// No copy is needed.
    NotNeeded,
    /// A copy is needed: the next frame with a live window makes it, or the
    /// next save if that comes first.
    Needed,
    /// Making the copy failed: only the next save tries again.
    RetryAtSave,
}

/// Whether a save may replace the session file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SessionFile {
    /// Nothing in it is worth keeping, or a copy exists.
    Replaceable,
    /// It holds something that could not be copied.
    MustStay,
}

/// What [`keep_copy`] did.
#[derive(Debug, PartialEq, Eq)]
enum KeptCopy {
    /// The file was copied to this path.
    Written(PathBuf),
    /// The newest copy, at this path, already holds the same bytes.
    AlreadyKept(PathBuf),
    /// There is no session file, or it holds no windows.
    NothingToKeep,
}

/// Copy the session file at `session`, naming the copy after `now`, and delete
/// the oldest copies beyond [`COPIES_KEPT`].
///
/// A file that holds no windows is not copied, and neither is one identical to
/// the newest copy: a failure that repeats at every launch would otherwise push
/// the copies worth having out. An older copy with the same bytes is replaced
/// by the new one for the same reason.
fn keep_copy(session: &Path, now: SystemTime) -> std::io::Result<KeptCopy> {
    let contents = match std::fs::read(session) {
        Ok(contents) => contents,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(KeptCopy::NothingToKeep),
        Err(e) => return Err(e),
    };
    if holds_no_windows(session, &contents) {
        return Ok(KeptCopy::NothingToKeep);
    }

    let dir = session.parent().unwrap_or_else(|| Path::new(""));
    let mut identical = existing_copies(dir)?;
    let newest = identical.last().cloned();
    identical.retain(|copy| std::fs::read(copy).is_ok_and(|kept| kept == contents));
    if let Some(newest) = newest
        && identical.contains(&newest)
    {
        return Ok(KeptCopy::AlreadyKept(newest));
    }

    let copy = write_new_copy(dir, now, &contents)?;
    for older in &identical {
        remove_copy(older);
    }
    remove_oldest_copies(dir, &copy);
    Ok(KeptCopy::Written(copy))
}

/// Whether `contents` is a readable layout with no windows in it.
fn holds_no_windows(session: &Path, contents: &[u8]) -> bool {
    std::str::from_utf8(contents).is_ok_and(|text| {
        Layout::from_str_content(session, text)
            .and_then(|layout| layout.resolve())
            .is_ok_and(|resolved| resolved.windows.is_empty())
    })
}

/// The file name of a copy made at `at`.
fn copy_name(at: SystemTime) -> String {
    let at = OffsetDateTime::from(at);
    format!(
        "{NAME_PREFIX}{:04}-{:02}-{:02}_{:02}-{:02}-{:02}{NAME_SUFFIX}",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    )
}

/// Whether `name` is exactly a name [`copy_name`] gives.
fn is_copy_name(name: &str) -> bool {
    name.strip_prefix(NAME_PREFIX)
        .and_then(|rest| rest.strip_suffix(NAME_SUFFIX))
        .is_some_and(|time| {
            time.len() == TIME_SHAPE.len()
                && time.bytes().zip(TIME_SHAPE).all(|(byte, shape)| {
                    if *shape == b'0' {
                        byte.is_ascii_digit()
                    } else {
                        byte == *shape
                    }
                })
        })
}

/// Every copy in `dir`, oldest first. Their names sort by time.
fn existing_copies(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut copies = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(is_copy_name) && entry.file_type()?.is_file() {
            copies.push(entry.path());
        }
    }
    copies.sort();
    Ok(copies)
}

/// Write `contents` to a file in `dir` named after `now`, or after the first
/// later second whose name is free. An existing file is never replaced, and a
/// copy that could not be written whole is removed.
fn write_new_copy(dir: &Path, now: SystemTime, contents: &[u8]) -> std::io::Result<PathBuf> {
    let mut at = now;
    loop {
        let path = dir.join(copy_name(at));
        match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                if let Err(e) = file.write_all(contents).and_then(|()| file.sync_all()) {
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                at += Duration::from_secs(1);
            }
            Err(e) => return Err(e),
        }
    }
}

/// Delete the oldest copies in `dir` so that `just_written` and the newest
/// others make [`COPIES_KEPT`]. `just_written` always stays, even when a clock
/// that was set back makes its name the oldest.
fn remove_oldest_copies(dir: &Path, just_written: &Path) {
    let mut others = match existing_copies(dir) {
        Ok(copies) => copies,
        Err(e) => {
            warn!("cannot list the session copies in {}: {e}", dir.display());
            return;
        }
    };
    others.retain(|copy| copy != just_written);
    let excess = others.len().saturating_sub(COPIES_KEPT - 1);
    for copy in others.iter().take(excess) {
        remove_copy(copy);
    }
}

fn remove_copy(copy: &Path) {
    if let Err(e) = std::fs::remove_file(copy) {
        warn!("cannot delete the session copy {}: {e}", copy.display());
    }
}

/// `path` for a message, with the file name first: a message that is cut short
/// loses the folder rather than the name.
fn name_first(path: &Path) -> String {
    match (path.file_name(), path.parent()) {
        (Some(name), Some(dir)) => format!("{} in {}", name.display(), dir.display()),
        _ => path.display().to_string(),
    }
}

impl FreminalGui {
    /// Record that the session file holds more than this run could open, so it
    /// is copied before a save replaces it.
    pub(super) fn request_session_copy(&self) {
        if self.session_copy.get() == SessionCopyNeed::NotNeeded {
            self.session_copy.set(SessionCopyNeed::Needed);
        }
    }

    /// Make a needed copy as soon as a window can show the message about it.
    ///
    /// Called every frame, so a copy that failed is left for the next save to
    /// try again. With no live window nothing is saved either.
    pub(super) fn poll_session_copy(&mut self) {
        if self.session_copy.get() == SessionCopyNeed::Needed && self.has_live_window() {
            self.copy_session_if_needed();
        }
    }

    /// Copy the session file if that is needed, tell the user where the copy
    /// is, and say whether a save may now replace the file.
    pub(super) fn copy_session_if_needed(&mut self) -> SessionFile {
        let need = self.session_copy.get();
        if need == SessionCopyNeed::NotNeeded {
            return SessionFile::Replaceable;
        }
        let Some(session) = self.last_session_path() else {
            return SessionFile::Replaceable;
        };
        match keep_copy(&session, SystemTime::now()) {
            Ok(kept) => {
                self.session_copy.set(SessionCopyNeed::NotNeeded);
                if let KeptCopy::Written(copy) | KeptCopy::AlreadyKept(copy) = kept {
                    // It holds every pane and waiting window of the session, so
                    // none of them asks for another.
                    self.restored_session.note_copied();
                    self.take_waiting_session_windows();
                    info!("The last session is kept in {}", copy.display());
                    self.push_error_toast(
                        "Last session is incomplete",
                        Some(format!("A copy is kept: {}", name_first(&copy))),
                    );
                }
                SessionFile::Replaceable
            }
            Err(e) => {
                error!("cannot copy {}: {e}", session.display());
                self.session_copy.set(SessionCopyNeed::RetryAtSave);
                if need == SessionCopyNeed::Needed {
                    self.push_error_toast(
                        "Session is not being saved",
                        Some(format!(
                            "The last one cannot be copied first: {e}. It is {}",
                            name_first(&session)
                        )),
                    );
                }
                SessionFile::MustStay
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE_PANE: &str = "[[windows]]\n[[windows.tabs]]\n[[windows.tabs.panes]]\nid = \"a\"\n";

    /// A folder holding a session file with `contents`.
    fn folder_with(contents: impl AsRef<[u8]>) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let session = dir.path().join("last_session.toml");
        std::fs::write(&session, contents).expect("write the session");
        (dir, session)
    }

    /// 2026-12-27 14:03:22 UTC, and `seconds` later.
    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_380_202 + seconds)
    }

    fn copies(dir: &tempfile::TempDir) -> Vec<String> {
        existing_copies(dir.path())
            .expect("list")
            .iter()
            .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_copy_is_named_for_what_it_is_and_when_it_was_made() {
        let (dir, session) = folder_with(ONE_PANE);
        let kept = keep_copy(&session, at(0)).expect("copy");
        let expected = dir
            .path()
            .join("last_session-backup-2026-12-27_14-03-22-UTC.toml.bak");
        assert_eq!(kept, KeptCopy::Written(expected.clone()));
        assert_eq!(std::fs::read_to_string(expected).unwrap(), ONE_PANE);
        assert!(session.is_file(), "the original stays");
    }

    #[test]
    fn copies_are_not_listed_as_layouts() {
        let (dir, session) = folder_with(ONE_PANE);
        keep_copy(&session, at(0)).expect("copy");
        let (layouts, errors) = freminal_common::layout::discover_layouts_with_errors(dir.path());
        assert_eq!(layouts.len(), 1, "only the session itself");
        assert_eq!(errors.len(), 0);
    }

    /// Whatever cannot be read as a layout is kept byte for byte, text or not.
    #[test]
    fn an_unreadable_file_is_copied_as_it_is() {
        for contents in [&b"not = = toml"[..], b"\xff\xfe[[windows]]"] {
            let (_dir, session) = folder_with(contents);
            let KeptCopy::Written(copy) = keep_copy(&session, at(0)).expect("copy") else {
                panic!("a copy is written");
            };
            assert_eq!(std::fs::read(copy).unwrap(), contents);
        }
    }

    #[test]
    fn a_session_without_windows_is_not_copied() {
        for contents in ["", "\n", "[layout]\nname = \"Last Session\"\n"] {
            let (dir, session) = folder_with(contents);
            assert_eq!(
                keep_copy(&session, at(0)).expect("no error"),
                KeptCopy::NothingToKeep
            );
            assert_eq!(copies(&dir).len(), 0);
        }
    }

    #[test]
    fn a_missing_session_needs_no_copy() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(
            keep_copy(&dir.path().join("last_session.toml"), at(0)).expect("no error"),
            KeptCopy::NothingToKeep
        );
    }

    /// A failure that repeats at every launch must not push the older copies
    /// out with more of the same.
    #[test]
    fn a_file_identical_to_the_newest_copy_is_not_copied_again() {
        let (dir, session) = folder_with("older = = one");
        keep_copy(&session, at(0)).expect("copy");
        std::fs::write(&session, ONE_PANE).unwrap();
        let KeptCopy::Written(newest) = keep_copy(&session, at(1)).expect("copy") else {
            panic!("different contents are copied");
        };
        for launch in 2..12 {
            assert_eq!(
                keep_copy(&session, at(launch)).expect("no error"),
                KeptCopy::AlreadyKept(newest.clone())
            );
        }
        assert_eq!(copies(&dir).len(), 2, "the older copy is still there");
    }

    #[test]
    fn a_sixth_copy_removes_the_oldest_and_nothing_else() {
        let (dir, session) = folder_with("");
        let others = [
            "last_session-backup-notes.toml.bak",
            "last_session-backup-2026-12-27_14-03-2x-UTC.toml.bak",
            "dev.toml",
        ];
        for name in others {
            std::fs::write(dir.path().join(name), "mine").unwrap();
        }
        for n in 0..6 {
            std::fs::write(&session, format!("bad = = {n}")).unwrap();
            keep_copy(&session, at(n)).expect("copy");
        }
        let expected: Vec<String> = (1..6).map(|n| copy_name(at(n))).collect();
        assert_eq!(copies(&dir), expected);
        for name in others {
            assert!(dir.path().join(name).is_file(), "{name} is not a copy");
        }
    }

    /// With the clock set back, a copy dated in the future stays the newest by
    /// name; launches that keep failing must still not fill the folder.
    #[test]
    fn repeated_copies_after_the_clock_was_set_back_take_one_place() {
        let (dir, session) = folder_with("bad = = later");
        keep_copy(&session, at(1000)).expect("copy");
        std::fs::write(&session, ONE_PANE).unwrap();
        for launch in 0..8 {
            let KeptCopy::Written(copy) = keep_copy(&session, at(launch)).expect("copy") else {
                panic!("the newest by name differs, so a copy is written");
            };
            assert_eq!(std::fs::read_to_string(copy).unwrap(), ONE_PANE);
        }
        assert_eq!(copies(&dir), [copy_name(at(7)), copy_name(at(1000))]);
    }

    /// With the clock set back, the new copy has the oldest name; it is still
    /// the one that was just written, so it stays.
    #[test]
    fn a_copy_just_written_is_never_the_one_removed() {
        let (dir, session) = folder_with("");
        for n in 10..15 {
            std::fs::write(&session, format!("bad = = {n}")).unwrap();
            keep_copy(&session, at(n)).expect("copy");
        }
        std::fs::write(&session, ONE_PANE).unwrap();
        let KeptCopy::Written(copy) = keep_copy(&session, at(0)).expect("copy") else {
            panic!("a copy is written");
        };
        assert!(copy.is_file());
        assert_eq!(copies(&dir).len(), COPIES_KEPT);
    }

    #[test]
    fn two_copies_in_one_second_both_stay() {
        let (dir, session) = folder_with("bad = = 1");
        keep_copy(&session, at(0)).expect("copy");
        std::fs::write(&session, "bad = = 2").unwrap();
        keep_copy(&session, at(0)).expect("copy");
        assert_eq!(copies(&dir), [copy_name(at(0)), copy_name(at(1))]);
    }
}
