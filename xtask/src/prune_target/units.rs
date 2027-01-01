// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The build units of `target/debug/build/<crate>/<hash>/`: what each one is,
//! which are superseded, and the only function that deletes one.
//!
//! Those directories are the whole scope. Every other path under `target/`,
//! whether another part of cargo's output or something a person put there, is
//! never read or deleted. Nothing has to be listed as protected: a path is out
//! of scope unless it has exactly the form of a first-party unit.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};

use color_eyre::{
    eyre::{ensure, Context},
    Result,
};
use serde_json::Value;

/// Where the units live, relative to `target/`.
const UNITS_DIR: [&str; 2] = ["debug", "build"];

/// Whether `name` is a crate of this workspace. Third-party units are never
/// candidates: they are shared by every configuration and comparatively small.
fn is_first_party(name: &str) -> bool {
    name == "freminal"
        || name.starts_with("freminal-")
        || ["xtask", "portable-pty", "filedescriptor"].contains(&name)
}

/// Whether `name` has the form of a unit directory: 16 lowercase hex digits.
fn is_unit_hash(name: &str) -> bool {
    name.len() == 16
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Identifies one unit directory.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct UnitId {
    pub(super) krate: String,
    pub(super) hash: String,
}

impl UnitId {
    /// The unit `path` is in, when it is under `target/debug/build/`.
    fn containing(target: &Path, path: &Path) -> Option<Self> {
        let relative = path.strip_prefix(units_root(target)).ok()?;
        let mut names = relative.components().map(|component| match component {
            Component::Normal(name) => name.to_str(),
            _ => None,
        });
        let krate = names.next()??;
        let hash = names.next()??;
        is_unit_hash(hash).then(|| Self {
            krate: krate.to_owned(),
            hash: hash.to_owned(),
        })
    }

    fn dir(&self, target: &Path) -> PathBuf {
        units_root(target).join(&self.krate).join(&self.hash)
    }
}

fn units_root(target: &Path) -> PathBuf {
    UNITS_DIR
        .iter()
        .fold(target.to_path_buf(), |path, part| path.join(part))
}

/// A file's identity on disk, equal for two hard links to the same file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FileId {
    device: u64,
    inode: u64,
}

impl FileId {
    #[cfg(unix)]
    fn of(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let metadata = fs::symlink_metadata(path).ok()?;
        metadata.is_file().then(|| Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }

    /// Without an identity, a binary's unit goes unnamed and is kept.
    #[cfg(not(unix))]
    const fn of(_path: &Path) -> Option<Self> {
        None
    }
}

/// The units cargo named in this run.
///
/// Cargo names most artefacts by their path inside the unit directory, but a
/// built binary or example only by the path it is hard-linked to
/// (`target/debug/xtask`). Those are resolved back to their unit by file
/// identity, which has to be read before a later command replaces the link.
#[derive(Debug, Default)]
pub(super) struct NamedUnits {
    ids: HashSet<UnitId>,
    linked_files: HashSet<FileId>,
}

impl NamedUnits {
    /// Record every artefact path in the JSON one cargo command printed.
    pub(super) fn record(&mut self, target: &Path, cargo_json: &str) -> Result<()> {
        for line in cargo_json.lines().filter(|line| line.starts_with('{')) {
            let message: Value =
                serde_json::from_str(line).wrap_err("cargo printed a malformed JSON message")?;
            let filenames = message["filenames"].as_array().into_iter().flatten();
            let paths = filenames
                .chain([&message["executable"], &message["out_dir"]])
                .filter_map(Value::as_str);
            for path in paths.map(Path::new) {
                if let Some(id) = UnitId::containing(target, path) {
                    self.ids.insert(id);
                } else if let Some(file) = FileId::of(path) {
                    self.linked_files.insert(file);
                }
            }
        }
        Ok(())
    }

    fn contains(&self, unit: &Unit) -> bool {
        self.ids.contains(&unit.id)
            || unit
                .files
                .iter()
                .any(|file| self.linked_files.contains(file))
    }
}

/// What a unit's `out/` directory holds.
///
/// Part of [`Kind`] because `cargo clippy` and `cargo build` record a binary
/// under the same fingerprint name. Cargo names the clippy unit by its path, so
/// without this the real binary would look superseded by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Output {
    /// A compiled library (`.rlib`).
    Library,
    /// Type information only, from `cargo check` or clippy.
    Metadata,
    /// Something else, usually a linked executable.
    Linked,
    /// No artefact, such as a rustdoc record or a build script's run.
    Nothing,
}

/// What makes two units generations of the same thing.
///
/// The fingerprint fields are compared as well as the crate and the record
/// name, so a unit built with features or a profile that no command of this run
/// used is not taken for an old generation of one that was. Toolchain and
/// dependency versions are left out: they are what differs between generations.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Kind {
    krate: String,
    /// The fingerprint record's name, such as `test-lib-freminal_buffer`.
    record: String,
    output: Output,
    /// The values of [`CONFIGURATION_FIELDS`].
    configuration: [String; CONFIGURATION_FIELDS.len()],
}

/// The fingerprint fields that say how a unit was configured.
const CONFIGURATION_FIELDS: [&str; 5] = ["features", "profile", "target", "path", "compile_kind"];

/// One unit directory of a first-party crate.
#[derive(Debug)]
pub(super) struct Unit {
    pub(super) id: UnitId,
    pub(super) bytes: u64,
    /// `None` when the fingerprint is missing or does not say how the unit was
    /// configured.
    kind: Option<Kind>,
    files: Vec<FileId>,
}

/// Why a unit is kept, or that it is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Cargo named it in this run.
    Named,
    /// Another unit of the same kind was named instead: an old generation.
    Superseded,
    /// Nothing of its kind was named, so nothing shows that it is old.
    Unmatched,
}

/// Decide each unit's verdict, in order.
///
/// A unit is superseded only when cargo named a different unit of the same
/// kind. Anything unknown is kept: cargo's output does not name every live
/// unit, and other commands create units this run knows nothing about.
pub(super) fn classify(units: &[Unit], named: &NamedUnits) -> Vec<Verdict> {
    let named_kinds: HashSet<&Kind> = units
        .iter()
        .filter(|unit| named.contains(unit))
        .filter_map(|unit| unit.kind.as_ref())
        .collect();
    units
        .iter()
        .map(|unit| {
            if named.contains(unit) {
                Verdict::Named
            } else if unit
                .kind
                .as_ref()
                .is_some_and(|kind| named_kinds.contains(kind))
            {
                Verdict::Superseded
            } else {
                Verdict::Unmatched
            }
        })
        .collect()
}

/// Fail when `target/debug` or `target/debug/build` is a symbolic link.
///
/// Cargo follows such a link, for instance to a faster disk, so the units would
/// be outside the worktree, which is out of this tool's scope.
pub(super) fn ensure_units_are_inside(target: &Path) -> Result<()> {
    let mut dir = target.to_path_buf();
    for part in UNITS_DIR {
        dir.push(part);
        ensure!(
            !fs::symlink_metadata(&dir).is_ok_and(|metadata| metadata.is_symlink()),
            "{} is a symbolic link; only build directories inside the worktree are pruned",
            dir.display()
        );
    }
    Ok(())
}

/// Read every first-party unit, sorted. Symbolic links are never followed.
pub(super) fn scan(target: &Path) -> Result<Vec<Unit>> {
    ensure_units_are_inside(target)?;
    let root = units_root(target);
    let mut units = Vec::new();
    if !is_real_dir(&root) {
        return Ok(units);
    }
    for krate in child_dirs(&root)?
        .into_iter()
        .filter(|name| is_first_party(name))
    {
        for hash in child_dirs(&root.join(&krate))?
            .into_iter()
            .filter(|name| is_unit_hash(name))
        {
            units.push(read_unit(
                target,
                UnitId {
                    krate: krate.clone(),
                    hash,
                },
            )?);
        }
    }
    units.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(units)
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// The names of the real (not linked) directories in `dir`.
fn child_dirs(dir: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).wrap_err_with(|| format!("failed to read {}", dir.display()))? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            names.extend(entry.file_name().into_string().ok());
        }
    }
    Ok(names)
}

fn read_unit(target: &Path, id: UnitId) -> Result<Unit> {
    let dir = id.dir(target);
    let files = files_under(&dir)?;
    let mut bytes = 0;
    let mut all_regular = true;
    for file in &files {
        let metadata = fs::symlink_metadata(file)?;
        bytes += metadata.len();
        all_regular &= metadata.is_file();
    }
    let out = dir.join("out");
    let outputs: Vec<&PathBuf> = files.iter().filter(|file| file.starts_with(&out)).collect();
    Ok(Unit {
        // A link could bring in something from outside `target/` to decide what
        // the unit is, so a unit with one is not understood, and is kept.
        kind: if all_regular {
            read_kind(&id, &dir.join("fingerprint"), &files, &outputs)
        } else {
            None
        },
        files: outputs.iter().filter_map(|file| FileId::of(file)).collect(),
        id,
        bytes,
    })
}

/// Everything below `dir` that is not a directory, without following links.
fn files_under(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in
            fs::read_dir(&dir).wrap_err_with(|| format!("failed to read {}", dir.display()))?
        {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                pending.push(entry.path());
            } else {
                files.push(entry.path());
            }
        }
    }
    Ok(files)
}

fn read_kind(
    id: &UnitId,
    fingerprint: &Path,
    files: &[PathBuf],
    outputs: &[&PathBuf],
) -> Option<Kind> {
    let mut records = files.iter().filter(|file| {
        file.parent() == Some(fingerprint) && file.extension() == Some(OsStr::new("json"))
    });
    let record = records.next()?;
    if records.next().is_some() {
        return None;
    }
    let fields: Value = serde_json::from_str(&fs::read_to_string(record).ok()?).ok()?;
    // The run of a build script records no configuration, only zeros, so two of
    // them cannot be told apart. They are a few kilobytes each.
    if fields.get("target")?.as_u64() == Some(0) {
        return None;
    }
    let mut configuration = [const { String::new() }; CONFIGURATION_FIELDS.len()];
    for (value, field) in configuration.iter_mut().zip(CONFIGURATION_FIELDS) {
        *value = fields.get(field)?.to_string();
    }
    Some(Kind {
        krate: id.krate.clone(),
        record: record.file_stem()?.to_str()?.to_owned(),
        output: output_of(outputs),
        configuration,
    })
}

fn output_of(outputs: &[&PathBuf]) -> Output {
    let has = |extension: &str| {
        outputs
            .iter()
            .any(|file| file.extension() == Some(OsStr::new(extension)))
    };
    if has("rlib") {
        Output::Library
    } else if has("rmeta") {
        Output::Metadata
    } else if outputs
        .iter()
        .any(|file| file.extension() != Some(OsStr::new("d")))
    {
        Output::Linked
    } else {
        Output::Nothing
    }
}

/// Delete one unit directory. The only place this tool removes anything.
///
/// The path is checked again here, whatever the caller worked out: it must be
/// exactly `<target>/debug/build/<first-party crate>/<hash>`, with no link on
/// the way that could lead out of `target`.
pub(super) fn delete(target: &Path, id: &UnitId) -> Result<()> {
    let dir = id.dir(target);
    ensure_deletable(target, &dir)?;
    fs::remove_dir_all(&dir).wrap_err_with(|| format!("failed to delete {}", dir.display()))
}

fn ensure_deletable(target: &Path, dir: &Path) -> Result<()> {
    let refuse = format!("refusing to delete {}", dir.display());
    let parts: Option<Vec<&str>> = dir
        .strip_prefix(target)
        .wrap_err_with(|| refuse.clone())?
        .components()
        .map(|component| match component {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    let is_unit = match parts.as_deref() {
        Some([debug, build, krate, hash]) => {
            [*debug, *build] == UNITS_DIR && is_first_party(krate) && is_unit_hash(hash)
        }
        _ => false,
    };
    ensure!(is_unit, "{refuse}: not a first-party build unit");
    let real = dir.canonicalize().wrap_err_with(|| refuse.clone())?;
    ensure!(
        real == dir,
        "{refuse}: it is reached through a symbolic link"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIVE: &str = "aaaaaaaaaaaaaaaa";
    const OLD: &str = "bbbbbbbbbbbbbbbb";
    const OTHER: &str = "cccccccccccccccc";

    struct Tree {
        _dir: tempfile::TempDir,
        target: PathBuf,
    }

    impl Tree {
        fn new() -> Self {
            let dir = freminal_common::test_temp::tempdir().unwrap();
            let target = dir.path().canonicalize().unwrap().join("target");
            fs::create_dir_all(units_root(&target)).unwrap();
            Self { _dir: dir, target }
        }

        fn unit(&self, krate: &str, hash: &str, record: &str, out: &[&str]) -> PathBuf {
            self.unit_with(krate, hash, record, out, "[]")
        }

        fn unit_with(
            &self,
            krate: &str,
            hash: &str,
            record: &str,
            out: &[&str],
            features: &str,
        ) -> PathBuf {
            let dir = units_root(&self.target).join(krate).join(hash);
            fs::create_dir_all(dir.join("fingerprint")).unwrap();
            fs::create_dir_all(dir.join("out")).unwrap();
            let fields = serde_json::json!({
                "features": features, "profile": 1, "target": 2, "path": 3, "compile_kind": 0,
                // Differs between generations, and must not matter.
                "rustc": hash, "deps": [hash],
            });
            fs::write(
                dir.join(format!("fingerprint/{record}.json")),
                fields.to_string(),
            )
            .unwrap();
            for name in out {
                fs::write(dir.join("out").join(name), hash).unwrap();
            }
            dir
        }

        fn names(&self, paths: &[&Path]) -> NamedUnits {
            let mut named = NamedUnits::default();
            let json = serde_json::json!({
                "reason": "compiler-artifact", "filenames": paths, "executable": null,
            });
            named
                .record(&self.target, &format!("noise\n{json}\n"))
                .unwrap();
            named
        }

        fn verdict(&self, named: &NamedUnits, krate: &str, hash: &str) -> Option<Verdict> {
            let units = scan(&self.target).unwrap();
            let verdicts = classify(&units, named);
            units
                .iter()
                .zip(verdicts)
                .find(|(unit, _)| unit.id.krate == krate && unit.id.hash == hash)
                .map(|(_, verdict)| verdict)
        }
    }

    #[test]
    fn a_named_unit_is_kept_and_its_old_generation_is_superseded() {
        let tree = Tree::new();
        let live = tree.unit("freminal-buffer", LIVE, "test-lib-b", &["b-test"]);
        tree.unit("freminal-buffer", OLD, "test-lib-b", &["b-test"]);
        let named = tree.names(&[&live.join("out/b-test")]);
        assert_eq!(
            tree.verdict(&named, "freminal-buffer", LIVE),
            Some(Verdict::Named)
        );
        assert_eq!(
            tree.verdict(&named, "freminal-buffer", OLD),
            Some(Verdict::Superseded)
        );
    }

    #[test]
    fn executables_and_build_script_directories_name_units_too() {
        let tree = Tree::new();
        let test = tree.unit("freminal", LIVE, "test-lib-freminal", &["t"]);
        let script = tree.unit("freminal", OTHER, "run-build-script", &[]);
        let mut named = NamedUnits::default();
        let json = format!(
            "{}\n{}\n",
            serde_json::json!({"executable": test.join("out/t")}),
            serde_json::json!({"out_dir": script.join("out")}),
        );
        named.record(&tree.target, &json).unwrap();
        for hash in [LIVE, OTHER] {
            assert_eq!(tree.verdict(&named, "freminal", hash), Some(Verdict::Named));
        }
    }

    #[test]
    fn a_unit_with_no_named_generation_is_kept() {
        let tree = Tree::new();
        let live = tree.unit("freminal", LIVE, "lib-freminal", &["f.rlib", "f.rmeta"]);
        tree.unit("freminal", OLD, "doc-lib-freminal", &[]);
        let named = tree.names(&[&live.join("out/f.rlib")]);
        assert_eq!(
            tree.verdict(&named, "freminal", OLD),
            Some(Verdict::Unmatched)
        );
    }

    #[test]
    fn a_binary_is_not_superseded_by_the_clippy_unit_of_the_same_name() {
        let tree = Tree::new();
        let clippy = tree.unit("xtask", LIVE, "bin-xtask", &["libxtask.rmeta"]);
        tree.unit("xtask", OLD, "bin-xtask", &["xtask", "xtask.d"]);
        let named = tree.names(&[&clippy.join("out/libxtask.rmeta")]);
        assert_eq!(tree.verdict(&named, "xtask", OLD), Some(Verdict::Unmatched));
    }

    #[test]
    fn a_unit_with_other_features_is_not_superseded() {
        let tree = Tree::new();
        let live = tree.unit("freminal", LIVE, "lib-freminal", &["f.rlib"]);
        tree.unit_with(
            "freminal",
            OLD,
            "lib-freminal",
            &["f.rlib"],
            "[\"gl-pixel\"]",
        );
        let named = tree.names(&[&live.join("out/f.rlib")]);
        assert_eq!(
            tree.verdict(&named, "freminal", OLD),
            Some(Verdict::Unmatched)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_binary_named_only_by_its_hard_link_is_matched_to_its_unit() {
        let tree = Tree::new();
        let live = tree.unit("xtask", LIVE, "bin-xtask", &["xtask"]);
        tree.unit("xtask", OLD, "bin-xtask", &["xtask"]);
        let uplifted = tree.target.join("debug/xtask");
        fs::hard_link(live.join("out/xtask"), &uplifted).unwrap();
        let named = tree.names(&[&uplifted]);
        // A later command replacing the link does not lose the match.
        fs::remove_file(&uplifted).unwrap();
        assert_eq!(tree.verdict(&named, "xtask", LIVE), Some(Verdict::Named));
        assert_eq!(
            tree.verdict(&named, "xtask", OLD),
            Some(Verdict::Superseded)
        );
    }

    #[test]
    fn a_unit_whose_fingerprint_is_not_understood_is_kept() {
        let tree = Tree::new();
        let live = tree.unit("xtask", LIVE, "bin-xtask", &["xtask"]);
        let broken = tree.unit("xtask", OLD, "bin-xtask", &["xtask"]);
        fs::write(broken.join("fingerprint/bin-xtask.json"), "{}").unwrap();
        tree.unit("xtask", OTHER, "bin-xtask", &["xtask"]);
        tree.unit("xtask", OTHER, "second-record", &["xtask"]);
        let named = tree.names(&[&live.join("out/xtask")]);
        for hash in [OLD, OTHER] {
            assert_eq!(
                tree.verdict(&named, "xtask", hash),
                Some(Verdict::Unmatched)
            );
        }
    }

    #[test]
    fn the_run_of_a_build_script_is_kept() {
        let tree = Tree::new();
        let live = tree.unit("freminal", LIVE, "run-build-script", &[]);
        let other = tree.unit("freminal", OLD, "run-build-script", &[]);
        for dir in [&live, &other] {
            let fields = serde_json::json!({
                "features": "", "profile": 0, "target": 0, "path": 0, "compile_kind": 0,
            });
            fs::write(
                dir.join("fingerprint/run-build-script.json"),
                fields.to_string(),
            )
            .unwrap();
        }
        let named = tree.names(&[&live.join("out")]);
        assert_eq!(
            tree.verdict(&named, "freminal", OLD),
            Some(Verdict::Unmatched)
        );
    }

    #[test]
    fn every_workspace_member_is_first_party() {
        let manifest: toml::Value = toml::from_str(include_str!("../../../Cargo.toml")).unwrap();
        for member in manifest["workspace"]["members"].as_array().unwrap() {
            let name = member.as_str().unwrap();
            assert!(is_first_party(name), "{name}");
        }
    }

    #[test]
    fn only_first_party_units_are_scanned() {
        let tree = Tree::new();
        tree.unit("serde", LIVE, "lib-serde", &["s.rlib"]);
        tree.unit("freminalish", LIVE, "lib-f", &["f.rlib"]);
        // A build directory inside a directory of someone's own.
        let nested = tree.target.join("notes/debug/build/freminal");
        fs::create_dir_all(nested.join(LIVE)).unwrap();
        assert!(scan(&tree.target).unwrap().is_empty());
    }

    #[test]
    fn delete_removes_only_the_unit() {
        let tree = Tree::new();
        let live = tree.unit("xtask", LIVE, "bin-xtask", &["xtask"]);
        let old = tree.unit("xtask", OLD, "bin-xtask", &["xtask"]);
        let id = UnitId::containing(&tree.target, &old).unwrap();
        delete(&tree.target, &id).unwrap();
        assert!(!old.exists());
        assert!(live.join("out/xtask").exists());
    }

    #[test]
    fn paths_that_are_not_first_party_units_are_refused() {
        let tree = Tree::new();
        let target = &tree.target;
        for relative in [
            "",
            "debug",
            "debug/build/xtask",
            "debug/build/xtask/not-a-hash",
            "debug/build/xtask/aaaaaaaaaaaaaaaa/out",
            "debug/build/serde/aaaaaaaaaaaaaaaa",
            "release/build/xtask/aaaaaaaaaaaaaaaa",
            "debug/build/../aaaaaaaaaaaaaaaa",
            "notes",
            "notes/debug/build/xtask/aaaaaaaaaaaaaaaa",
            "debug/notes/xtask/aaaaaaaaaaaaaaaa",
        ] {
            assert!(
                ensure_deletable(target, &target.join(relative)).is_err(),
                "{relative}"
            );
        }
        assert!(ensure_deletable(target, Path::new("/etc")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_neither_scanned_nor_deleted_through() {
        use std::os::unix::fs::symlink;
        let tree = Tree::new();
        let outside = tree.target.parent().unwrap().join("outside");
        fs::create_dir_all(outside.join(LIVE)).unwrap();
        fs::write(outside.join("keep"), "keep").unwrap();
        // A whole crate directory linked out of the tree.
        symlink(&outside, units_root(&tree.target).join("xtask")).unwrap();
        // A link inside an ordinary unit: only the link may go.
        let unit = tree.unit("freminal", OLD, "lib-freminal", &["f.rlib"]);
        symlink(&outside, unit.join("out/link")).unwrap();

        let ids: Vec<UnitId> = scan(&tree.target)
            .unwrap()
            .into_iter()
            .map(|unit| unit.id)
            .collect();
        assert_eq!(
            ids,
            [UnitId {
                krate: "freminal".to_owned(),
                hash: OLD.to_owned()
            }]
        );
        let linked = UnitId {
            krate: "xtask".to_owned(),
            hash: LIVE.to_owned(),
        };
        assert!(delete(&tree.target, &linked).is_err());
        delete(&tree.target, &ids[0]).unwrap();
        assert!(outside.join("keep").exists());
        assert!(outside.join(LIVE).exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_unit_containing_a_link_is_kept() {
        use std::os::unix::fs::symlink;
        for linked in ["fingerprint/bin-xtask.json", "out/xtask"] {
            let tree = Tree::new();
            let live = tree.unit("xtask", LIVE, "bin-xtask", &["xtask"]);
            let old = tree.unit("xtask", OLD, "bin-xtask", &["xtask"]);
            let named = tree.names(&[&live.join("out/xtask")]);
            assert_eq!(
                tree.verdict(&named, "xtask", OLD),
                Some(Verdict::Superseded)
            );
            // The same content, reached through a link out of `target/`.
            let outside = tree.target.parent().unwrap().join("outside");
            fs::rename(old.join(linked), &outside).unwrap();
            symlink(&outside, old.join(linked)).unwrap();
            assert_eq!(
                tree.verdict(&named, "xtask", OLD),
                Some(Verdict::Unmatched),
                "{linked}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn units_behind_a_linked_build_directory_are_not_read() {
        let tree = Tree::new();
        tree.unit("xtask", OLD, "bin-xtask", &["xtask"]);
        let outside = tree.target.parent().unwrap().join("outside");
        for part in ["debug/build", "debug"] {
            let dir = tree.target.join(part);
            fs::rename(&dir, &outside).unwrap();
            std::os::unix::fs::symlink(&outside, &dir).unwrap();
            assert!(scan(&tree.target).is_err(), "{part}");
            fs::remove_file(&dir).unwrap();
            fs::rename(&outside, &dir).unwrap();
        }
        assert_eq!(scan(&tree.target).unwrap().len(), 1);
    }

    #[test]
    fn malformed_cargo_output_is_an_error() {
        let result = NamedUnits::default().record(Path::new("/t"), "{broken\n");
        assert!(result.is_err());
    }
}
