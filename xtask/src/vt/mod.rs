// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask vt`: tooling for the escape-sequence reference.
//!
//! The reference is data under `docs/vt/` at the repository root:
//!
//! * `sources.toml` -- the registry of documents an entry can cite;
//! * `sequences/<family>/<id>.toml` -- one entry per sequence;
//! * `concepts/<slug>.md` -- hand-written pages an entry can link to.
//!
//! The data model and the rules for a single source or entry live in
//! [`schema`]. This module holds the rules that span files (where a file lives,
//! ids that are unique, references that name a real source, concepts that have
//! a page) and the thin layer that reads the directories. Everything that
//! decides whether the data is valid is a pure function over a [`Tree`] of
//! names and text, so it is tested without a filesystem; only [`read_tree`]
//! touches the disk. A directory that does not exist is empty.

mod schema;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs, io,
    path::{Path, PathBuf},
};

use clap::Subcommand;
use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};

use schema::{entry_problems, source_problems, Entry, Family, Patterns, SourceRegistry};

/// The source registry, relative to the workspace root.
const SOURCES_FILE: &str = "docs/vt/sources.toml";

/// The directory of entries, relative to the workspace root.
const SEQUENCES_DIR: &str = "docs/vt/sequences";

/// The directory of concept pages, relative to the workspace root.
const CONCEPTS_DIR: &str = "docs/vt/concepts";

/// What `cargo xtask vt` can do.
#[derive(Clone, Debug, Subcommand)]
pub enum VtAction {
    /// Validate every file in `docs/vt/`
    ///
    /// Prints each problem as `<path>: <message>` and exits non-zero when
    /// there is one. A missing directory counts as empty.
    Check,
}

/// Run one `vt` action.
pub fn run(action: &VtAction) -> Result<()> {
    match action {
        VtAction::Check => check(),
    }
}

/// A problem found in one file.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Problem {
    /// The file, relative to the workspace root.
    path: String,
    /// What is wrong with it.
    message: String,
}

impl Problem {
    fn new(path: &str, message: impl Into<String>) -> Self {
        Self {
            path: path.to_owned(),
            message: message.into(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

/// A file read from one of the reference's directories.
#[derive(Clone, Debug, Eq, PartialEq)]
struct SourceFile {
    /// The path relative to the workspace root, with `/` separators.
    path: String,
    /// The contents.
    text: String,
}

/// An entry file, with the directory under `sequences/` it was found in.
#[derive(Clone, Debug, Eq, PartialEq)]
struct EntryFile {
    /// The name of the directory under `sequences/`.
    dir: String,
    /// The file name, without its directory.
    name: String,
    /// The file.
    file: SourceFile,
}

/// Everything under `docs/vt/`, as names and text.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Tree {
    /// `sources.toml`, when it exists.
    sources: Option<SourceFile>,
    /// Every regular file one level below `sequences/<directory>/`.
    entries: Vec<EntryFile>,
    /// The slugs of the pages in `concepts/`.
    concepts: BTreeSet<String>,
    /// Problems found while reading: entries that are not regular files and
    /// files that are not UTF-8.
    unreadable: Vec<Problem>,
}

/// The workspace root, found from this crate's manifest directory.
fn workspace_root() -> Result<&'static Path> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| eyre!("could not determine workspace root"))
}

/// `cargo xtask vt check`.
pub fn check() -> Result<()> {
    let problems = check_root(workspace_root()?)?;
    if problems.is_empty() {
        tracing::info!("vt: no problems found");
        return Ok(());
    }
    for problem in &problems {
        println!("{problem}");
    }
    bail!("vt: {} problem(s) found", problems.len())
}

/// Read `docs/vt/` under `root` and validate everything in it.
///
/// An `Err` means the directories could not be read; a problem with the data
/// is a [`Problem`] in the returned list.
fn check_root(root: &Path) -> Result<Vec<Problem>> {
    let patterns = Patterns::new().wrap_err("a vt pattern does not compile")?;
    let tree = read_tree(root)?;
    Ok(check_tree(&tree, &patterns))
}

/// The paths in the directory `directory`, sorted. A directory that does not
/// exist is empty.
fn list_directory(directory: &Path) -> Result<Vec<PathBuf>> {
    let listing = match fs::read_dir(directory) {
        Ok(listing) => listing,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error).wrap_err_with(|| format!("failed to read {}", directory.display()));
        }
    };
    let mut paths = Vec::new();
    for item in listing {
        paths.push(
            item.wrap_err_with(|| format!("failed to list {}", directory.display()))?
                .path(),
        );
    }
    paths.sort();
    Ok(paths)
}

/// The UTF-8 name of the last component of `path`, or a [`Problem`] naming
/// it under `parent` when it is not valid UTF-8.
fn file_name(path: &Path, parent: &str) -> std::result::Result<String, Problem> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(ToOwned::to_owned)
        .ok_or_else(|| {
            Problem::new(
                &format!(
                    "{parent}/{}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ),
                "file name is not valid UTF-8",
            )
        })
}

/// The text of the file at `path`, shown as `relative`, or a [`Problem`] when
/// it is not UTF-8.
fn read_text(path: &Path, relative: &str) -> Result<std::result::Result<String, Problem>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Ok(text)),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            Ok(Err(Problem::new(relative, "is not valid UTF-8")))
        }
        Err(error) => Err(error).wrap_err_with(|| format!("failed to read {}", path.display())),
    }
}

/// Read the three parts of `docs/vt/` under `root`.
fn read_tree(root: &Path) -> Result<Tree> {
    let mut tree = Tree::default();

    let sources_path = root.join(SOURCES_FILE);
    if sources_path.is_file() {
        match read_text(&sources_path, SOURCES_FILE)? {
            Ok(text) => {
                tree.sources = Some(SourceFile {
                    path: SOURCES_FILE.to_owned(),
                    text,
                });
            }
            Err(problem) => tree.unreadable.push(problem),
        }
    } else if sources_path.exists() {
        tree.unreadable
            .push(Problem::new(SOURCES_FILE, "is not a regular file"));
    }

    for path in list_directory(&root.join(SEQUENCES_DIR))? {
        let dir = match file_name(&path, SEQUENCES_DIR) {
            Ok(name) => name,
            Err(problem) => {
                tree.unreadable.push(problem);
                continue;
            }
        };
        let relative_dir = format!("{SEQUENCES_DIR}/{dir}");
        if !path.is_dir() {
            tree.unreadable.push(Problem::new(
                &relative_dir,
                "is not a directory; entries live in sequences/<family>/",
            ));
            continue;
        }
        for entry_path in list_directory(&path)? {
            let name = match file_name(&entry_path, &relative_dir) {
                Ok(name) => name,
                Err(problem) => {
                    tree.unreadable.push(problem);
                    continue;
                }
            };
            let relative = format!("{relative_dir}/{name}");
            if !entry_path.is_file() {
                tree.unreadable
                    .push(Problem::new(&relative, "is not a regular file"));
                continue;
            }
            match read_text(&entry_path, &relative)? {
                Ok(text) => tree.entries.push(EntryFile {
                    dir: dir.clone(),
                    name,
                    file: SourceFile {
                        path: relative,
                        text,
                    },
                }),
                Err(problem) => tree.unreadable.push(problem),
            }
        }
    }

    for path in list_directory(&root.join(CONCEPTS_DIR))? {
        if !path.is_file() {
            continue;
        }
        match file_name(&path, CONCEPTS_DIR) {
            Ok(name) => {
                if let Some(slug) = name.strip_suffix(".md") {
                    tree.concepts.insert(slug.to_owned());
                }
            }
            Err(problem) => tree.unreadable.push(problem),
        }
    }
    Ok(tree)
}

/// Every problem with the data in `tree`.
fn check_tree(tree: &Tree, patterns: &Patterns) -> Vec<Problem> {
    let mut problems = tree.unreadable.clone();
    let known_sources = tree.sources.as_ref().map_or_else(BTreeSet::new, |file| {
        check_sources_file(file, patterns, &mut problems)
    });
    let mut seen_ids: BTreeMap<&str, &str> = BTreeMap::new();
    for entry_file in &tree.entries {
        problems.extend(check_entry_file(
            entry_file,
            patterns,
            &known_sources,
            &tree.concepts,
        ));
        if let Some(id) = entry_file.name.strip_suffix(".toml") {
            if let Some(first) = seen_ids.insert(id, &entry_file.file.path) {
                problems.push(Problem::new(
                    &entry_file.file.path,
                    format!("id {id:?} is already used by {first}"),
                ));
            }
        }
    }
    problems
}

/// Validate `sources.toml`, adding what is wrong with it to `problems`, and
/// return the ids of the sources that are usable.
fn check_sources_file(
    file: &SourceFile,
    patterns: &Patterns,
    problems: &mut Vec<Problem>,
) -> BTreeSet<String> {
    let registry = match SourceRegistry::parse(&file.text) {
        Ok(registry) => registry,
        Err(error) => {
            problems.push(Problem::new(&file.path, error.to_string()));
            return BTreeSet::new();
        }
    };
    let mut ids = BTreeSet::new();
    for source in &registry.source {
        problems.extend(
            source_problems(source, patterns)
                .into_iter()
                .map(|message| Problem::new(&file.path, message)),
        );
        if !ids.insert(source.id.clone()) {
            problems.push(Problem::new(
                &file.path,
                format!("source id {:?} is declared more than once", source.id),
            ));
        }
    }
    ids
}

/// Validate one entry file: its name and place, then its contents.
fn check_entry_file(
    entry_file: &EntryFile,
    patterns: &Patterns,
    known_sources: &BTreeSet<String>,
    concepts: &BTreeSet<String>,
) -> Vec<Problem> {
    let path = entry_file.file.path.as_str();
    let mut messages = Vec::new();
    let Some(id) = entry_file.name.strip_suffix(".toml") else {
        return vec![Problem::new(
            path,
            "is not an entry file; entry files end in .toml",
        )];
    };
    let directory_family = Family::from_slug(&entry_file.dir);
    if directory_family.is_none() {
        messages.push(format!(
            "directory {:?} is not a family; use one of {}",
            entry_file.dir,
            Family::ALL.map(Family::slug).join(", ")
        ));
    }

    let entry = match Entry::parse(&entry_file.file.text) {
        Ok(entry) => Some(entry),
        Err(error) => {
            messages.push(error.to_string());
            None
        }
    };
    if let Some(entry) = &entry {
        if directory_family.is_some_and(|family| family != entry.family) {
            messages.push(format!(
                "is in sequences/{}/ but its `family` is {:?}; move it to sequences/{}/",
                entry_file.dir,
                entry.family.slug(),
                entry.family.slug()
            ));
        }
    }

    messages.extend(id_problems(
        id,
        entry
            .as_ref()
            .map(|entry| entry.family)
            .or(directory_family),
        patterns,
    ));
    if let Some(entry) = &entry {
        messages.extend(entry_problems(entry, patterns));
        messages.extend(cross_reference_problems(entry, known_sources, concepts));
    }
    messages
        .into_iter()
        .map(|message| Problem::new(path, message))
        .collect()
}

/// The rules for an id (a file stem): a slug that starts with its family.
fn id_problems(id: &str, family: Option<Family>, patterns: &Patterns) -> Vec<String> {
    let mut problems = Vec::new();
    if !patterns.is_slug(id) {
        problems.push(format!("id {id:?} must match {}", schema::SLUG_PATTERN));
    }
    if let Some(family) = family {
        let prefix = format!("{}-", family.slug());
        if !id.starts_with(&prefix) {
            problems.push(format!("id {id:?} must start with {prefix:?}"));
        }
    }
    problems
}

/// The rules that need to know the other files: every reference names a
/// registered source, and every concept has a page.
fn cross_reference_problems(
    entry: &Entry,
    known_sources: &BTreeSet<String>,
    concepts: &BTreeSet<String>,
) -> Vec<String> {
    let mut problems = Vec::new();
    for (index, reference) in entry.reference.iter().enumerate() {
        if !known_sources.contains(&reference.source) {
            problems.push(format!(
                "reference {} names source {:?}, which is not in sources.toml",
                index + 1,
                reference.source
            ));
        }
    }
    for concept in &entry.concepts {
        if !concepts.contains(concept) {
            problems.push(format!(
                "concept {concept:?} has no page; expected {CONCEPTS_DIR}/{concept}.md"
            ));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patterns() -> Patterns {
        Patterns::new().unwrap()
    }

    fn assert_empty<T: std::fmt::Debug>(items: &[T]) {
        assert!(items.is_empty(), "expected nothing, found {items:?}");
    }

    const SOURCES: &str = "[[source]]\nid = \"ecma-48\"\ntitle = \"ECMA-48\"\n\
        kind = \"specification\"\nurl = \"https://example.org/ecma-48\"\n";

    const ENTRY: &str = "family = \"csi\"\nname = \"Cursor Position\"\n\
        syntax = \"CSI Pl ; Pc H\"\nstatus = \"done\"\n\
        summary = \"Moves the cursor.\"\n\
        [[reference]]\nsource = \"ecma-48\"\nsection = \"8.3.21\"\n";

    fn entry_file(dir: &str, name: &str, text: &str) -> EntryFile {
        EntryFile {
            dir: dir.to_owned(),
            name: name.to_owned(),
            file: SourceFile {
                path: format!("{SEQUENCES_DIR}/{dir}/{name}"),
                text: text.to_owned(),
            },
        }
    }

    fn tree(entries: Vec<EntryFile>) -> Tree {
        Tree {
            sources: Some(SourceFile {
                path: SOURCES_FILE.to_owned(),
                text: SOURCES.to_owned(),
            }),
            entries,
            concepts: BTreeSet::from(["c0-in-sequences".to_owned()]),
            unreadable: Vec::new(),
        }
    }

    fn messages(tree: &Tree) -> Vec<String> {
        check_tree(tree, &patterns())
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    fn assert_one_problem(found: &[String], needle: &str) {
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains(needle), "{found:?}");
    }

    #[test]
    fn a_valid_tree_has_no_problems() {
        let tree = tree(vec![entry_file("csi", "csi-cup.toml", ENTRY)]);
        assert_eq!(messages(&tree), Vec::<String>::new());
    }

    #[test]
    fn an_empty_tree_has_no_problems() {
        assert_empty(&check_tree(&Tree::default(), &patterns()));
    }

    #[test]
    fn a_problem_is_printed_as_path_then_message() {
        let found = messages(&tree(vec![entry_file(
            "csi",
            "csi-cup.toml",
            &ENTRY.replace("done", "stub"),
        )]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].starts_with("docs/vt/sequences/csi/csi-cup.toml: "),
            "{found:?}"
        );
    }

    #[test]
    fn source_ids_are_unique_slugs_with_a_title_and_an_https_url() {
        let case = |text: String| {
            let mut tree = tree(Vec::new());
            tree.sources.as_mut().unwrap().text = text;
            messages(&tree)
        };
        assert_empty(&case(SOURCES.to_owned()));

        let duplicate = format!(
            "{SOURCES}[[source]]\nid = \"ecma-48\"\ntitle = \"Again\"\nkind = \"freminal\"\n\
             url = \"https://example.org/\"\n"
        );
        assert_one_problem(&case(duplicate), "more than once");
        assert_one_problem(
            &case(SOURCES.replace("\"ecma-48\"", "\"ECMA_48\"")),
            "source id",
        );
        assert_one_problem(&case(SOURCES.replace("\"ECMA-48\"", "\"\"")), "empty title");
        assert_one_problem(&case(SOURCES.replace("https://", "http://")), "https://");
        assert_one_problem(&case(format!("{SOURCES}extra = 1\n")), "extra");
    }

    #[test]
    fn a_missing_sources_file_is_an_empty_registry() {
        let mut tree = tree(Vec::new());
        tree.sources = None;
        assert_empty(&messages(&tree));
    }

    #[test]
    fn an_entry_lives_in_the_directory_of_its_family() {
        let found = messages(&tree(vec![entry_file("sgr", "csi-cup.toml", ENTRY)]));
        assert!(
            found
                .iter()
                .any(|p| p.contains("move it to sequences/csi/")),
            "{found:?}"
        );
        let found = messages(&tree(vec![entry_file("misc", "csi-cup.toml", ENTRY)]));
        assert!(
            found.iter().any(|p| p.contains("is not a family")),
            "{found:?}"
        );
    }

    #[test]
    fn an_entry_file_is_a_toml_file() {
        let found = messages(&tree(vec![entry_file("csi", "README.md", "text")]));
        assert_one_problem(&found, "end in .toml");
    }

    #[test]
    fn an_entry_that_does_not_parse_is_a_problem() {
        let found = messages(&tree(vec![entry_file(
            "csi",
            "csi-cup.toml",
            &format!("{ENTRY}surprise = 1\n"),
        )]));
        assert_one_problem(&found, "surprise");
    }

    #[test]
    fn an_id_is_a_slug_that_starts_with_its_family() {
        for name in ["csi-Cup.toml", "-csi.toml", "csi_cup.toml", "csi cup.toml"] {
            let found = messages(&tree(vec![entry_file("csi", name, ENTRY)]));
            assert!(
                found.iter().any(|p| p.contains("must match")),
                "{name}: {found:?}"
            );
        }
        let found = messages(&tree(vec![entry_file("csi", "cup.toml", ENTRY)]));
        assert_one_problem(&found, "must start with \"csi-\"");
        let mode = ENTRY.replace("\"csi\"", "\"dec-mode\"");
        let mode = mode.replacen("\n[[", "\nnumber = 1049\n[[", 1);
        let found = messages(&tree(vec![entry_file(
            "dec-mode",
            "dec-mode-1049.toml",
            &mode,
        )]));
        assert_eq!(found, Vec::<String>::new());
    }

    #[test]
    fn an_id_is_unique_across_directories() {
        let found = messages(&tree(vec![
            entry_file("csi", "csi-cup.toml", ENTRY),
            entry_file("misc", "csi-cup.toml", ENTRY),
        ]));
        assert!(
            found.iter().any(|p| p.contains("already used by")),
            "{found:?}"
        );
        let distinct = messages(&tree(vec![
            entry_file("csi", "csi-cup.toml", ENTRY),
            entry_file("csi", "csi-cuu.toml", ENTRY),
        ]));
        assert_eq!(distinct, Vec::<String>::new());
    }

    #[test]
    fn a_reference_names_a_known_source() {
        let found = messages(&tree(vec![entry_file(
            "csi",
            "csi-cup.toml",
            &ENTRY.replace("\"ecma-48\"", "\"vt520\""),
        )]));
        assert_one_problem(&found, "not in sources.toml");
        let mut without = tree(vec![entry_file("csi", "csi-cup.toml", ENTRY)]);
        without.sources = None;
        assert_one_problem(&messages(&without), "not in sources.toml");
    }

    #[test]
    fn every_concept_has_a_page() {
        let with_concept = |slug: &str| {
            entry_file(
                "csi",
                "csi-cup.toml",
                &ENTRY.replacen("[[", &format!("concepts = [\"{slug}\"]\n[["), 1),
            )
        };
        assert_empty(&messages(&tree(vec![with_concept("c0-in-sequences")])));
        let found = messages(&tree(vec![with_concept("missing-page")]));
        assert_one_problem(&found, "docs/vt/concepts/missing-page.md");
    }

    #[test]
    fn an_entry_is_checked_by_the_single_entry_rules() {
        let found = messages(&tree(vec![entry_file(
            "csi",
            "csi-cup.toml",
            &ENTRY.replace("Moves the cursor.", "Moves the cursor"),
        )]));
        assert_one_problem(&found, "full stop");
    }

    #[test]
    fn read_problems_are_reported() {
        let mut tree = tree(Vec::new());
        tree.unreadable
            .push(Problem::new("docs/vt/sequences/x", "is not a directory"));
        assert_one_problem(&messages(&tree), "is not a directory");
    }

    fn write(root: &Path, relative: &str, text: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn a_missing_reference_directory_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_tree(dir.path()).unwrap(), Tree::default());
        assert_empty(&check_root(dir.path()).unwrap());
    }

    #[test]
    fn a_valid_tree_on_disk_has_no_problems() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), SOURCES_FILE, SOURCES);
        write(dir.path(), "docs/vt/sequences/csi/csi-cup.toml", ENTRY);
        write(
            dir.path(),
            "docs/vt/concepts/c0-in-sequences.md",
            "# Page\n",
        );
        let tree = read_tree(dir.path()).unwrap();
        assert_eq!(tree.entries.len(), 1);
        assert_eq!(tree.entries[0].dir, "csi");
        assert_eq!(
            tree.entries[0].file.path,
            "docs/vt/sequences/csi/csi-cup.toml"
        );
        assert!(tree.concepts.contains("c0-in-sequences"));
        assert_empty(&check_root(dir.path()).unwrap());
    }

    #[test]
    fn anything_else_in_the_entry_trees_is_a_problem() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), SOURCES_FILE, SOURCES);
        write(dir.path(), "docs/vt/sequences/README.md", "stray");
        write(dir.path(), "docs/vt/sequences/csi/nested/csi-x.toml", ENTRY);
        write(dir.path(), "docs/vt/sequences/csi/notes.txt", "stray");
        let found: Vec<String> = check_root(dir.path())
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(
            found
                .iter()
                .any(|p| p.starts_with("docs/vt/sequences/README.md: is not a directory")),
            "{found:?}"
        );
        assert!(
            found
                .iter()
                .any(|p| p.starts_with("docs/vt/sequences/csi/nested: is not a regular file")),
            "{found:?}"
        );
        assert!(
            found
                .iter()
                .any(|p| p.starts_with("docs/vt/sequences/csi/notes.txt: ")),
            "{found:?}"
        );
    }

    #[test]
    fn a_file_that_is_not_utf8_is_a_problem() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("docs/vt/sequences/csi/csi-x.toml");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, [0xff, 0xfe]).unwrap();
        let found = check_root(dir.path()).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("UTF-8"), "{found:?}");
    }

    #[test]
    fn the_repository_reference_loads() {
        let root = workspace_root().unwrap();
        let tree = read_tree(root).unwrap();
        // Whatever is there parses and is checked without panicking; whether it
        // is free of problems is what `vt check` reports.
        let _ = check_tree(&tree, &patterns());
        let _ = check_root(root).unwrap();
    }
}
