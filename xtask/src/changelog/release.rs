// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Folding the unreleased fragments into a version file.
//!
//! `cargo xtask changelog release` turns every file in `changelog.d/` into an
//! `[[entry]]` table of a new `changelog/v<version>.toml`, deletes the
//! fragments and renders `CHANGELOG.md` again.
//!
//! The decisions are pure functions: [`plan_release`] decides whether a release
//! may happen and what the version file says, and [`version_file_text`] writes
//! that file. [`release`] is the thin layer that reads the directories, writes
//! the file and removes the fragments. Deleting is the step that cannot be
//! undone and that can fail partway, so [`release`] first proves the fragment
//! directory can be changed, and if a deletion still fails it names the
//! fragments that remain ([`delete_fragments`]).
//!
//! The version file is written by hand rather than by the `toml` serializer,
//! so that multi-line Markdown stays readable: a literal `'''` string where
//! the text allows it, and an escaped `"""` string where it does not. The
//! highlights are written empty, so `check` fails until a person writes them.

use std::{
    fmt::Write as _,
    fs,
    io::{self, Write},
    path::Path,
};

use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};

use super::{
    check_fragment_file, load_data,
    schema::{date_problem, Entry, Fragment, Patterns, ReleasedVersion, UnfixedAdvisory},
    write_changelog, FRAGMENTS_DIR, VERSIONS_DIR,
};

/// What the maintainer asked `changelog release` to cut.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReleaseRequest {
    /// The version, `0.13.2` or `v0.13.2`.
    pub version: String,
    /// The publication date, `YYYY-MM-DD`.
    pub date: String,
    /// The plan versions the release delivered, stored as given.
    pub roadmap: Vec<String>,
}

/// A release that may go ahead: the file to write and the fragments it absorbs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReleasePlan {
    /// The name of the version file, `v<version>.toml`.
    pub file_name: String,
    /// The text of the version file.
    pub text: String,
    /// The version file as it must read back from `text`.
    pub released: ReleasedVersion,
    /// The fragment files the release replaces, in the order of the entries.
    pub fragment_names: Vec<String>,
}

/// Decide whether `request` may be released over `released` and `fragments`,
/// and if so what to write.
///
/// The fragments are assumed valid; the caller checks them, since a fragment's
/// problems are reported with its path. `released` is what is already in
/// `changelog/`.
///
/// # Errors
///
/// Returns every reason the release is refused: the version is not `SemVer`,
/// the date is not a real date, there are no fragments, or the version is not
/// strictly greater than every released version.
pub fn plan_release(
    request: &ReleaseRequest,
    released: &[ReleasedVersion],
    fragments: &[Fragment],
) -> Result<ReleasePlan, Vec<String>> {
    let mut problems = Vec::new();
    let requested = request
        .version
        .strip_prefix('v')
        .unwrap_or(&request.version);
    let version = match semver::Version::parse(requested) {
        Ok(version) => Some(version),
        Err(error) => {
            problems.push(format!(
                "version {:?} is not valid SemVer: {error}",
                request.version
            ));
            None
        }
    };
    problems.extend(date_problem(&request.date));
    if fragments.is_empty() {
        problems.push(format!(
            "there are no fragments in {FRAGMENTS_DIR}/ to release"
        ));
    }
    if let Some(version) = &version {
        problems.extend(order_problem(version, released));
    }
    let Some(version) = version else {
        return Err(problems);
    };
    if !problems.is_empty() {
        return Err(problems);
    }

    let mut ordered: Vec<&Fragment> = fragments.iter().collect();
    ordered.sort_by(|a, b| {
        a.entry
            .kind
            .cmp(&b.entry.kind)
            .then_with(|| a.file_name.cmp(&b.file_name))
    });
    let version = version.to_string();
    let file = ReleasedVersion {
        version: version.clone(),
        date: request.date.clone(),
        roadmap: request.roadmap.clone(),
        highlights: String::new(),
        // Which published advisories stay unfixed is a person's statement.
        unfixed_advisories: Vec::new(),
        entry: ordered
            .iter()
            .map(|fragment| fragment.entry.clone())
            .collect(),
    };
    let text = version_file_text(&file);
    if ReleasedVersion::parse(&text).as_ref() != Ok(&file) {
        return Err(vec![format!(
            "the version file written for {version} does not read back as the fragments; \
             nothing was changed"
        )]);
    }
    Ok(ReleasePlan {
        file_name: format!("v{version}.toml"),
        text,
        released: file,
        fragment_names: ordered
            .iter()
            .map(|fragment| fragment.file_name.clone())
            .collect(),
    })
}

/// Why `version` cannot follow `released`, or `None` when it is strictly
/// greater than every released version that has a `SemVer` version.
fn order_problem(version: &semver::Version, released: &[ReleasedVersion]) -> Option<String> {
    let latest = released
        .iter()
        .filter_map(|file| semver::Version::parse(&file.version).ok())
        .max()?;
    match version.cmp(&latest) {
        std::cmp::Ordering::Greater => None,
        std::cmp::Ordering::Equal => Some(format!("version {version} has already been released")),
        std::cmp::Ordering::Less => Some(format!(
            "version {version} is not greater than the released version {latest}"
        )),
    }
}

/// The text of a version file, with its keys in the documented order.
///
/// `unfixed_advisories` follows `highlights`, one inline table per line, and is
/// left out when empty.
///
/// The keys of an entry are written as `kind`, `area`, `summary`, `details`,
/// `migration`, `platforms`, `prs`, `issues`, `advisories`, `no_advisory`;
/// those that are absent or empty are left out. Empty `highlights` are written
/// as `''''''`.
#[must_use]
pub fn version_file_text(released: &ReleasedVersion) -> String {
    let mut out = String::new();
    push_line(&mut out, "version", &basic_string(&released.version));
    push_line(&mut out, "date", &basic_string(&released.date));
    if !released.roadmap.is_empty() {
        push_line(&mut out, "roadmap", &string_list(&released.roadmap));
    }
    let highlights = if released.highlights.is_empty() {
        "''''''".to_owned()
    } else {
        text_value(&released.highlights)
    };
    push_line(&mut out, "highlights", &highlights);
    if !released.unfixed_advisories.is_empty() {
        push_line(
            &mut out,
            "unfixed_advisories",
            &unfixed_list(&released.unfixed_advisories),
        );
    }
    for entry in &released.entry {
        out.push_str("\n[[entry]]\n");
        push_entry(&mut out, entry);
    }
    out
}

/// An array with one `{ id = "...", reason = "..." }` per line. An inline
/// table must stay on one line, so both values are basic strings.
fn unfixed_list(advisories: &[UnfixedAdvisory]) -> String {
    let mut out = "[\n".to_owned();
    for advisory in advisories {
        let _ = writeln!(
            out,
            "  {{ id = {}, reason = {} }},",
            basic_string(&advisory.id),
            basic_string(&advisory.reason)
        );
    }
    out.push(']');
    out
}

/// Append the keys of `entry`.
fn push_entry(out: &mut String, entry: &Entry) {
    push_line(out, "kind", &basic_string(entry.kind.slug()));
    push_line(out, "area", &basic_string(entry.area.slug()));
    push_line(out, "summary", &basic_string(&entry.summary));
    if let Some(details) = &entry.details {
        push_line(out, "details", &text_value(details));
    }
    if let Some(migration) = &entry.migration {
        push_line(out, "migration", &text_value(migration));
    }
    if !entry.platforms.is_empty() {
        let names: Vec<String> = entry
            .platforms
            .iter()
            .map(|platform| basic_string(platform.slug()))
            .collect();
        push_line(out, "platforms", &format!("[{}]", names.join(", ")));
    }
    if !entry.prs.is_empty() {
        push_line(out, "prs", &number_list(&entry.prs));
    }
    if !entry.issues.is_empty() {
        push_line(out, "issues", &number_list(&entry.issues));
    }
    if !entry.advisories.is_empty() {
        push_line(out, "advisories", &string_list(&entry.advisories));
    }
    if let Some(reason) = &entry.no_advisory {
        push_line(out, "no_advisory", &text_value(reason));
    }
}

/// Append `key = value` and a newline.
fn push_line(out: &mut String, key: &str, value: &str) {
    out.push_str(key);
    out.push_str(" = ");
    out.push_str(value);
    out.push('\n');
}

/// `[1, 2]`.
fn number_list(numbers: &[u64]) -> String {
    let items: Vec<String> = numbers.iter().map(ToString::to_string).collect();
    format!("[{}]", items.join(", "))
}

/// `["a", "b"]`.
fn string_list(strings: &[String]) -> String {
    let items: Vec<String> = strings.iter().map(|text| basic_string(text)).collect();
    format!("[{}]", items.join(", "))
}

/// Markdown text as a TOML value: a basic string when it is one line, and a
/// multi-line string when it is not. The multi-line string is a literal
/// (`'''`) one whenever the text can be written in it unchanged.
///
/// The newline right after the opening delimiter is not part of the value, so
/// the text is written after it as it is.
fn text_value(text: &str) -> String {
    if !text.contains('\n') {
        return basic_string(text);
    }
    if can_be_literal(text) {
        format!("'''\n{text}'''")
    } else {
        let lines: Vec<String> = text.split('\n').map(escape_basic).collect();
        format!("\"\"\"\n{}\"\"\"", lines.join("\n"))
    }
}

/// Whether `text` can sit inside a multi-line literal string as it is: no
/// `'''` to end the string early, and no control character other than a tab or
/// a newline (a carriage return included).
fn can_be_literal(text: &str) -> bool {
    !text.contains("'''")
        && text
            .chars()
            .all(|c| c == '\n' || c == '\t' || !c.is_ascii_control())
}

/// `text` as a one-line TOML basic string, quotes included.
fn basic_string(text: &str) -> String {
    format!("\"{}\"", escape_basic(text))
}

/// `text` with every character a basic string cannot hold written as an escape.
fn escape_basic(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_ascii_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}

/// `cargo xtask changelog release`: fold the fragments under `root` into a
/// version file.
///
/// Nothing is changed when the release is refused, and that includes a fragment
/// directory that cannot be written to: the version file is written only once
/// the fragments are known to be deletable. The version file is then written
/// and read back before any fragment is deleted, and `CHANGELOG.md` is rendered
/// last.
///
/// # Errors
///
/// Returns the refusal, with every reason, or the I/O error that stopped the
/// release.
pub fn release(root: &Path, request: &ReleaseRequest) -> Result<()> {
    let patterns = Patterns::new().wrap_err("a changelog pattern does not compile")?;
    let (fragment_files, mut problems) = super::read_directory(root, FRAGMENTS_DIR)?;
    for file in &fragment_files {
        problems.extend(check_fragment_file(file, &patterns));
    }
    if !problems.is_empty() {
        bail!(
            "changelog release refused; fix the fragments first:\n{}",
            problems
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    let data = load_data(root)?;
    let plan = plan_release(request, &data.versions, &data.fragments)
        .map_err(|reasons| eyre!("changelog release refused:\n{}", reasons.join("\n")))?;

    let relative = format!("{VERSIONS_DIR}/{}", plan.file_name);
    let path = root.join(&relative);
    if path
        .try_exists()
        .wrap_err_with(|| format!("failed to inspect {relative}"))?
    {
        bail!("changelog release refused:\n{relative} already exists");
    }

    ensure_fragments_deletable(root)?;
    fs::create_dir_all(root.join(VERSIONS_DIR))
        .wrap_err_with(|| format!("failed to create {VERSIONS_DIR}/"))?;
    write_new_file(&path, &plan.text).wrap_err_with(|| format!("failed to write {relative}"))?;
    if let Err(error) = verify_written(&path, &plan.released) {
        // Leave nothing behind, so the fragments and the tree stay as they were.
        let _removed = fs::remove_file(&path);
        return Err(error.wrap_err(format!("{relative} was removed; no fragment was deleted")));
    }

    delete_fragments(&relative, &plan.fragment_names, |name| {
        fs::remove_file(root.join(FRAGMENTS_DIR).join(name))
    })?;
    write_changelog(root)?;
    tracing::info!(
        "changelog: wrote {relative} from {} fragment(s); write its `highlights` before committing",
        plan.fragment_names.len()
    );
    Ok(())
}

/// Check that files can be created and deleted in `changelog.d/` by doing it
/// to a scratch file, so a read-only directory is found before the version file
/// is written rather than after.
fn ensure_fragments_deletable(root: &Path) -> Result<()> {
    let probe = root
        .join(FRAGMENTS_DIR)
        .join(format!(".release-probe-{}", std::process::id()));
    write_new_file(&probe, "")
        .and_then(|()| fs::remove_file(&probe))
        .wrap_err_with(|| {
            format!(
                "{FRAGMENTS_DIR}/ cannot be changed, so its fragments could not be deleted; \
                 nothing was written"
            )
        })
}

/// Delete each fragment in `names` with `delete`, stopping at the first failure.
///
/// The version file already holds every fragment by then, so a failure leaves
/// the fragments that were not deleted to be removed by hand; the error names
/// them, and `version_file` as the file that contains them.
fn delete_fragments(
    version_file: &str,
    names: &[String],
    mut delete: impl FnMut(&str) -> io::Result<()>,
) -> Result<()> {
    for (index, name) in names.iter().enumerate() {
        if let Err(error) = delete(name) {
            let remaining = names[index..]
                .iter()
                .map(|name| format!("  {FRAGMENTS_DIR}/{name}"))
                .collect::<Vec<_>>()
                .join("\n");
            return Err(error).wrap_err(format!(
                "failed to delete {FRAGMENTS_DIR}/{name}.\n{version_file} already contains \
                 every fragment, so delete these by hand (a second release would record them \
                 again), then run `cargo xtask changelog render`:\n{remaining}"
            ));
        }
    }
    Ok(())
}

/// Create `path`, failing if it exists, and write `text` to it.
fn write_new_file(path: &Path, text: &str) -> io::Result<()> {
    write_new_file_with(path, |file| {
        file.write_all(text.as_bytes())?;
        file.sync_all()
    })
}

/// Create `path`, failing if it exists, and fill it with `write_contents`.
///
/// If `write_contents` fails the new file is removed, so a failed write
/// leaves nothing behind: an empty or partial version file would make the
/// next release refuse, and a stray probe would sit in `changelog.d/`. The
/// error returned is the one `write_contents` produced; if the removal also
/// failed, that is added to its message.
fn write_new_file_with(
    path: &Path,
    write_contents: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    let Err(error) = write_contents(&mut file) else {
        return Ok(());
    };
    drop(file);
    match fs::remove_file(path) {
        Ok(()) => Err(error),
        Err(cleanup) => Err(io::Error::new(
            error.kind(),
            format!(
                "{error}; additionally failed to remove {}: {cleanup}",
                path.display()
            ),
        )),
    }
}

/// Read the file at `path` back and check it holds `expected`.
fn verify_written(path: &Path, expected: &ReleasedVersion) -> Result<()> {
    let text = fs::read_to_string(path).wrap_err("failed to read the version file back")?;
    let parsed = ReleasedVersion::parse(&text)
        .map_err(|error| eyre!("the version file does not parse: {error}"))?;
    if &parsed != expected {
        bail!("the version file does not hold the entries that were written");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::super::{check_all, VERSIONS_DIR};
    use super::*;
    use crate::changelog::schema::{Area, Kind, Platform};

    const RELEASED: &str = "version = \"0.13.1\"\ndate = \"2026-12-10\"\n\
                            highlights = \"The previous release.\"\n\n\
                            [[entry]]\nkind = \"added\"\narea = \"cli\"\n\
                            summary = \"Adds a thing.\"\n";

    fn request(version: &str) -> ReleaseRequest {
        ReleaseRequest {
            version: version.to_owned(),
            date: "2026-12-14".to_owned(),
            roadmap: Vec::new(),
        }
    }

    fn fragment_text(kind: &str, summary: &str) -> String {
        format!("kind = \"{kind}\"\narea = \"terminal\"\nsummary = \"{summary}\"\n")
    }

    /// A repository with one released version and the given fragments.
    fn repository(fragments: &[(&str, String)]) -> tempfile::TempDir {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(VERSIONS_DIR)).unwrap();
        fs::create_dir_all(dir.path().join(FRAGMENTS_DIR)).unwrap();
        fs::write(dir.path().join(VERSIONS_DIR).join("v0.13.1.toml"), RELEASED).unwrap();
        write_changelog(dir.path()).unwrap();
        for (name, text) in fragments {
            fs::write(dir.path().join(FRAGMENTS_DIR).join(name), text).unwrap();
        }
        dir
    }

    #[test]
    fn a_failed_fill_removes_the_new_file_and_returns_the_original_error() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("new.toml");
        let error = write_new_file_with(&path, |file| {
            file.write_all(b"partial")?;
            Err(io::Error::new(io::ErrorKind::StorageFull, "disk is full"))
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert_eq!(error.to_string(), "disk is full");
        assert!(!path.exists());
    }

    /// Unix only: Windows will not remove a file that is still open.
    #[cfg(unix)]
    #[test]
    fn a_failed_fill_that_cannot_be_cleaned_up_reports_both_failures() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("new.toml");
        let error = write_new_file_with(&path, |_file| {
            // Replace the file with a non-empty directory, which
            // `remove_file` cannot remove.
            fs::remove_file(&path)?;
            fs::create_dir(&path)?;
            fs::write(path.join("inner"), "x")?;
            Err(io::Error::new(io::ErrorKind::StorageFull, "disk is full"))
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        let message = error.to_string();
        assert!(message.starts_with("disk is full"), "{message}");
        assert!(
            message.contains("additionally failed to remove"),
            "{message}"
        );
        assert!(path.is_dir());
    }

    #[test]
    fn a_successful_fill_keeps_the_new_file() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("new.toml");
        write_new_file(&path, "text").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "text");
    }

    #[test]
    fn writing_over_an_existing_file_is_refused_and_leaves_it_alone() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("new.toml");
        fs::write(&path, "old").unwrap();
        let error = write_new_file_with(&path, |_| Ok(())).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
    }

    #[test]
    fn the_writability_probe_leaves_nothing_behind() {
        let dir = repository(&[]);
        ensure_fragments_deletable(dir.path()).unwrap();
        assert!(snapshot(&dir.path().join(FRAGMENTS_DIR)).is_empty());
    }

    /// Every file under `root` with its contents.
    fn snapshot(root: &Path) -> BTreeMap<PathBuf, String> {
        fn walk(dir: &Path, found: &mut BTreeMap<PathBuf, String>) {
            for item in fs::read_dir(dir).unwrap() {
                let path = item.unwrap().path();
                if path.is_dir() {
                    walk(&path, found);
                } else {
                    found.insert(path.clone(), fs::read_to_string(&path).unwrap());
                }
            }
        }
        let mut found = BTreeMap::new();
        walk(root, &mut found);
        found
    }

    fn refusal(root: &Path, request: &ReleaseRequest) -> String {
        let error = release(root, request).unwrap_err();
        format!("{error:#}")
    }

    fn entry_of(extra: &str) -> Entry {
        toml::from_str(&format!(
            "kind = \"fixed\"\narea = \"terminal\"\nsummary = \"Something works.\"\n{extra}"
        ))
        .unwrap()
    }

    fn version_with(entries: Vec<Entry>) -> ReleasedVersion {
        ReleasedVersion {
            version: "1.2.3".to_owned(),
            date: "2026-01-02".to_owned(),
            roadmap: Vec::new(),
            highlights: "Highlights.".to_owned(),
            unfixed_advisories: Vec::new(),
            entry: entries,
        }
    }

    #[test]
    fn a_release_folds_the_fragments_into_a_version_file() {
        let dir = repository(&[
            ("b-fix.toml", fragment_text("fixed", "Fixes B.")),
            ("a-fix.toml", fragment_text("fixed", "Fixes A.")),
            ("new.toml", fragment_text("added", "Adds a thing.")),
            ("gone.toml", fragment_text("removed", "Removes a thing.")),
        ]);

        release(dir.path(), &request("0.13.2")).unwrap();

        let written = fs::read_to_string(dir.path().join("changelog/v0.13.2.toml")).unwrap();
        assert_eq!(
            written,
            "version = \"0.13.2\"\n\
             date = \"2026-12-14\"\n\
             highlights = ''''''\n\
             \n\
             [[entry]]\n\
             kind = \"added\"\n\
             area = \"terminal\"\n\
             summary = \"Adds a thing.\"\n\
             \n\
             [[entry]]\n\
             kind = \"fixed\"\n\
             area = \"terminal\"\n\
             summary = \"Fixes A.\"\n\
             \n\
             [[entry]]\n\
             kind = \"fixed\"\n\
             area = \"terminal\"\n\
             summary = \"Fixes B.\"\n\
             \n\
             [[entry]]\n\
             kind = \"removed\"\n\
             area = \"terminal\"\n\
             summary = \"Removes a thing.\"\n"
        );
        assert_eq!(
            snapshot(&dir.path().join(FRAGMENTS_DIR)),
            BTreeMap::new(),
            "every fragment is deleted"
        );

        let changelog = fs::read_to_string(dir.path().join("CHANGELOG.md")).unwrap();
        assert!(changelog.contains("## 0.13.2 — 2026-12-14"));
        assert!(changelog.contains("Fixes A."));
        assert!(!changelog.contains("## Unreleased"));

        let problems = check_all(dir.path()).unwrap();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].path, "changelog/v0.13.2.toml");
        assert!(problems[0].message.contains("`highlights` is empty"));
    }

    #[test]
    fn a_failed_deletion_names_the_fragments_that_remain() {
        let names: Vec<String> = ["a.toml", "b.toml", "c.toml"]
            .iter()
            .map(ToString::to_string)
            .collect();
        let mut deleted = Vec::new();
        let error = delete_fragments("changelog/v1.0.0.toml", &names, |name| {
            if name == "b.toml" {
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied"))
            } else {
                deleted.push(name.to_owned());
                Ok(())
            }
        })
        .unwrap_err();

        assert_eq!(deleted, ["a.toml"], "deletion stops at the first failure");
        let message = format!("{error:#}");
        assert!(
            message.contains("failed to delete changelog.d/b.toml"),
            "{message}"
        );
        assert!(message.contains("denied"), "{message}");
        assert!(message.contains("by hand"), "{message}");
        assert!(
            message.contains("changelog/v1.0.0.toml already contains"),
            "{message}"
        );
        assert!(
            message.contains("  changelog.d/b.toml\n  changelog.d/c.toml"),
            "{message}"
        );
        assert!(!message.contains("  changelog.d/a.toml"), "{message}");
    }

    #[test]
    fn deleting_every_fragment_succeeds_in_order() {
        let names = vec!["a.toml".to_owned(), "b.toml".to_owned()];
        let mut seen = Vec::new();
        delete_fragments("changelog/v1.0.0.toml", &names, |name| {
            seen.push(name.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, ["a.toml", "b.toml"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_fragment_directory_that_cannot_be_changed_is_refused_before_anything_is_written() {
        use std::os::unix::fs::PermissionsExt;

        let dir = repository(&[("new.toml", fragment_text("added", "Adds a thing."))]);
        let fragments = dir.path().join(FRAGMENTS_DIR);
        fs::set_permissions(&fragments, fs::Permissions::from_mode(0o555)).unwrap();
        // A superuser ignores the mode, so there is nothing to test.
        let superuser = fs::write(fragments.join(".probe"), "").is_ok();
        let before = snapshot(dir.path());
        let result = release(dir.path(), &request("0.13.2"));
        let after = snapshot(dir.path());
        fs::set_permissions(&fragments, fs::Permissions::from_mode(0o755)).unwrap();
        if superuser {
            return;
        }

        let message = format!("{:#}", result.unwrap_err());
        assert!(message.contains("cannot be changed"), "{message}");
        assert!(message.contains("nothing was written"), "{message}");
        assert_eq!(after, before, "a refusal changes nothing");
        assert!(!dir.path().join("changelog/v0.13.2.toml").exists());
    }

    #[test]
    fn a_release_leaves_no_probe_file_behind() {
        let dir = repository(&[("new.toml", fragment_text("added", "Adds a thing."))]);
        release(dir.path(), &request("0.13.2")).unwrap();
        assert_eq!(snapshot(&dir.path().join(FRAGMENTS_DIR)), BTreeMap::new());
    }

    #[test]
    fn the_version_may_carry_a_leading_v() {
        let dir = repository(&[("new.toml", fragment_text("added", "Adds a thing."))]);
        release(dir.path(), &request("v0.14.0")).unwrap();
        assert!(dir.path().join("changelog/v0.14.0.toml").is_file());
    }

    #[test]
    fn a_prerelease_is_greater_than_the_last_stable_release() {
        let dir = repository(&[("new.toml", fragment_text("added", "Adds a thing."))]);
        release(dir.path(), &request("0.14.0-beta.1")).unwrap();
        assert!(dir.path().join("changelog/v0.14.0-beta.1.toml").is_file());
    }

    #[test]
    fn the_roadmap_flag_is_written_as_given() {
        let dir = repository(&[("new.toml", fragment_text("added", "Adds a thing."))]);
        let mut asked = request("0.13.2");
        asked.roadmap = vec!["v0.13.2".to_owned(), "v0.13.3".to_owned()];
        release(dir.path(), &asked).unwrap();

        let written = fs::read_to_string(dir.path().join("changelog/v0.13.2.toml")).unwrap();
        assert!(
            written.starts_with(
                "version = \"0.13.2\"\ndate = \"2026-12-14\"\n\
                 roadmap = [\"v0.13.2\", \"v0.13.3\"]\nhighlights = ''''''\n"
            ),
            "{written}"
        );
        let parsed = ReleasedVersion::parse(&written).unwrap();
        assert_eq!(parsed.roadmap, ["v0.13.2", "v0.13.3"]);
    }

    #[test]
    fn without_a_roadmap_the_key_is_left_out() {
        let dir = repository(&[("new.toml", fragment_text("added", "Adds a thing."))]);
        release(dir.path(), &request("0.13.2")).unwrap();
        let written = fs::read_to_string(dir.path().join("changelog/v0.13.2.toml")).unwrap();
        assert!(!written.contains("roadmap"));
    }

    /// Run a release that must be refused, and check it changed nothing.
    fn assert_refused(dir: &tempfile::TempDir, asked: &ReleaseRequest, reason: &str) {
        let before = snapshot(dir.path());
        let message = refusal(dir.path(), asked);
        assert!(message.contains(reason), "{message:?} lacks {reason:?}");
        assert_eq!(snapshot(dir.path()), before, "a refusal changes nothing");
    }

    #[test]
    fn a_version_that_is_not_semver_is_refused() {
        let dir = repository(&[("new.toml", fragment_text("added", "Adds a thing."))]);
        assert_refused(&dir, &request("0.14"), "is not valid SemVer");
        assert_refused(&dir, &request("vv0.14.0"), "is not valid SemVer");
        assert_refused(&dir, &request("next"), "is not valid SemVer");
    }

    #[test]
    fn a_date_that_is_not_a_real_date_is_refused() {
        let dir = repository(&[("new.toml", fragment_text("added", "Adds a thing."))]);
        for date in ["2026-02-30", "14-12-2026", ""] {
            let mut asked = request("0.13.2");
            asked.date = date.to_owned();
            assert_refused(&dir, &asked, "date");
        }
    }

    #[test]
    fn an_existing_version_file_is_refused() {
        let dir = repository(&[("new.toml", fragment_text("added", "Adds a thing."))]);
        assert_refused(&dir, &request("0.13.1"), "has already been released");
    }

    #[test]
    fn an_existing_file_with_that_name_is_refused_even_when_it_declares_another_version() {
        let dir = repository(&[("new.toml", fragment_text("added", "Adds a thing."))]);
        fs::write(
            dir.path().join("changelog/v0.13.2.toml"),
            RELEASED.replace("0.13.1", "0.1.0"),
        )
        .unwrap();
        assert_refused(
            &dir,
            &request("0.13.2"),
            "changelog/v0.13.2.toml already exists",
        );
    }

    #[test]
    fn a_release_with_no_fragments_is_refused() {
        let dir = repository(&[]);
        assert_refused(&dir, &request("0.13.2"), "no fragments");
    }

    #[test]
    fn a_version_not_greater_than_every_released_version_is_refused() {
        let dir = repository(&[("new.toml", fragment_text("added", "Adds a thing."))]);
        assert_refused(
            &dir,
            &request("0.13.0"),
            "is not greater than the released version 0.13.1",
        );
        assert_refused(&dir, &request("0.13.1-beta.1"), "is not greater");
    }

    #[test]
    fn a_fragment_with_a_validation_problem_is_refused_with_its_path() {
        let dir = repository(&[
            ("good.toml", fragment_text("added", "Adds a thing.")),
            ("bad.toml", fragment_text("fixed", "Has no full stop")),
        ]);
        assert_refused(
            &dir,
            &request("0.13.2"),
            "changelog.d/bad.toml: `summary` must end with a full stop",
        );
    }

    #[test]
    fn a_fragment_that_does_not_parse_is_refused() {
        let dir = repository(&[
            ("good.toml", fragment_text("added", "Adds a thing.")),
            ("broken.toml", "kind = [".to_owned()),
        ]);
        assert_refused(&dir, &request("0.13.2"), "changelog.d/broken.toml");
    }

    #[test]
    fn a_fragment_with_a_bad_file_name_is_refused() {
        let dir = repository(&[("Bad Name.toml", fragment_text("added", "Adds a thing."))]);
        assert_refused(&dir, &request("0.13.2"), "file name must match");
    }

    #[test]
    fn every_reason_is_reported_at_once() {
        let dir = repository(&[]);
        let mut asked = request("0.13.0");
        asked.date = "nope".to_owned();
        let message = refusal(dir.path(), &asked);
        for reason in ["date", "no fragments", "is not greater"] {
            assert!(message.contains(reason), "{message:?} lacks {reason:?}");
        }
    }

    #[test]
    fn the_plan_orders_entries_by_kind_then_file_name() {
        let fragments: Vec<Fragment> = [
            ("z.toml", "added"),
            ("b.toml", "fixed"),
            ("a.toml", "fixed"),
            ("m.toml", "changed"),
        ]
        .iter()
        .map(|(name, kind)| Fragment::parse(name, &fragment_text(kind, "Does it.")).unwrap())
        .collect();

        let plan = plan_release(&request("1.0.0"), &[], &fragments).unwrap();
        assert_eq!(
            plan.fragment_names,
            ["z.toml", "m.toml", "a.toml", "b.toml"]
        );
        assert_eq!(plan.file_name, "v1.0.0.toml");
        let kinds: Vec<Kind> = plan.released.entry.iter().map(|entry| entry.kind).collect();
        assert_eq!(
            kinds,
            [Kind::Added, Kind::Changed, Kind::Fixed, Kind::Fixed]
        );
    }

    #[test]
    fn the_first_release_needs_no_earlier_version() {
        let fragments = [Fragment::parse("a.toml", &fragment_text("added", "Adds.")).unwrap()];
        assert!(plan_release(&request("0.1.0"), &[], &fragments).is_ok());
    }

    #[test]
    fn an_entry_is_written_with_every_key_in_order() {
        let entry = entry_of(
            "details = \"More.\"\nmigration = \"Do this.\"\nplatforms = [\"linux\", \"macos\"]\n\
             prs = [625, 627]\nissues = [3]\nadvisories = [\"GHSA-8f32-mj37-fw6v\"]\n\
             no_advisory = \"None.\"\n",
        );
        assert_eq!(
            version_file_text(&version_with(vec![entry])),
            "version = \"1.2.3\"\n\
             date = \"2026-01-02\"\n\
             highlights = \"Highlights.\"\n\
             \n\
             [[entry]]\n\
             kind = \"fixed\"\n\
             area = \"terminal\"\n\
             summary = \"Something works.\"\n\
             details = \"More.\"\n\
             migration = \"Do this.\"\n\
             platforms = [\"linux\", \"macos\"]\n\
             prs = [625, 627]\n\
             issues = [3]\n\
             advisories = [\"GHSA-8f32-mj37-fw6v\"]\n\
             no_advisory = \"None.\"\n"
        );
    }

    fn unfixed(id: &str, reason: &str) -> UnfixedAdvisory {
        UnfixedAdvisory {
            id: id.to_owned(),
            reason: reason.to_owned(),
        }
    }

    #[test]
    fn unfixed_advisories_are_written_after_highlights_one_per_line() {
        let mut file = version_with(vec![entry_of("")]);
        file.unfixed_advisories = vec![
            unfixed("GHSA-8f32-mj37-fw6v", "Still open."),
            unfixed("GHSA-cfgh-jmpq-rvwx", "Also open."),
        ];
        let written = version_file_text(&file);
        assert!(
            written.contains(
                "highlights = \"Highlights.\"\n\
                 unfixed_advisories = [\n\
                 \x20 { id = \"GHSA-8f32-mj37-fw6v\", reason = \"Still open.\" },\n\
                 \x20 { id = \"GHSA-cfgh-jmpq-rvwx\", reason = \"Also open.\" },\n\
                 ]\n\
                 \n\
                 [[entry]]\n"
            ),
            "{written}"
        );
        assert_eq!(ReleasedVersion::parse(&written).unwrap(), file);
    }

    #[test]
    fn a_release_lists_no_unfixed_advisory() {
        let fragments = [Fragment::parse("a.toml", &fragment_text("added", "Adds.")).unwrap()];
        let plan = plan_release(&request("1.0.0"), &[], &fragments).unwrap();
        assert_eq!(plan.released.unfixed_advisories, []);
        assert!(!plan.text.contains("unfixed_advisories"), "{}", plan.text);
    }

    #[test]
    fn absent_and_empty_keys_are_left_out() {
        let text = version_file_text(&version_with(vec![entry_of("")]));
        for key in [
            "details",
            "migration",
            "platforms",
            "prs",
            "issues",
            "advisories",
            "no_advisory",
            "roadmap",
            "unfixed_advisories",
        ] {
            assert!(!text.contains(key), "{key} in {text}");
        }
    }

    #[test]
    fn multi_line_text_is_a_literal_string_when_it_can_be() {
        let entry =
            entry_of("details = \"\"\"\nOne.\n\nTwo with \\\\ and \\\"quotes\\\".\n\"\"\"\n");
        let text = version_file_text(&version_with(vec![entry]));
        assert!(
            text.contains("details = '''\nOne.\n\nTwo with \\ and \"quotes\".\n'''\n"),
            "{text}"
        );
    }

    #[test]
    fn multi_line_text_with_triple_quotes_is_a_basic_string() {
        let mut entry = entry_of("");
        entry.details = Some("It's '''odd''' \\ \"x\"\nsecond\tline\r\nthird".to_owned());
        let text = version_file_text(&version_with(vec![entry]));
        assert!(
            text.contains(
                "details = \"\"\"\nIt's '''odd''' \\\\ \\\"x\\\"\nsecond\\tline\\r\nthird\"\"\"\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn markdown_with_a_code_block_is_written_as_a_literal_string() {
        let mut file = version_with(vec![entry_of("")]);
        file.highlights = markdown_text();
        let written = version_file_text(&file);
        assert!(
            written.contains(&format!("highlights = \'\'\'\n{}\'\'\'\n", markdown_text())),
            "{written}"
        );
    }

    #[test]
    fn a_control_character_is_escaped() {
        assert_eq!(escape_basic("a\u{1}b\u{7f}c"), "a\\u0001b\\u007Fc");
        assert!(!can_be_literal("a\nb\u{1}"));
        assert!(!can_be_literal("a\r\nb"));
        assert!(can_be_literal("a\tb\nc"));
    }

    /// Markdown with lists, a quote and a code block full of quotes.
    fn markdown_text() -> String {
        [
            "Intro paragraph.",
            "",
            "- first item with `code`",
            "- second item",
            "  - nested item",
            "",
            "1. numbered",
            "2. list",
            "",
            "```toml",
            "[section]",
            "key = \"value with 'quotes'\"",
            "path = 'C:\\dir'",
            "```",
            "",
            "> a quote",
            "",
            "Closing paragraph.",
            "",
        ]
        .join("\n")
    }

    /// Text that is hard to write: every kind of quote, a backslash, a tab,
    /// non-ASCII, a `'''` run and Markdown with lists and a code block.
    fn hard_texts() -> Vec<String> {
        vec![
            "Plain.".to_owned(),
            "Quotes \" and ' and \"\"\" and '' here.".to_owned(),
            "A path C:\\Users\\fred\\ and a \\n that is not a newline.".to_owned(),
            "Tab\there, unicode é ✓ 日本語 🦀.".to_owned(),
            "Triple ''' quotes in one line.".to_owned(),
            "Line one\nhas a ''' run\nand \"\"\" too.\n".to_owned(),
            "Ends with a quote'".to_owned(),
            "Two lines\nending with quotes''".to_owned(),
            "Two lines\nending with one quote'".to_owned(),
            "\nStarts with a newline\n".to_owned(),
            "\n".to_owned(),
            "Control\u{1}char\nand carriage\rreturn.".to_owned(),
            markdown_text(),
        ]
    }

    #[test]
    fn text_round_trips_through_the_writer() {
        for text in hard_texts() {
            let mut entry = entry_of("");
            entry.details = Some(text.clone());
            entry.migration = Some(text.clone());
            let mut file = version_with(vec![entry]);
            file.highlights = text.clone();
            file.unfixed_advisories = vec![unfixed("GHSA-8f32-mj37-fw6v", &text)];
            let written = version_file_text(&file);
            let parsed = ReleasedVersion::parse(&written)
                .unwrap_or_else(|error| panic!("{error}\n--- for {text:?}\n{written}"));
            assert_eq!(parsed, file, "{text:?}\n{written}");
        }
    }

    #[test]
    fn every_field_round_trips_through_the_writer() {
        let mut first = entry_of("");
        first.kind = Kind::Security;
        first.area = Area::TabsAndPanes;
        first.summary = "Quotes \" and \\ and ''' and\ttabs and é.".to_owned();
        first.details = Some("One line.".to_owned());
        first.migration = Some(markdown_text());
        first.platforms = vec![Platform::Linux, Platform::Macos, Platform::Windows];
        first.prs = vec![1, 18_446_744_073_709_551_615];
        first.issues = vec![7];
        first.advisories = vec!["GHSA-8f32-mj37-fw6v".to_owned()];
        first.no_advisory = Some("Quotes \" and \\ and ''' in a reason.".to_owned());
        let mut file = version_with(vec![first, entry_of("")]);
        file.roadmap = vec!["v0.11.0".to_owned(), "v0.11.1".to_owned()];
        file.highlights = markdown_text();
        file.unfixed_advisories = vec![
            unfixed("GHSA-cfgh-jmpq-rvwx", "Quotes \" and \\ and ''' here."),
            unfixed("GHSA-2345-6789-cfgh", "Second."),
        ];

        let written = version_file_text(&file);
        assert_eq!(ReleasedVersion::parse(&written).unwrap(), file, "{written}");
    }

    #[test]
    fn a_released_file_with_hard_text_survives_a_release() {
        let hard = "Has \\\\ and \\\" and ''' in it.";
        let dir = repository(&[(
            "hard.toml",
            format!(
                "kind = \"fixed\"\narea = \"terminal\"\nsummary = \"Fixes it.\"\n\
                 details = \"\"\"\n{hard}\n\nSecond paragraph.\n\"\"\"\nprs = [625]\n"
            ),
        )]);
        release(dir.path(), &request("0.13.2")).unwrap();

        let written = fs::read_to_string(dir.path().join("changelog/v0.13.2.toml")).unwrap();
        let parsed = ReleasedVersion::parse(&written).unwrap();
        assert_eq!(
            parsed.entry[0].details.as_deref(),
            Some("Has \\ and \" and ''' in it.\n\nSecond paragraph.\n")
        );
        assert_eq!(parsed.entry[0].prs, [625]);
    }
}
