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
//!
//! [`render`] turns the data into `ESCAPE_SEQUENCE_COVERAGE.md` and
//! `ESCAPE_SEQUENCE_GAPS.md`. Once there is any entry, `vt check` also
//! requires those files to exist, to be generated ones, and to equal a fresh
//! render, so a change to the data that was not rendered is caught.

mod render;
pub mod schema;

use std::{
    collections::BTreeMap,
    fmt, fs, io,
    path::{Path, PathBuf},
};

use clap::Subcommand;
use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};

use render::{render_coverage, render_gaps, Concept, Record, GENERATED_MARKER};
use schema::{
    codes_range, entry_problems, identity_problems, source_problems, Entry, Family, Patterns,
    SourceRegistry,
};

/// The source registry, relative to the workspace root.
const SOURCES_FILE: &str = "docs/vt/sources.toml";

/// The directory of entries, relative to the workspace root.
const SEQUENCES_DIR: &str = "docs/vt/sequences";

/// The directory of concept pages, relative to the workspace root.
const CONCEPTS_DIR: &str = "docs/vt/concepts";

/// Where the generated documents are written when `--out` is not given,
/// relative to the workspace root.
const DOCUMENTS_DIR: &str = "Documents";

/// The generated coverage document's file name.
const COVERAGE_FILE: &str = "ESCAPE_SEQUENCE_COVERAGE.md";

/// The generated gaps document's file name.
const GAPS_FILE: &str = "ESCAPE_SEQUENCE_GAPS.md";

/// What `cargo xtask vt` can do.
#[derive(Clone, Debug, Subcommand)]
pub enum VtAction {
    /// Validate every file in `docs/vt/`
    ///
    /// Prints each problem as `<path>: <message>` and exits non-zero when
    /// there is one. A missing directory counts as empty. When the data is
    /// valid and has at least one entry, also fails if a generated document
    /// in `Documents/` is missing, is not a generated one, or is out of date
    /// with the data.
    Check,

    /// Write `ESCAPE_SEQUENCE_COVERAGE.md` and `ESCAPE_SEQUENCE_GAPS.md`
    ///
    /// Refuses, and writes nothing, when `vt check` finds a problem.
    Render {
        /// The directory to write to; relative to the workspace root
        #[arg(long, default_value = DOCUMENTS_DIR)]
        out: PathBuf,
    },
}

/// Run one `vt` action.
pub fn run(action: &VtAction) -> Result<()> {
    match action {
        VtAction::Check => check(),
        VtAction::Render { out } => render_command(out),
    }
}

/// A problem found in one file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Problem {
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
pub struct SourceFile {
    /// The path relative to the workspace root, with `/` separators.
    pub path: String,
    /// The contents.
    pub text: String,
}

/// An entry file, with the directory under `sequences/` it was found in.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EntryFile {
    /// The name of the directory under `sequences/`.
    pub dir: String,
    /// The file name, without its directory.
    pub name: String,
    /// The file.
    pub file: SourceFile,
}

/// Everything under `docs/vt/`, as names and text.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Tree {
    /// `sources.toml`, when it exists.
    pub sources: Option<SourceFile>,
    /// Every regular file one level below `sequences/<directory>/`.
    pub entries: Vec<EntryFile>,
    /// The pages in `concepts/`, by slug.
    pub concepts: BTreeMap<String, SourceFile>,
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

/// `cargo xtask vt render`.
fn render_command(out: &Path) -> Result<()> {
    let root = workspace_root()?;
    let directory = root.join(out);
    render_root(root, &directory)?;
    tracing::info!(
        "vt: wrote {COVERAGE_FILE} and {GAPS_FILE} to {}",
        directory.display()
    );
    Ok(())
}

/// Read `docs/vt/` under `root`, check it, and write the two generated
/// documents into `directory`.
///
/// Nothing is written when the data has a problem; the problems are printed
/// and the result is an error.
fn render_root(root: &Path, directory: &Path) -> Result<()> {
    let (tree, problems) = read_and_check(root)?;
    if !problems.is_empty() {
        for problem in &problems {
            println!("{problem}");
        }
        bail!(
            "vt: {} problem(s) found; nothing was rendered",
            problems.len()
        );
    }
    let (coverage, gaps) = render_tree(&tree)?;
    fs::create_dir_all(directory)
        .wrap_err_with(|| format!("failed to create {}", directory.display()))?;
    for (name, text) in [(COVERAGE_FILE, coverage), (GAPS_FILE, gaps)] {
        let path = directory.join(name);
        fs::write(&path, text).wrap_err_with(|| format!("failed to write {}", path.display()))?;
    }
    Ok(())
}

/// The text of the coverage and gaps documents for the data in `tree`, which
/// must be free of problems.
///
/// # Errors
///
/// Fails when an entry or the source registry does not parse, which a tree
/// that passed [`check_tree`] never does.
fn render_tree(tree: &Tree) -> Result<(String, String)> {
    let sources = match &tree.sources {
        Some(file) => SourceRegistry::parse(&file.text)
            .wrap_err_with(|| format!("{} does not parse", file.path))?,
        None => SourceRegistry::default(),
    };
    let mut records = Vec::new();
    for entry_file in &tree.entries {
        let Some(id) = entry_file.name.strip_suffix(".toml") else {
            bail!("{} is not an entry file", entry_file.file.path);
        };
        let entry = Entry::parse(&entry_file.file.text)
            .wrap_err_with(|| format!("{} does not parse", entry_file.file.path))?;
        records.push(Record {
            id: id.to_owned(),
            entry,
        });
    }
    let concepts: Vec<Concept> = tree
        .concepts
        .iter()
        .map(|(slug, file)| Concept {
            slug: slug.clone(),
            title: concept_title(&file.text),
        })
        .collect();
    Ok((
        render_coverage(&records, &sources, &concepts),
        render_gaps(&records),
    ))
}

/// The text of the first level-one heading of a concept page. A page without
/// one is a problem `vt check` reports, so the empty string here is never
/// rendered from valid data.
fn concept_title(text: &str) -> String {
    text.lines()
        .find_map(|line| line.strip_prefix("# "))
        .map(|title| title.trim().to_owned())
        .unwrap_or_default()
}

/// Read `docs/vt/` under `root` and validate everything in it, then, when the
/// data is valid, report each generated document that is out of date.
///
/// An `Err` means the directories could not be read; a problem with the data
/// is a [`Problem`] in the returned list.
pub fn check_root(root: &Path) -> Result<Vec<Problem>> {
    let (_, problems) = check_and_read(root)?;
    Ok(problems)
}

/// [`check_root`], and the tree it read, so a caller that wants the data after
/// checking it does not read the directories a second time.
pub fn check_and_read(root: &Path) -> Result<(Tree, Vec<Problem>)> {
    let (tree, mut problems) = read_and_check(root)?;
    if problems.is_empty() {
        problems.extend(stale_documents(root, &tree)?);
    }
    Ok((tree, problems))
}

/// Read `docs/vt/` under `root` and the problems with the data in it.
fn read_and_check(root: &Path) -> Result<(Tree, Vec<Problem>)> {
    let patterns = Patterns::new().wrap_err("a vt pattern does not compile")?;
    let tree = read_tree(root)?;
    let problems = check_tree(&tree, &patterns);
    Ok((tree, problems))
}

/// A problem for each generated document in `Documents/` that is missing, is
/// not a generated one (no [`GENERATED_MARKER`] on its third line), or differs
/// from a fresh render of `tree`.
///
/// A tree with no entries has nothing to render, so nothing is required of it.
fn stale_documents(root: &Path, tree: &Tree) -> Result<Vec<Problem>> {
    if tree.entries.is_empty() {
        return Ok(Vec::new());
    }
    let (coverage, gaps) = render_tree(tree)?;
    let mut problems = Vec::new();
    for (name, fresh) in [(COVERAGE_FILE, coverage), (GAPS_FILE, gaps)] {
        let relative = format!("{DOCUMENTS_DIR}/{name}");
        let path = root.join(DOCUMENTS_DIR).join(name);
        let existing = if path.is_file() {
            match read_text(&path, &relative)? {
                Ok(existing) => Some(existing),
                Err(problem) => {
                    problems.push(problem);
                    continue;
                }
            }
        } else {
            None
        };
        if !existing.is_some_and(|existing| is_generated(&existing) && existing == fresh) {
            problems.push(Problem::new(
                &relative,
                "is missing, not generated, or out of date with docs/vt/; \
                 run `cargo xtask vt render`",
            ));
        }
    }
    Ok(problems)
}

/// Whether `text` is a document `vt render` wrote.
fn is_generated(text: &str) -> bool {
    text.lines().nth(2) == Some(GENERATED_MARKER)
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
pub fn read_tree(root: &Path) -> Result<Tree> {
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
        let name = match file_name(&path, CONCEPTS_DIR) {
            Ok(name) => name,
            Err(problem) => {
                tree.unreadable.push(problem);
                continue;
            }
        };
        let Some(slug) = name.strip_suffix(".md") else {
            continue;
        };
        let relative = format!("{CONCEPTS_DIR}/{name}");
        match read_text(&path, &relative)? {
            Ok(text) => {
                tree.concepts.insert(
                    slug.to_owned(),
                    SourceFile {
                        path: relative,
                        text,
                    },
                );
            }
            Err(problem) => tree.unreadable.push(problem),
        }
    }
    Ok(tree)
}

/// Every problem with the data in `tree`.
fn check_tree(tree: &Tree, patterns: &Patterns) -> Vec<Problem> {
    let mut problems = tree.unreadable.clone();
    let known_sources = tree.sources.as_ref().map_or_else(BTreeMap::new, |file| {
        check_sources_file(file, patterns, &mut problems)
    });
    for (slug, file) in &tree.concepts {
        problems.extend(concept_problems(slug, file, patterns));
    }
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
    problems.extend(sgr_overlap_problems(tree));
    problems
}

/// The rules for a concept page: a slug name, a title, and published text.
fn concept_problems(slug: &str, file: &SourceFile, patterns: &Patterns) -> Vec<Problem> {
    let mut messages = Vec::new();
    if !patterns.is_slug(slug) {
        messages.push(format!(
            "concept slug {slug:?} must match {}",
            schema::SLUG_PATTERN
        ));
    }
    if concept_title(&file.text).is_empty() {
        messages.push("has no title; start the page with a `# ` heading".to_owned());
    }
    messages.extend(patterns.published_text_problems("concept page", &file.text));
    messages
        .into_iter()
        .map(|message| Problem::new(&file.path, message))
        .collect()
}

/// A problem for each pair of SGR entries whose `codes` overlap, naming both
/// files. An entry whose family or codes are not valid is left to the
/// single-entry rules.
fn sgr_overlap_problems(tree: &Tree) -> Vec<Problem> {
    let mut seen: Vec<((u32, u32), &str)> = Vec::new();
    let mut problems = Vec::new();
    for entry_file in &tree.entries {
        let Ok(entry) = Entry::parse(&entry_file.file.text) else {
            continue;
        };
        let Some(range) = entry
            .codes
            .as_deref()
            .filter(|_| entry.family == Family::Sgr)
            .and_then(codes_range)
        else {
            continue;
        };
        let path = entry_file.file.path.as_str();
        for &((start, end), other) in &seen {
            if range.0 <= end && start <= range.1 {
                problems.push(Problem::new(
                    path,
                    format!(
                        "`codes` {}-{} overlaps {start}-{end} in {other}",
                        range.0, range.1
                    ),
                ));
            }
        }
        seen.push((range, path));
    }
    problems
}

/// Validate `sources.toml`, adding what is wrong with it to `problems`, and
/// return the usable sources' URLs by id.
fn check_sources_file(
    file: &SourceFile,
    patterns: &Patterns,
    problems: &mut Vec<Problem>,
) -> BTreeMap<String, String> {
    let registry = match SourceRegistry::parse(&file.text) {
        Ok(registry) => registry,
        Err(error) => {
            problems.push(Problem::new(&file.path, error.to_string()));
            return BTreeMap::new();
        }
    };
    let mut ids = BTreeMap::new();
    for source in &registry.source {
        problems.extend(
            source_problems(source, patterns)
                .into_iter()
                .map(|message| Problem::new(&file.path, message)),
        );
        if ids.contains_key(&source.id) {
            problems.push(Problem::new(
                &file.path,
                format!("source id {:?} is declared more than once", source.id),
            ));
        } else {
            ids.insert(source.id.clone(), source.url.clone());
        }
    }
    ids
}

/// Validate one entry file: its name and place, then its contents.
fn check_entry_file(
    entry_file: &EntryFile,
    patterns: &Patterns,
    known_sources: &BTreeMap<String, String>,
    concepts: &BTreeMap<String, SourceFile>,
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
        messages.extend(identity_problems(id, entry));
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
/// registered source (whose URL ends in `/` when the reference has a `page`,
/// since the page is appended to it), and every concept has a page.
fn cross_reference_problems(
    entry: &Entry,
    known_sources: &BTreeMap<String, String>,
    concepts: &BTreeMap<String, SourceFile>,
) -> Vec<String> {
    let mut problems = Vec::new();
    for (index, reference) in entry.reference.iter().enumerate() {
        match known_sources.get(&reference.source) {
            None => problems.push(format!(
                "reference {} names source {:?}, which is not in sources.toml",
                index + 1,
                reference.source
            )),
            Some(url) if reference.page.is_some() && !url.ends_with('/') => {
                problems.push(format!(
                    "reference {} has a `page`, but source {:?} has url {url:?}, which does \
                     not end in `/`",
                    index + 1,
                    reference.source
                ));
            }
            Some(_) => {}
        }
    }
    for concept in &entry.concepts {
        if !concepts.contains_key(concept) {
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
            concepts: BTreeMap::from([concept_file("c0-in-sequences", "# Page\n\nText.\n")]),
            unreadable: Vec::new(),
        }
    }

    /// A concept page as `Tree::concepts` holds it.
    fn concept_file(slug: &str, text: &str) -> (String, SourceFile) {
        (
            slug.to_owned(),
            SourceFile {
                path: format!("{CONCEPTS_DIR}/{slug}.md"),
                text: text.to_owned(),
            },
        )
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
    fn a_source_title_that_names_a_task_is_a_problem_in_the_tree() {
        let mut tree = tree(Vec::new());
        tree.sources.as_mut().unwrap().text =
            SOURCES.replace("\"ECMA-48\"", "\"ECMA-48 (Task 123)\"");

        let found = messages(&tree);

        assert_one_problem(&found, "source ecma-48 title");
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
    fn a_mode_id_is_its_family_and_number_so_numbers_are_unique() {
        let mode = |number: u32| {
            ENTRY.replace("\"csi\"", "\"dec-mode\"").replacen(
                "\n[[",
                &format!("\nnumber = {number}\n[["),
                1,
            )
        };
        let found = messages(&tree(vec![entry_file(
            "dec-mode",
            "dec-mode-25.toml",
            &mode(1049),
        )]));
        assert_one_problem(&found, "must be \"dec-mode-1049\"");
        let found = messages(&tree(vec![
            entry_file("dec-mode", "dec-mode-25.toml", &mode(25)),
            entry_file("dec-mode", "dec-mode-cursor.toml", &mode(25)),
        ]));
        assert_one_problem(&found, "must be \"dec-mode-25\"");
    }

    fn sgr(codes: Option<&str>) -> String {
        let codes = codes.map_or_else(String::new, |codes| format!("codes = \"{codes}\"\n"));
        ENTRY
            .replace("\"csi\"", "\"sgr\"")
            .replacen("\n[[", &format!("\n{codes}[["), 1)
    }

    #[test]
    fn an_sgr_entry_needs_codes_and_an_id_that_matches_them() {
        let found = messages(&tree(vec![entry_file("sgr", "sgr-1.toml", &sgr(None))]));
        assert_one_problem(&found, "needs `codes`");
        let found = messages(&tree(vec![entry_file(
            "sgr",
            "sgr-bold.toml",
            &sgr(Some("1")),
        )]));
        assert_one_problem(&found, "must be \"sgr-1\"");
        assert_empty(&messages(&tree(vec![entry_file(
            "sgr",
            "sgr-30-37.toml",
            &sgr(Some("30-37")),
        )])));
    }

    #[test]
    fn overlapping_sgr_code_ranges_are_reported_with_both_files() {
        let found = messages(&tree(vec![
            entry_file("sgr", "sgr-30-37.toml", &sgr(Some("30-37"))),
            entry_file("sgr", "sgr-37.toml", &sgr(Some("37"))),
        ]));
        assert_one_problem(&found, "docs/vt/sequences/sgr/sgr-30-37.toml");
        assert!(
            found[0].starts_with("docs/vt/sequences/sgr/sgr-37.toml: "),
            "{found:?}"
        );
        let found = messages(&tree(vec![
            entry_file("sgr", "sgr-30-37.toml", &sgr(Some("30-37"))),
            entry_file("sgr", "sgr-35-40.toml", &sgr(Some("35-40"))),
        ]));
        assert_one_problem(&found, "overlaps 30-37");
        let adjacent = messages(&tree(vec![
            entry_file("sgr", "sgr-30-37.toml", &sgr(Some("30-37"))),
            entry_file("sgr", "sgr-38.toml", &sgr(Some("38"))),
            entry_file("sgr", "sgr-39.toml", &sgr(Some("39"))),
        ]));
        assert_eq!(adjacent, Vec::<String>::new());
    }

    #[test]
    fn a_page_reference_needs_a_source_url_that_ends_in_a_slash() {
        let with_page = entry_file(
            "csi",
            "csi-cup.toml",
            &ENTRY.replace("section = \"8.3.21\"", "page = \"CUP.html\""),
        );
        let found = messages(&tree(vec![with_page.clone()]));
        assert_one_problem(&found, "does not end in `/`");
        let mut slash = tree(vec![with_page]);
        slash.sources.as_mut().unwrap().text =
            SOURCES.replace("example.org/ecma-48", "example.org/ecma-48/");
        assert_empty(&check_tree(&slash, &patterns()));
        // A section reference does not append anything to the URL.
        assert_empty(&messages(&tree(vec![entry_file(
            "csi",
            "csi-cup.toml",
            ENTRY,
        )])));
    }

    #[test]
    fn a_concept_page_is_checked_as_published_text() {
        let found = |text: &str| {
            let mut tree = tree(Vec::new());
            tree.concepts = BTreeMap::from([concept_file("page", text)]);
            messages(&tree)
        };
        assert_empty(&found("# Title\n\nSee `<kbd>` and 0.13.2.\n"));
        let found_internal = found("# Title\n\nThis was Task 5.\n");
        assert_one_problem(&found_internal, "docs/vt/concepts/page.md: ");
        assert!(found_internal[0].contains("internal"), "{found_internal:?}");
        assert_one_problem(&found("# Title\n\nUse <kbd>x</kbd>.\n"), "HTML");
        assert_one_problem(&found("Text without a heading.\n"), "no title");
        let mut tree = tree(Vec::new());
        tree.concepts = BTreeMap::from([concept_file("Bad_Slug", "# T\n")]);
        assert_one_problem(&messages(&tree), "concept slug");
    }

    #[test]
    fn a_concept_title_is_the_first_level_one_heading() {
        assert_eq!(concept_title("intro\n# One\n## Two\n# Three\n"), "One");
        assert_eq!(concept_title("## Two\n"), "");
        assert_eq!(concept_title("#  Spaced  \n"), "Spaced");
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
        let dir = freminal_common::test_temp::tempdir().unwrap();
        assert_eq!(read_tree(dir.path()).unwrap(), Tree::default());
        assert_empty(&check_root(dir.path()).unwrap());
    }

    #[test]
    fn a_valid_tree_on_disk_has_no_problems() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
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
        assert!(tree.concepts.contains_key("c0-in-sequences"));
        assert_eq!(
            tree.concepts["c0-in-sequences"].path,
            "docs/vt/concepts/c0-in-sequences.md"
        );
        assert_empty(&check_tree(&tree, &patterns()));
        render_root(dir.path(), &dir.path().join(DOCUMENTS_DIR)).unwrap();
        assert_empty(&check_root(dir.path()).unwrap());
    }

    #[test]
    fn anything_else_in_the_entry_trees_is_a_problem() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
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
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("docs/vt/sequences/csi/csi-x.toml");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, [0xff, 0xfe]).unwrap();
        let found = check_root(dir.path()).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("UTF-8"), "{found:?}");
    }

    /// The fixture tree: a small `docs/vt/` with entries in several families, and
    /// the documents it renders to under `Documents/`.
    fn fixture_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/vt/fixtures/repo")
    }

    const COVERAGE_GOLDEN: &str =
        include_str!("fixtures/repo/Documents/ESCAPE_SEQUENCE_COVERAGE.md");
    const GAPS_GOLDEN: &str = include_str!("fixtures/repo/Documents/ESCAPE_SEQUENCE_GAPS.md");

    /// Copy the fixture's `docs/vt/` into `target`.
    fn copy_fixture(target: &Path) {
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
        copy_directory(&fixture_root().join("docs/vt"), &target.join("docs/vt"));
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn the_fixture_data_is_valid() {
        let tree = read_tree(&fixture_root()).unwrap();
        assert!(!tree.concepts.is_empty());
        assert_empty(&check_tree(&tree, &patterns()));
    }

    #[test]
    fn the_fixture_renders_to_the_golden_files() {
        let out = freminal_common::test_temp::tempdir().unwrap();
        render_root(&fixture_root(), out.path()).unwrap();
        assert_eq!(read(&out.path().join(COVERAGE_FILE)), COVERAGE_GOLDEN);
        assert_eq!(read(&out.path().join(GAPS_FILE)), GAPS_GOLDEN);
    }

    #[test]
    fn the_golden_files_carry_the_marker_on_their_third_line() {
        assert!(is_generated(COVERAGE_GOLDEN));
        assert!(is_generated(GAPS_GOLDEN));
        assert!(!is_generated(
            "# Escape Sequence Coverage\n\n## Last updated\n"
        ));
        assert!(!is_generated(""));
    }

    #[test]
    fn render_creates_the_output_directory() {
        let out = freminal_common::test_temp::tempdir().unwrap();
        let nested = out.path().join("a/b");
        render_root(&fixture_root(), &nested).unwrap();
        assert!(nested.join(COVERAGE_FILE).is_file());
        assert!(nested.join(GAPS_FILE).is_file());
    }

    #[test]
    fn render_refuses_and_writes_nothing_when_the_data_has_a_problem() {
        let root = freminal_common::test_temp::tempdir().unwrap();
        copy_fixture(root.path());
        write(
            root.path(),
            "docs/vt/sequences/csi/csi-bad.toml",
            &ENTRY.replace("Moves the cursor.", "Moves the cursor"),
        );
        let out = root.path().join("out");
        let error = render_root(root.path(), &out).unwrap_err().to_string();
        assert!(error.contains("nothing was rendered"), "{error}");
        assert!(!out.exists());
    }

    #[test]
    fn render_of_an_empty_tree_writes_documents_with_no_tables_of_entries() {
        let root = freminal_common::test_temp::tempdir().unwrap();
        let out = root.path().join("out");
        render_root(root.path(), &out).unwrap();
        assert!(read(&out.join(COVERAGE_FILE)).contains("| Total"));
        assert!(read(&out.join(GAPS_FILE)).contains("No gaps are recorded."));
    }

    #[test]
    fn render_tree_fails_on_data_that_does_not_parse() {
        let mut broken = read_tree(&fixture_root()).unwrap();
        broken.entries[0].file.text = "nonsense".to_owned();
        let error = format!("{:#}", render_tree(&broken).unwrap_err());
        assert!(error.contains("does not parse"), "{error}");
        let mut unnamed = read_tree(&fixture_root()).unwrap();
        unnamed.entries[0].name = "README.md".to_owned();
        assert!(render_tree(&unnamed).is_err());
    }

    /// A repository with the fixture data and its documents rendered into
    /// `Documents/`.
    fn rendered_repository() -> tempfile::TempDir {
        let root = freminal_common::test_temp::tempdir().unwrap();
        copy_fixture(root.path());
        render_root(root.path(), &root.path().join(DOCUMENTS_DIR)).unwrap();
        root
    }

    #[test]
    fn freshly_rendered_documents_are_not_stale() {
        let root = rendered_repository();
        assert_empty(&check_root(root.path()).unwrap());
    }

    #[test]
    fn a_change_to_the_data_is_reported_for_each_document_it_changes() {
        let root = rendered_repository();
        let path = root.path().join("docs/vt/sequences/csi/csi-cup.toml");
        let changed = read(&path).replace("Moves the cursor to", "Puts the cursor at");
        fs::write(&path, changed).unwrap();
        let found: Vec<String> = check_root(root.path())
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].starts_with("Documents/ESCAPE_SEQUENCE_COVERAGE.md: "),
            "{found:?}"
        );
        assert!(found[0].contains("cargo xtask vt render"), "{found:?}");

        // A new gap changes the gaps document as well.
        fs::write(
            root.path().join("docs/vt/sequences/csi/csi-rep.toml"),
            read(&root.path().join("docs/vt/sequences/csi/csi-rep.toml"))
                .replace("v0.14.0", "v0.16.0"),
        )
        .unwrap();
        let found = check_root(root.path()).unwrap();
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[1].path.ends_with(GAPS_FILE), "{found:?}");
    }

    #[test]
    fn a_hand_edited_generated_document_is_stale() {
        let root = rendered_repository();
        let path = root.path().join(DOCUMENTS_DIR).join(GAPS_FILE);
        fs::write(&path, format!("{}\nedited\n", read(&path))).unwrap();
        let found = check_root(root.path()).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].path.ends_with(GAPS_FILE), "{found:?}");
    }

    #[test]
    fn missing_documents_are_reported_once_there_is_an_entry() {
        let root = freminal_common::test_temp::tempdir().unwrap();
        copy_fixture(root.path());
        let found = check_root(root.path()).unwrap();
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].path.ends_with(COVERAGE_FILE), "{found:?}");
        assert!(found[1].path.ends_with(GAPS_FILE), "{found:?}");
        for problem in &found {
            assert!(
                problem.message.contains("cargo xtask vt render"),
                "{found:?}"
            );
        }
    }

    #[test]
    fn hand_written_documents_without_the_marker_are_reported() {
        let root = freminal_common::test_temp::tempdir().unwrap();
        copy_fixture(root.path());
        for name in [COVERAGE_FILE, GAPS_FILE] {
            write(
                root.path(),
                &format!("{DOCUMENTS_DIR}/{name}"),
                "# Escape Sequence Coverage\n\n## Last updated\n\nby hand\n",
            );
        }
        let found = check_root(root.path()).unwrap();
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].message.contains("not generated"), "{found:?}");
    }

    #[test]
    fn a_new_concept_page_makes_the_coverage_document_stale() {
        let root = rendered_repository();
        write(root.path(), "docs/vt/concepts/new-page.md", "# New page\n");
        let found = check_root(root.path()).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].path.ends_with(COVERAGE_FILE), "{found:?}");
    }

    #[test]
    fn the_coverage_document_links_the_concept_pages_by_their_titles() {
        let out = freminal_common::test_temp::tempdir().unwrap();
        render_root(&fixture_root(), out.path()).unwrap();
        let coverage = read(&out.path().join(COVERAGE_FILE));
        assert!(
            coverage.contains(
                "- [C0 controls inside escape sequences](../docs/vt/concepts/c0-in-sequences.md)"
            ),
            "{coverage}"
        );
    }

    #[test]
    fn stale_documents_are_not_reported_while_the_data_has_a_problem() {
        let root = rendered_repository();
        write(
            root.path(),
            "docs/vt/sequences/csi/csi-bad.toml",
            &ENTRY.replace("Moves the cursor.", "Moves the cursor"),
        );
        let found = check_root(root.path()).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].path.ends_with("csi-bad.toml"), "{found:?}");
    }

    #[test]
    fn a_generated_document_that_is_not_utf8_is_a_problem() {
        let root = rendered_repository();
        fs::write(root.path().join(DOCUMENTS_DIR).join(COVERAGE_FILE), [0xff]).unwrap();
        let found = check_root(root.path()).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("UTF-8"), "{found:?}");
    }

    #[test]
    fn the_repository_reference_is_free_of_problems() {
        assert_empty(&check_root(workspace_root().unwrap()).unwrap());
    }
}
