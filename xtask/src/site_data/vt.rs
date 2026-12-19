// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `vt/sequences.json`, `vt/sources.json` and `vt/concepts/*.md`: the
//! escape-sequence reference.
//!
//! Read from `docs/vt/`, the data `cargo xtask vt` maintains. The export runs
//! the same validation as `cargo xtask vt check` (including the check that the
//! generated documents are up to date) and refuses to build from data that
//! fails it, so the site never publishes an entry the repository itself
//! rejects.
//!
//! Each entry is copied field by field into the output types. An entry's
//! `internal_notes` has no field there, so it cannot reach the bundle.

use std::path::Path;

use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};

use super::output;
use crate::vt::{
    check_and_read,
    schema::{Entry, Family, Importance, Reference, Source, SourceKind, SourceRegistry, Status},
    Tree,
};

/// The reference as the files of the bundle.
pub(super) struct VtFiles {
    /// `vt/sequences.json`: every entry, sorted by id.
    pub sequences: Vec<output::VtSequence>,
    /// `vt/sources.json`: the cited sources, in the order of `sources.toml`.
    pub sources: Vec<output::VtSource>,
    /// `vt/concepts/<slug>.md`: each concept page, byte for byte, by slug.
    pub concepts: Vec<(String, Vec<u8>)>,
}

/// Validate `docs/vt/` under `root` as `cargo xtask vt check` does, then read
/// it into the bundle's files.
///
/// # Errors
///
/// Fails, naming every problem, when the data does not pass `vt check`.
pub(super) fn vt(root: &Path) -> Result<VtFiles> {
    let (tree, problems) = check_and_read(root).wrap_err("failed to check docs/vt/")?;
    if !problems.is_empty() {
        bail!(
            "docs/vt/ does not pass `cargo xtask vt check`; fix it before building site-data:\n{}",
            problems
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    Ok(VtFiles {
        sequences: sequences(&tree)?,
        sources: sources(&tree)?,
        concepts: tree
            .concepts
            .into_iter()
            .map(|(slug, file)| (slug, file.text.into_bytes()))
            .collect(),
    })
}

/// Every entry of `tree`, sorted by id (the entry file's name without `.toml`).
fn sequences(tree: &Tree) -> Result<Vec<output::VtSequence>> {
    let mut sequences = Vec::new();
    for entry_file in &tree.entries {
        let id = entry_file
            .name
            .strip_suffix(".toml")
            .ok_or_else(|| eyre!("{} is not an entry file", entry_file.file.path))?;
        let entry = Entry::parse(&entry_file.file.text)
            .wrap_err_with(|| format!("{} does not parse", entry_file.file.path))?;
        sequences.push(sequence(id, &entry));
    }
    sequences.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(sequences)
}

/// One entry as its published shape.
fn sequence(id: &str, entry: &Entry) -> output::VtSequence {
    output::VtSequence {
        id: id.to_owned(),
        family: Family::slug(entry.family).to_owned(),
        mnemonic: entry.mnemonic.clone(),
        name: entry.name.clone(),
        syntax: entry.syntax.clone(),
        status: status(entry.status).to_owned(),
        summary: entry.summary.clone(),
        description: entry.description.clone(),
        example: entry.example.clone(),
        concepts: entry.concepts.clone(),
        references: entry.reference.iter().map(reference).collect(),
        gap: entry.gap.as_ref().map(|gap| output::VtGap {
            importance: importance(gap.importance).to_owned(),
            planned: gap.planned.clone(),
        }),
        number: entry.number,
        codes: entry.codes.clone(),
    }
}

/// One reference as its published shape.
fn reference(reference: &Reference) -> output::VtReference {
    output::VtReference {
        source: reference.source.clone(),
        page: reference.page.clone(),
        section: reference.section.clone(),
        anchor: reference.anchor.clone(),
    }
}

/// The sources in `tree`, in the order of `sources.toml`.
fn sources(tree: &Tree) -> Result<Vec<output::VtSource>> {
    let Some(file) = &tree.sources else {
        return Ok(Vec::new());
    };
    let registry = SourceRegistry::parse(&file.text)
        .wrap_err_with(|| format!("{} does not parse", file.path))?;
    Ok(registry.source.iter().map(source).collect())
}

/// One source as its published shape.
fn source(source: &Source) -> output::VtSource {
    output::VtSource {
        id: source.id.clone(),
        title: source.title.clone(),
        kind: source_kind(source.kind).to_owned(),
        url: source.url.clone(),
    }
}

/// The name a status has in a data file.
const fn status(status: Status) -> &'static str {
    match status {
        Status::Done => "done",
        Status::Partial => "partial",
        Status::Stub => "stub",
        Status::Missing => "missing",
    }
}

/// The name an importance has in a data file.
const fn importance(importance: Importance) -> &'static str {
    match importance {
        Importance::Low => "low",
        Importance::Medium => "medium",
        Importance::NotPlanned => "not-planned",
    }
}

/// The name a source kind has in a data file.
const fn source_kind(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Specification => "specification",
        SourceKind::DeFacto => "de-facto",
        SourceKind::Freminal => "freminal",
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use super::super::{build_bundle, Channel, Options};
    use super::*;

    /// The marker the marker test plants in an entry's `internal_notes`.
    const MARKER: &str = "INTERNAL-MARKER-7f3a";

    /// The small valid tree the `vt` command's own tests use: entries in
    /// several families, one concept page, and the documents they render to.
    fn fixture_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/vt/fixtures/repo")
    }

    fn real_root() -> &'static Path {
        super::super::workspace_root().unwrap()
    }

    /// Copy the directory `from` to `to`.
    fn copy_directory(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for item in fs::read_dir(from).unwrap() {
            let path = item.unwrap().path();
            let destination = to.join(path.file_name().unwrap());
            if path.is_dir() {
                copy_directory(&path, &destination);
            } else {
                fs::copy(&path, &destination).unwrap();
            }
        }
    }

    /// A copy of the fixture tree that can be changed.
    fn fixture_copy() -> tempfile::TempDir {
        let copy = freminal_common::test_temp::tempdir().unwrap();
        copy_directory(&fixture_root().join("docs"), &copy.path().join("docs"));
        copy_directory(
            &fixture_root().join("Documents"),
            &copy.path().join("Documents"),
        );
        copy
    }

    /// The number of entry files under `docs/vt/sequences/` of `root`.
    fn entry_files_on_disk(root: &Path) -> usize {
        let mut count = 0;
        for family in fs::read_dir(root.join("docs/vt/sequences")).unwrap() {
            for file in fs::read_dir(family.unwrap().path()).unwrap() {
                if file
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|e| e == "toml")
                {
                    count += 1;
                }
            }
        }
        count
    }

    #[test]
    fn every_real_entry_is_exported_with_unique_sorted_ids() {
        let files = vt(real_root()).unwrap();

        assert_eq!(files.sequences.len(), entry_files_on_disk(real_root()));
        assert!(files.sequences.len() >= 284, "{}", files.sequences.len());
        let ids: Vec<&str> = files.sequences.iter().map(|s| s.id.as_str()).collect();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(ids, sorted, "ids are unique and sorted");
        assert!(ids.contains(&"csi-cup"));
    }

    #[test]
    fn concept_pages_are_copied_byte_for_byte() {
        let files = vt(real_root()).unwrap();

        let mut on_disk: Vec<(String, Vec<u8>)> = Vec::new();
        for item in fs::read_dir(real_root().join("docs/vt/concepts")).unwrap() {
            let path = item.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if let Some(slug) = name.strip_suffix(".md") {
                on_disk.push((slug.to_owned(), fs::read(&path).unwrap()));
            }
        }
        on_disk.sort();
        assert_ne!(on_disk.len(), 0);
        assert_eq!(files.concepts, on_disk);
    }

    #[test]
    fn sources_follow_the_order_of_sources_toml() {
        let files = vt(real_root()).unwrap();

        let text = fs::read_to_string(real_root().join("docs/vt/sources.toml")).unwrap();
        let in_file: Vec<String> = SourceRegistry::parse(&text)
            .unwrap()
            .source
            .into_iter()
            .map(|source| source.id)
            .collect();
        let exported: Vec<&str> = files.sources.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(exported, in_file);
        assert!(files.sources.iter().all(|s| s.url.starts_with("https://")));
    }

    #[test]
    fn an_entry_is_mapped_field_by_field() {
        let files = vt(&fixture_root()).unwrap();

        let cup = files.sequences.iter().find(|s| s.id == "csi-cup").unwrap();
        assert_eq!(cup.family, "csi");
        assert_eq!(cup.mnemonic.as_deref(), Some("CUP"));
        assert_eq!(cup.status, "done");
        assert_eq!(cup.gap.as_ref().map(|g| g.importance.as_str()), None);
        assert_ne!(cup.references.len(), 0);
        let gapped = files
            .sequences
            .iter()
            .find(|s| s.gap.is_some())
            .expect("the fixture has an entry with a gap");
        assert_ne!(gapped.status, "done");
        let mode = files
            .sequences
            .iter()
            .find(|s| s.id == "dec-mode-1049")
            .unwrap();
        assert_eq!(mode.number, Some(1049));
        let sgr = files.sequences.iter().find(|s| s.codes.is_some()).unwrap();
        assert_eq!(sgr.family, "sgr");
    }

    #[test]
    fn internal_notes_never_reach_the_bundle() {
        let copy = fixture_copy();
        let entry_path = copy.path().join("docs/vt/sequences/csi/csi-cup.toml");
        let text = fs::read_to_string(&entry_path).unwrap();
        // Top-level keys come before the first table.
        let first_table = text.find("\n[").unwrap();
        let with_notes = format!(
            "{}\ninternal_notes = \"{MARKER} only for maintainers\"{}",
            &text[..first_table],
            &text[first_table..]
        );
        fs::write(&entry_path, with_notes).unwrap();
        // The marker really is in the entry the export reads.
        assert!(fs::read_to_string(&entry_path).unwrap().contains(MARKER));
        fs::write(
            copy.path().join("Cargo.toml"),
            "[workspace.package]\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        // `changelog check` wants `CHANGELOG.md` to match the (empty) data.
        fs::write(
            copy.path().join("CHANGELOG.md"),
            crate::changelog::render_repository(copy.path()).unwrap(),
        )
        .unwrap();
        let options = Options {
            channel: Channel::Nightly,
            tag: None,
            commit: "c".to_owned(),
            commit_date: "d".to_owned(),
            assets: None,
        };

        let bundle = build_bundle(copy.path(), &options).unwrap();

        let sequences = String::from_utf8(bundle["vt/sequences.json"].clone()).unwrap();
        assert!(sequences.contains("\"csi-cup\""), "the entry is exported");
        for (path, bytes) in &bundle {
            let text = String::from_utf8_lossy(bytes);
            assert!(!text.contains(MARKER), "{path} contains internal_notes");
            assert!(
                !text.contains("internal_notes"),
                "{path} names internal_notes"
            );
        }
    }

    #[test]
    fn data_that_fails_vt_check_fails_the_export() {
        let copy = fixture_copy();
        let entry_path = copy.path().join("docs/vt/sequences/csi/csi-cup.toml");
        let text = fs::read_to_string(&entry_path).unwrap();
        fs::write(
            &entry_path,
            text.replace("status = \"done\"", "status = \"nonsense\""),
        )
        .unwrap();

        let error = vt(copy.path()).err().expect("the export must fail");

        let message = format!("{error:#}");
        assert!(message.contains("csi-cup.toml"), "{message}");
        assert!(message.contains("vt check"), "{message}");
    }

    #[test]
    fn a_source_title_that_names_a_task_fails_vt_check_and_the_export() {
        let copy = fixture_copy();
        let sources_path = copy.path().join("docs/vt/sources.toml");
        let text = fs::read_to_string(&sources_path).unwrap();
        fs::write(
            &sources_path,
            text.replace(
                "XTerm Control Sequences",
                "XTerm Control Sequences (Task 123)",
            ),
        )
        .unwrap();

        let checked = crate::vt::check_root(copy.path()).unwrap();
        let error = vt(copy.path()).err().expect("the export must fail");

        assert!(
            checked
                .iter()
                .any(|problem| problem.to_string().contains("source xterm-ctlseqs title")),
            "{checked:?}"
        );
        let message = format!("{error:#}");
        assert!(message.contains("source xterm-ctlseqs title"), "{message}");
    }

    #[test]
    fn stale_generated_documents_fail_the_export() {
        let copy = fixture_copy();
        fs::write(
            copy.path().join("Documents/ESCAPE_SEQUENCE_GAPS.md"),
            "not generated\n",
        )
        .unwrap();

        let error = vt(copy.path()).err().expect("the export must fail");

        assert!(
            format!("{error:#}").contains("ESCAPE_SEQUENCE_GAPS.md"),
            "{error:#}"
        );
    }
}
