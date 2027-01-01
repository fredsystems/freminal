// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask site-data`: the bundle of facts the website renders.
//!
//! The website lives in another repository and is built from a `site-data`
//! bundle that freminal publishes with every release and nightly, so its
//! pages cannot drift from the code. This module builds that bundle: a
//! directory `site-data/` of JSON and markdown files, and the same directory
//! as `site-data.tar.gz`.
//!
//! The output is byte-for-byte reproducible. Object keys are sorted, every
//! file ends in a newline, the tarball's entries are sorted and carry fixed
//! timestamps and ownership, and the only date anywhere is the commit's.
//!
//! The shapes of the files are in [`output`]. Building is split from writing:
//! [`build_bundle`] produces the files in memory (a [`Bundle`]), and
//! [`write_bundle`] puts them on disk. Each kind of content is one
//! `insert_json` or `bundle.insert` call in [`build_bundle`], fed by its own
//! module.

mod changelog;
mod cli;
mod config;
mod docs;
mod home_manager;
mod keybindings;
pub mod output;
mod published;
mod themes;
mod vt;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use clap::{Args, ValueEnum};
use color_eyre::{
    eyre::{bail, eyre, Context},
    Result,
};
use flate2::{Compression, GzBuilder};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::published_text::PublishedText;

/// The version of the bundle format. Any change to the shape of a file bumps
/// this, because the website validates the bundle strictly and rejects a shape
/// it does not know.
const SCHEMA_VERSION: u32 = 2;

/// The directory inside the output directory, and the top-level directory of
/// the tarball.
const BUNDLE_DIRECTORY: &str = "site-data";

/// The tarball's file name.
const TARBALL_NAME: &str = "site-data.tar.gz";

/// The file in an assets directory that lists every checksum; it is not a
/// download of its own.
const CHECKSUMS_NAME: &str = "SHA256SUMS";

/// Where a release's assets are served from, up to the tag.
const RELEASE_DOWNLOAD_BASE: &str = "https://github.com/fredsystems/freminal/releases/download";

/// The bytes of a URL path segment that are written as `%XX`: everything but
/// the characters RFC 3986 allows in a path segment (`pchar`), which are the
/// unreserved ones, the sub-delimiters, `:` and `@`.
const PATH_SEGMENT_ESCAPES: &AsciiSet = &NON_ALPHANUMERIC
    // unreserved
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    // sub-delims
    .remove(b'!')
    .remove(b'$')
    .remove(b'&')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')')
    .remove(b'*')
    .remove(b'+')
    .remove(b',')
    .remove(b';')
    .remove(b'=')
    // the other two pchar characters
    .remove(b':')
    .remove(b'@');

/// The digits of a lowercase hexadecimal number.
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

/// The gzip level of the tarball, fixed so the bytes do not follow a library
/// default.
const GZIP_LEVEL: u32 = 6;

/// The gzip header's operating-system byte: 3 is Unix, whatever host builds.
const GZIP_OS_UNIX: u8 = 3;

/// Variables that point git at a repository other than the one in its working
/// directory. Git exports them to hooks, so a command run from a hook that
/// inherits them reads the hook's repository instead of the one it was given.
const GIT_REPOSITORY_VARIABLES: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_DIR",
    "GIT_INDEX_FILE",
    "GIT_NAMESPACE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_WORK_TREE",
];

/// The release channel a bundle is built for.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum Channel {
    /// A tagged release.
    Stable,
    /// A build of the development branch.
    Nightly,
}

impl Channel {
    /// The name the manifest records for this channel.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
        }
    }
}

/// The arguments of `cargo xtask site-data`.
#[derive(Clone, Debug, Args)]
pub struct SiteDataArgs {
    /// The directory to write `site-data/` and `site-data.tar.gz` into
    #[arg(long)]
    pub out: PathBuf,

    /// The release channel the bundle is built for
    #[arg(long, value_enum, default_value_t = Channel::Nightly)]
    pub channel: Channel,

    /// The git tag the bundle is built for; recorded in the manifest
    #[arg(long)]
    pub tag: Option<String>,

    /// A directory of release files to list, with sizes and checksums, in
    /// `assets.json`; needs `--tag`
    #[arg(long)]
    pub assets: Option<PathBuf>,

    /// The commit hash to record, instead of asking git for `HEAD`
    #[arg(long)]
    pub commit: Option<String>,

    /// The commit date to record (strict ISO 8601), instead of asking git for
    /// the date of `HEAD`
    #[arg(long)]
    pub commit_date: Option<String>,
}

/// What a bundle is built from, with every default resolved.
#[derive(Clone, Debug)]
struct Options {
    /// The release channel.
    channel: Channel,
    /// The git tag, if the build is for one.
    tag: Option<String>,
    /// The commit hash the bundle describes.
    commit: String,
    /// The commit's date in strict ISO 8601.
    commit_date: String,
    /// The directory of release files to list in `assets.json`, if any.
    assets: Option<PathBuf>,
}

/// The files of a bundle: the path of each relative to `site-data/`, in
/// order, mapped to its bytes.
type Bundle = BTreeMap<String, Vec<u8>>;

/// `cargo xtask site-data`.
pub fn run(args: &SiteDataArgs) -> Result<()> {
    let root = workspace_root()?;
    let options = resolve_options(args, root)?;
    let bundle = build_bundle(root, &options)?;
    write_bundle(&args.out, &bundle)?;
    tracing::info!(
        "site-data: wrote {} files to {} and {}",
        bundle.len(),
        args.out.join(BUNDLE_DIRECTORY).display(),
        args.out.join(TARBALL_NAME).display()
    );
    Ok(())
}

/// The workspace root, found from this crate's manifest directory.
fn workspace_root() -> Result<&'static Path> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| eyre!("could not determine workspace root"))
}

/// Turn the command-line arguments into [`Options`], asking git for whatever
/// the arguments leave out.
fn resolve_options(args: &SiteDataArgs, root: &Path) -> Result<Options> {
    if args.assets.is_some() && args.tag.is_none() {
        bail!("--assets needs --tag: the download URLs in assets.json contain the tag");
    }
    if args.channel == Channel::Stable {
        // A stable bundle describes a release, so its tag is the release's:
        // `v` and the version the workspace is at.
        let expected = format!("v{}", workspace_version(root)?);
        match args.tag.as_deref() {
            None => {
                bail!("--channel stable needs --tag {expected}: a stable bundle is for a release")
            }
            Some(tag) if tag != expected => {
                bail!("--channel stable needs --tag {expected} (the workspace version), not {tag}")
            }
            Some(_) => {}
        }
    }
    let commit = match &args.commit {
        Some(commit) => commit.clone(),
        None => git_output(root, &["rev-parse", "HEAD"])?,
    };
    let commit_date = match &args.commit_date {
        Some(date) => date.clone(),
        None => git_output(root, &["show", "-s", "--format=%cI", "HEAD"])?,
    };
    Ok(Options {
        channel: args.channel,
        tag: args.tag.clone(),
        commit,
        commit_date,
        assets: args.assets.clone(),
    })
}

/// Run `git` with `args` in `directory` and return its trimmed standard
/// output, acting on the repository in `directory` whatever git was started
/// from.
fn git_output(directory: &Path, args: &[&str]) -> Result<String> {
    let output = git_command(directory, args)
        .output()
        .wrap_err_with(|| format!("failed to run `git {}`", args.join(" ")))?;
    if !output.status.success() {
        bail!(
            "`git {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let text = String::from_utf8(output.stdout)
        .wrap_err_with(|| format!("`git {}` printed text that is not UTF-8", args.join(" ")))?;
    Ok(text.trim().to_owned())
}

/// The `git` command that runs `args` on the repository in `directory`: started
/// there, and with every variable that could point git at another repository
/// removed from its environment.
fn git_command(directory: &Path, args: &[&str]) -> std::process::Command {
    let mut command = std::process::Command::new("git");
    command.args(args).current_dir(directory);
    for variable in GIT_REPOSITORY_VARIABLES {
        command.env_remove(variable);
    }
    command
}

/// The workspace version, read from `[workspace.package]` in the root
/// `Cargo.toml`.
pub fn workspace_version(root: &Path) -> Result<String> {
    let path = root.join("Cargo.toml");
    let text =
        fs::read_to_string(&path).wrap_err_with(|| format!("failed to read {}", path.display()))?;
    let manifest: toml::Table =
        toml::from_str(&text).wrap_err_with(|| format!("failed to parse {}", path.display()))?;
    manifest
        .get("workspace")
        .and_then(toml::Value::as_table)
        .and_then(|workspace| workspace.get("package"))
        .and_then(toml::Value::as_table)
        .and_then(|package| package.get("version"))
        .and_then(toml::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| eyre!("{} has no [workspace.package] version", path.display()))
}

/// Build every file of the bundle in memory.
///
/// Each kind of content is added here by one call, from the module that knows
/// how to produce it. Files not produced yet are written empty, in their final
/// shape, so the layout of the bundle is stable from the start.
fn build_bundle(root: &Path, options: &Options) -> Result<Bundle> {
    let mut bundle = Bundle::new();

    insert_json(
        &mut bundle,
        "manifest.json",
        &output::Manifest {
            schema_version: SCHEMA_VERSION,
            channel: options.channel.as_str().to_owned(),
            version: workspace_version(root)?,
            tag: options.tag.clone(),
            commit: options.commit.clone(),
            commit_date: options.commit_date.clone(),
        },
    )?;
    let config = config::config()?;
    config::check_since_not_later(&config, &workspace_version(root)?)?;
    let cli = cli::cli();
    let themes = themes::themes();
    let keybindings = keybindings::keybindings()?;
    let docs = docs::docs(root)?;
    let vt = vt::vt(root)?;

    // Everything shown to readers passes the published-text rules before any
    // of it is put in the bundle.
    let published = PublishedText::new().wrap_err("a published-text pattern does not compile")?;
    let problems = published::published_problems(
        &published::Parts {
            docs: &docs,
            config: &config,
            cli: &cli,
            keybindings: &keybindings,
            themes: &themes,
        },
        &published,
    );
    if !problems.is_empty() {
        bail!(
            "the site-data text breaks the published-text rules:\n{}",
            problems.join("\n")
        );
    }

    insert_json(&mut bundle, "config.json", &config)?;
    insert_json(&mut bundle, "cli.json", &cli)?;
    insert_json(&mut bundle, "themes.json", &themes)?;
    insert_json(&mut bundle, "keybindings.json", &keybindings)?;
    insert_json(&mut bundle, "changelog.json", &changelog::changelog(root)?)?;
    for doc in docs {
        bundle.insert(format!("docs/{}", doc.name), doc.bytes);
    }

    insert_json(&mut bundle, "vt/sequences.json", &vt.sequences)?;
    insert_json(&mut bundle, "vt/sources.json", &vt.sources)?;
    for (slug, page) in vt.concepts {
        bundle.insert(format!("vt/concepts/{slug}.md"), page);
    }

    if let Some(directory) = &options.assets {
        // `resolve_options` guarantees a tag whenever there is an assets
        // directory, but the bundle builder stands on its own.
        let tag = options
            .tag
            .as_deref()
            .ok_or_else(|| eyre!("assets.json needs a tag for its download URLs"))?;
        insert_json(&mut bundle, "assets.json", &read_assets(directory, tag)?)?;
    }

    Ok(bundle)
}

/// Add `value` to `bundle` as the JSON file `path`.
fn insert_json<T: Serialize>(bundle: &mut Bundle, path: &str, value: &T) -> Result<()> {
    let bytes = json_bytes(value).wrap_err_with(|| format!("failed to serialise {path}"))?;
    bundle.insert(path.to_owned(), bytes);
    Ok(())
}

/// `value` as pretty-printed JSON with every object's keys sorted and a
/// trailing newline.
fn json_bytes<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let value = sort_keys(serde_json::to_value(value)?);
    let mut text = serde_json::to_string_pretty(&value)?;
    text.push('\n');
    Ok(text.into_bytes())
}

/// `value` with the keys of every object in sorted order.
///
/// The order is built explicitly instead of trusted to the map type, which
/// keeps insertion order when any crate in the build enables `serde_json`'s
/// `preserve_order`.
fn sort_keys(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, sort_keys(value)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sort_keys).collect()),
        other => other,
    }
}

/// The downloadable files of release `tag` found directly in `directory`,
/// sorted by name, with their sizes and checksums.
///
/// The checksum list and the bundle's own tarball are not downloads of their
/// own and are left out, as are subdirectories.
fn read_assets(directory: &Path, tag: &str) -> Result<Vec<output::Asset>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(directory)
        .wrap_err_with(|| format!("failed to read assets directory {}", directory.display()))?
    {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|name| eyre!("asset file name is not UTF-8: {name:?}"))?;
        if name != TARBALL_NAME && name != CHECKSUMS_NAME {
            names.push(name);
        }
    }
    names.sort();

    names
        .into_iter()
        .map(|name| {
            let path = directory.join(&name);
            let (size, sha256) = size_and_sha256(&path)
                .wrap_err_with(|| format!("failed to read {}", path.display()))?;
            Ok(output::Asset {
                url: format!(
                    "{RELEASE_DOWNLOAD_BASE}/{}/{}",
                    path_segment(tag),
                    path_segment(&name)
                ),
                sha256,
                size,
                name,
            })
        })
        .collect()
}

/// `text` as one segment of a URL path: the UTF-8 bytes outside RFC 3986's
/// `pchar` set are written `%XX`, so a `/`, `#`, `?`, `%` or space in a tag or
/// file name cannot change which resource the URL names.
fn path_segment(text: &str) -> String {
    utf8_percent_encode(text, PATH_SEGMENT_ESCAPES).to_string()
}

/// The size in bytes and the lowercase-hex SHA-256 of the file at `path`,
/// read in chunks so a large release file is never held in memory.
fn size_and_sha256(path: &Path) -> Result<(u64, String)> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 8 * 1024];
    let mut size = 0_u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size += u64::try_from(read)?;
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push(char::from(HEX_DIGITS[usize::from(byte >> 4)]));
        hex.push(char::from(HEX_DIGITS[usize::from(byte & 0x0f)]));
    }
    Ok((size, hex))
}

/// Write `bundle` to `<out>/site-data/` and `<out>/site-data.tar.gz`,
/// replacing a `site-data/` left by an earlier run.
fn write_bundle(out: &Path, bundle: &Bundle) -> Result<()> {
    let directory = out.join(BUNDLE_DIRECTORY);
    if directory.exists() {
        fs::remove_dir_all(&directory)
            .wrap_err_with(|| format!("failed to remove {}", directory.display()))?;
    }
    fs::create_dir_all(&directory)
        .wrap_err_with(|| format!("failed to create {}", directory.display()))?;

    for (relative, bytes) in bundle {
        let path = directory.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .wrap_err_with(|| format!("failed to create {}", parent.display()))?;
        }
        fs::write(&path, bytes).wrap_err_with(|| format!("failed to write {}", path.display()))?;
    }

    let tarball = out.join(TARBALL_NAME);
    fs::write(&tarball, tarball_bytes(bundle)?)
        .wrap_err_with(|| format!("failed to write {}", tarball.display()))
}

/// The bundle as a gzip-compressed tar archive whose bytes depend on nothing
/// but the bundle: entries sorted by path under a top-level `site-data/`
/// directory (directories included), every timestamp zero, no owner names, a
/// fixed mode per kind of entry, and a gzip header with no name or time.
fn tarball_bytes(bundle: &Bundle) -> Result<Vec<u8>> {
    // Every directory above a file, so extracting needs no implied ones.
    let mut directories = BTreeSet::from([BUNDLE_DIRECTORY.to_owned()]);
    for relative in bundle.keys() {
        let mut path = BUNDLE_DIRECTORY.to_owned();
        let mut parts: Vec<&str> = relative.split('/').collect();
        parts.pop();
        for part in parts {
            path.push('/');
            path.push_str(part);
            directories.insert(path.clone());
        }
    }

    let mut entries: Vec<(String, Option<&[u8]>)> = directories
        .into_iter()
        .map(|directory| (directory, None))
        .collect();
    entries.extend(bundle.iter().map(|(relative, bytes)| {
        (
            format!("{BUNDLE_DIRECTORY}/{relative}"),
            Some(bytes.as_slice()),
        )
    }));
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let mut builder = tar::Builder::new(Vec::new());
    for (path, contents) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        header.set_username("")?;
        header.set_groupname("")?;
        if let Some(bytes) = contents {
            header.set_entry_type(tar::EntryType::Regular);
            header.set_mode(0o644);
            header.set_size(u64::try_from(bytes.len())?);
            header.set_cksum();
            builder.append_data(&mut header, &path, bytes)?;
        } else {
            header.set_entry_type(tar::EntryType::Directory);
            header.set_mode(0o755);
            header.set_size(0);
            header.set_cksum();
            builder.append_data(&mut header, format!("{path}/"), io::empty())?;
        }
    }
    let archive = builder.into_inner()?;

    let mut encoder = GzBuilder::new()
        .mtime(0)
        .operating_system(GZIP_OS_UNIX)
        .write(Vec::new(), Compression::new(GZIP_LEVEL));
    encoder.write_all(&archive)?;
    Ok(encoder.finish()?)
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use flate2::read::GzDecoder;
    use tempfile::TempDir;

    use super::*;

    /// Options that never ask git for anything: tests must not run git, which
    /// under a commit hook can act on the wrong repository.
    fn options() -> Options {
        Options {
            channel: Channel::Nightly,
            tag: Some("nightly-20261214".to_owned()),
            commit: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            commit_date: "2026-12-14T10:11:12+00:00".to_owned(),
            assets: None,
        }
    }

    /// Arguments that name the commit and its date, so no git is run.
    fn args(out: &Path) -> SiteDataArgs {
        SiteDataArgs {
            out: out.to_path_buf(),
            channel: Channel::Nightly,
            tag: Some("v1.2.3".to_owned()),
            assets: None,
            commit: Some("c0ffee".to_owned()),
            commit_date: Some("2026-01-02T03:04:05+00:00".to_owned()),
        }
    }

    /// A directory holding a `Cargo.toml` with a known workspace version.
    fn root_with_version(version: &str) -> TempDir {
        let root = freminal_common::test_temp::tempdir().unwrap();
        fs::write(
            root.path().join("Cargo.toml"),
            format!("[workspace]\nmembers = []\n\n[workspace.package]\nversion = \"{version}\"\n"),
        )
        .unwrap();
        // The export runs `changelog check`, which wants `CHANGELOG.md` to
        // match the (here empty) changelog data.
        let changelog = crate::changelog::render_repository(root.path()).unwrap();
        fs::write(root.path().join("CHANGELOG.md"), changelog).unwrap();
        root
    }

    /// Every file under `directory`, as relative path to bytes.
    fn read_tree(directory: &Path) -> BTreeMap<String, Vec<u8>> {
        fn walk(base: &Path, directory: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(base, &path, files);
                } else {
                    let relative = path
                        .strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    files.insert(relative, fs::read(&path).unwrap());
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(directory, directory, &mut files);
        files
    }

    fn json(bundle: &Bundle, path: &str) -> Value {
        serde_json::from_slice(&bundle[path]).unwrap()
    }

    /// Every published shape file: the schema version, its text, and the
    /// SHA-256 of its text. A shape file is never edited after the website has
    /// been told to accept its version; the next shape is a new file. The last
    /// entry is the current version.
    const SHAPE_FILES: [(u32, &str, &str); 1] = [(
        2,
        include_str!("shape_v2.txt"),
        "bae9d83fcd8fe3e5a644b8979252b868de48645368e00922c176aa44cd87b91a",
    )];

    /// The JSON files of the bundle and the output type each one is written
    /// from, as a schema of that type.
    fn file_schemas() -> BTreeMap<&'static str, Value> {
        [
            (
                "assets.json",
                schemars::schema_for!(Vec<output::Asset>).to_value(),
            ),
            (
                "changelog.json",
                schemars::schema_for!(output::Changelog).to_value(),
            ),
            ("cli.json", schemars::schema_for!(output::Cli).to_value()),
            (
                "config.json",
                schemars::schema_for!(output::ConfigFile).to_value(),
            ),
            (
                "keybindings.json",
                schemars::schema_for!(Vec<output::Keybinding>).to_value(),
            ),
            (
                "manifest.json",
                schemars::schema_for!(output::Manifest).to_value(),
            ),
            (
                "themes.json",
                schemars::schema_for!(Vec<output::Theme>).to_value(),
            ),
            (
                "vt/sequences.json",
                schemars::schema_for!(Vec<output::VtSequence>).to_value(),
            ),
            (
                "vt/sources.json",
                schemars::schema_for!(Vec<output::VtSource>).to_value(),
            ),
        ]
        .into_iter()
        .collect()
    }

    /// What a type declares about the JSON it is written as: the types at each
    /// key path (objects add `.key`, arrays `[]`; an optional value adds
    /// `null`), and the keys each object must have.
    #[derive(Default)]
    struct Declared {
        types: BTreeMap<String, BTreeSet<String>>,
        required: BTreeMap<String, BTreeSet<String>>,
    }

    /// The path of member `key` of the object at `path`.
    fn member_path(path: &str, key: &str) -> String {
        if path.is_empty() {
            key.to_owned()
        } else {
            format!("{path}.{key}")
        }
    }

    /// The type name the shape files use for a JSON Schema type.
    fn shape_type(schema_type: &str) -> String {
        match schema_type {
            "integer" => "number".to_owned(),
            other => other.to_owned(),
        }
    }

    /// Add what the schema `node` declares at `path` to `declared`.
    fn declare(root: &Value, node: &Value, path: &str, declared: &mut Declared) {
        if let Some(reference) = node.get("$ref").and_then(Value::as_str) {
            if let Some(target) = reference
                .strip_prefix("#/$defs/")
                .and_then(|name| root["$defs"].get(name))
            {
                declare(root, target, path, declared);
            }
            return;
        }
        for alternatives in ["anyOf", "oneOf"] {
            for alternative in node
                .get(alternatives)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                declare(root, alternative, path, declared);
            }
        }
        let kinds: Vec<&str> = match node.get("type") {
            Some(Value::String(kind)) => vec![kind.as_str()],
            Some(Value::Array(kinds)) => kinds.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        for kind in kinds {
            declared
                .types
                .entry(path.to_owned())
                .or_default()
                .insert(shape_type(kind));
        }
        if let Some(properties) = node.get("properties").and_then(Value::as_object) {
            declared
                .required
                .entry(path.to_owned())
                .or_default()
                .extend(
                    node.get("required")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned),
                );
            for (key, member) in properties {
                declare(root, member, &member_path(path, key), declared);
            }
        }
        if let Some(items) = node.get("items") {
            declare(root, items, &format!("{path}[]"), declared);
        }
    }

    /// The declared shape of every file of the bundle, from its output type.
    fn declared_shapes() -> BTreeMap<&'static str, Declared> {
        file_schemas()
            .into_iter()
            .map(|(file, schema)| {
                let mut declared = Declared::default();
                declare(&schema, &schema, "", &mut declared);
                (file, declared)
            })
            .collect()
    }

    /// The path as the shape file writes it.
    fn shown(path: &str) -> &str {
        if path.is_empty() {
            "$"
        } else {
            path
        }
    }

    /// The declared shapes as the text of a shape file: one
    /// `file: path: type|type` line per path, sorted.
    fn declared_shape_text() -> String {
        let mut lines: Vec<String> = declared_shapes()
            .iter()
            .flat_map(|(file, declared)| {
                declared.types.iter().map(move |(path, kinds)| {
                    let kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
                    format!("{file}: {}: {}", shown(path), kinds.join("|"))
                })
            })
            .collect();
        lines.sort();
        lines.into_iter().map(|line| line + "\n").collect()
    }

    /// The SHA-256 of `text` as lowercase hex.
    fn sha256_hex(text: &str) -> String {
        Sha256::digest(text.as_bytes())
            .iter()
            .flat_map(|byte| {
                [
                    char::from(HEX_DIGITS[usize::from(byte >> 4)]),
                    char::from(HEX_DIGITS[usize::from(byte & 0x0f)]),
                ]
            })
            .collect()
    }

    /// `text` with LF line endings: a working copy from a client that ignores
    /// `.gitattributes` still has the bytes the pinned digests are of.
    fn lf(text: &str) -> String {
        text.replace("\r\n", "\n")
    }

    /// The current shape file, with LF line endings.
    fn current_shape_file() -> String {
        lf(SHAPE_FILES[SHAPE_FILES.len() - 1].1)
    }

    #[test]
    fn the_current_shape_file_is_for_the_schema_version() {
        let (version, _, _) = SHAPE_FILES[SHAPE_FILES.len() - 1];

        assert_eq!(
            version, SCHEMA_VERSION,
            "SCHEMA_VERSION changed: write xtask/src/site_data/shape_v{SCHEMA_VERSION}.txt, add \
             it to SHAPE_FILES with its SHA-256, and have the website accept the new version \
             first"
        );
        assert!(SHAPE_FILES.windows(2).all(|pair| pair[0].0 < pair[1].0));
    }

    #[test]
    fn a_published_shape_file_is_never_edited() {
        for (version, text, pinned) in SHAPE_FILES {
            assert_eq!(
                sha256_hex(&lf(text)),
                pinned,
                "shape_v{version}.txt changed. A shape file is frozen once the website accepts \
                 its version: add shape_v{next}.txt, bump SCHEMA_VERSION to {next}, add the new \
                 file to SHAPE_FILES, and have the website accept the new version first",
                next = version + 1
            );
        }
    }

    /// The shape file is the declared shape of the output types, in full,
    /// whatever today's data holds.
    #[test]
    fn the_shape_file_is_what_the_output_types_declare() {
        let declared = declared_shape_text();

        assert_eq!(
            current_shape_file(),
            declared,
            "the bundle's shape changed: bump SCHEMA_VERSION, write the new shape file, and \
             have the website accept the new version first. The output types now declare:\n\
             {declared}"
        );
    }

    /// A working copy with CRLF line endings verifies the same digests and
    /// holds the same shape.
    #[test]
    fn a_crlf_copy_of_a_shape_file_verifies_like_the_original() {
        for (_, text, pinned) in SHAPE_FILES {
            let crlf = text.replace('\n', "\r\n");

            assert_ne!(crlf, text);
            assert_eq!(sha256_hex(&lf(&crlf)), pinned);
        }
        let last = SHAPE_FILES[SHAPE_FILES.len() - 1].1;
        assert_eq!(lf(&last.replace('\n', "\r\n")), declared_shape_text());
    }

    #[test]
    fn every_array_in_the_shape_file_declares_its_items() {
        let shape = current_shape_file();
        let lines: BTreeSet<&str> = shape.lines().collect();
        let paths: BTreeSet<(&str, &str)> = lines
            .iter()
            .filter_map(|line| {
                let (file, rest) = line.split_once(": ")?;
                let (path, _) = rest.split_once(": ")?;
                Some((file, path))
            })
            .collect();

        for line in &lines {
            let mut parts = line.splitn(3, ": ");
            let (file, path, kinds) = (
                parts.next().unwrap(),
                parts.next().unwrap(),
                parts.next().unwrap(),
            );
            if kinds.split('|').any(|kind| kind == "array") {
                let items = if path == "$" {
                    "[]".to_owned()
                } else {
                    format!("{path}[]")
                };
                assert!(
                    paths.contains(&(file, items.as_str())),
                    "{file}: {path} is an array with no `{items}` line"
                );
            }
        }
    }

    /// Check `value` against the declared shape of its file, collecting
    /// everything that does not conform.
    fn conform(
        value: &Value,
        path: &str,
        declared: &Declared,
        file: &str,
        problems: &mut Vec<String>,
    ) {
        let kind = match value {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        };
        match declared.types.get(path) {
            None => {
                problems.push(format!("{file}: {} is not declared", shown(path)));
                return;
            }
            Some(kinds) if !kinds.contains(kind) => problems.push(format!(
                "{file}: {} is {kind}, declared {kinds:?}",
                shown(path)
            )),
            Some(_) => {}
        }
        match value {
            Value::Array(items) => {
                for item in items {
                    conform(item, &format!("{path}[]"), declared, file, problems);
                }
            }
            Value::Object(map) => {
                for key in declared.required.get(path).into_iter().flatten() {
                    if !map.contains_key(key) {
                        problems.push(format!(
                            "{file}: an object at {} has no `{key}`",
                            shown(path)
                        ));
                    }
                }
                for (key, member) in map {
                    conform(member, &member_path(path, key), declared, file, problems);
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
        }
    }

    /// The real bundle's data fits the shapes its types declare.
    #[test]
    fn the_bundle_data_conforms_to_the_declared_shape() {
        let bundle = build_bundle(workspace_root().unwrap(), &options()).unwrap();
        let declared = declared_shapes();

        let mut problems = Vec::new();
        let mut checked = 0;
        for (name, bytes) in &bundle {
            let is_json = Path::new(name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("json"));
            if !is_json {
                continue;
            }
            let Some(shape) = declared.get(name.as_str()) else {
                problems.push(format!("{name} has no output type in the shape test"));
                continue;
            };
            conform(
                &serde_json::from_slice(bytes).unwrap(),
                "",
                shape,
                name,
                &mut problems,
            );
            checked += 1;
        }

        assert!(problems.is_empty(), "{}", problems.join("\n"));
        assert!(checked >= 8, "{checked}");
    }

    #[test]
    fn serde_renames_and_optional_values_reach_the_declared_shape() {
        let text = declared_shape_text();

        assert!(text.contains("config.json: sections[].options[].type: string\n"));
        assert!(!text.contains("sections[].options[].kind"));
        assert!(text.contains("config.json: sections[].options[].default: null|string\n"));
        assert!(text.contains("changelog.json: unreleased[].issues[]: number\n"));
        assert!(text.contains("vt/sequences.json: [].number: null|number\n"));
    }

    #[test]
    fn manifest_records_the_build() {
        let root = root_with_version("9.8.7-beta.1");
        let bundle = build_bundle(root.path(), &options()).unwrap();

        let manifest = json(&bundle, "manifest.json");
        assert_eq!(manifest["schema_version"], 2);
        assert_eq!(manifest["channel"], "nightly");
        assert_eq!(manifest["version"], "9.8.7-beta.1");
        assert_eq!(manifest["tag"], "nightly-20261214");
        assert_eq!(
            manifest["commit"],
            "0123456789abcdef0123456789abcdef01234567"
        );
        assert_eq!(manifest["commit_date"], "2026-12-14T10:11:12+00:00");
        assert_eq!(manifest.as_object().unwrap().len(), 6);
    }

    #[test]
    fn manifest_tag_is_null_without_a_tag_and_channel_follows_the_option() {
        let root = root_with_version("1.0.0");
        let options = Options {
            channel: Channel::Stable,
            tag: None,
            ..options()
        };
        let bundle = build_bundle(root.path(), &options).unwrap();

        let manifest = json(&bundle, "manifest.json");
        assert_eq!(manifest["channel"], "stable");
        assert_eq!(manifest["tag"], Value::Null);
    }

    #[test]
    fn the_real_workspace_version_is_semver() {
        let version = workspace_version(workspace_root().unwrap()).unwrap();
        semver::Version::parse(&version).unwrap();
    }

    #[test]
    fn every_listed_file_is_written_and_the_unfilled_ones_are_empty() {
        // The temporary root has no `docs/vt/` and no changelog, so those are
        // empty.
        let root = root_with_version("1.0.0");
        let bundle = build_bundle(root.path(), &options()).unwrap();

        assert_eq!(
            bundle.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "changelog.json",
                "cli.json",
                "config.json",
                "keybindings.json",
                "manifest.json",
                "themes.json",
                "vt/sequences.json",
                "vt/sources.json"
            ]
        );
        let config = json(&bundle, "config.json");
        let sections = config["sections"].as_array().unwrap();
        assert!(sections.len() > 20, "{}", sections.len());
        assert_eq!(sections[0]["key"], "font");
        let cli = json(&bundle, "cli.json");
        assert_eq!(cli["name"], "freminal");
        assert!(cli["args"].as_array().is_some_and(|args| !args.is_empty()));
        assert_eq!(
            json(&bundle, "themes.json").as_array().map(Vec::len),
            Some(27)
        );
        assert_eq!(
            json(&bundle, "keybindings.json").as_array().map(Vec::len),
            Some(freminal_common::keybindings::KeyAction::ALL.len())
        );
        // The temporary root has no `changelog/` or `changelog.d/`.
        assert_eq!(
            json(&bundle, "changelog.json"),
            serde_json::json!({ "released": [], "unreleased": [] })
        );
    }

    #[test]
    fn the_real_tree_builds_and_its_text_passes_the_published_text_rules() {
        let bundle = build_bundle(workspace_root().unwrap(), &options()).unwrap();

        assert!(bundle.contains_key("cli.json"));
        assert!(bundle.contains_key("vt/sequences.json"));
    }

    #[test]
    fn an_option_introduced_after_the_workspace_release_fails_the_build_naming_it() {
        // The real option reference names releases later than 0.1.0.
        let root = root_with_version("0.1.0");

        let error = build_bundle(root.path(), &options()).unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("later than the release"), "{message}");
        assert!(message.contains("`font."), "{message}");
    }

    #[test]
    fn pages_in_docs_are_copied_into_the_bundle_byte_for_byte() {
        let root = root_with_version("1.0.0");
        fs::create_dir_all(root.path().join("docs/vt")).unwrap();
        let page = "---\ntitle: Install\ndescription: How to install.\norder: 1\n---\n# Install\n";
        fs::write(root.path().join("docs/install.md"), page).unwrap();
        fs::write(root.path().join("docs/vt/ignored.md"), "no front matter").unwrap();

        let bundle = build_bundle(root.path(), &options()).unwrap();

        assert_eq!(bundle["docs/install.md"], page.as_bytes());
        assert!(!bundle.keys().any(|path| path.contains("ignored")));
    }

    #[test]
    fn a_page_without_a_title_fails_the_build_naming_the_file() {
        let root = root_with_version("1.0.0");
        fs::create_dir(root.path().join("docs")).unwrap();
        fs::write(
            root.path().join("docs/a.md"),
            "---\ndescription: D.\norder: 1\n---\nBody\n",
        )
        .unwrap();

        let error = build_bundle(root.path(), &options()).unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("docs/a.md"), "{message}");
        assert!(message.contains("missing `title`"), "{message}");
    }

    #[test]
    fn a_page_with_a_task_reference_fails_the_build_naming_the_file_and_field() {
        let root = root_with_version("1.0.0");
        fs::create_dir(root.path().join("docs")).unwrap();
        fs::write(
            root.path().join("docs/b.md"),
            "---\ntitle: B\ndescription: D.\norder: 1\n---\nSee Task 123.\n",
        )
        .unwrap();

        let error = build_bundle(root.path(), &options()).unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("docs/b.md body"), "{message}");
        assert!(message.contains("internal planning document"), "{message}");
    }

    #[test]
    fn a_page_with_a_bad_file_name_fails_the_build() {
        let root = root_with_version("1.0.0");
        fs::create_dir(root.path().join("docs")).unwrap();
        fs::write(
            root.path().join("docs/Bad_Name.md"),
            "---\ntitle: B\ndescription: D.\norder: 1\n---\n",
        )
        .unwrap();

        let message = format!("{:#}", build_bundle(root.path(), &options()).unwrap_err());

        assert!(message.contains("docs/Bad_Name.md"), "{message}");
    }

    #[test]
    fn git_runs_in_the_given_directory_with_every_redirect_variable_removed() {
        // Built and inspected, never run: tests must not run git.
        let command = git_command(Path::new("/some/where"), &["rev-parse", "HEAD"]);

        assert_eq!(command.get_program(), "git");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["rev-parse", "HEAD"]
        );
        assert_eq!(command.get_current_dir(), Some(Path::new("/some/where")));
        let envs: Vec<_> = command.get_envs().collect();
        for variable in GIT_REPOSITORY_VARIABLES {
            assert!(
                envs.iter()
                    .any(|(name, value)| *name == std::ffi::OsStr::new(variable) && value.is_none()),
                "{variable} is not removed from git's environment"
            );
        }
    }

    #[test]
    fn a_stable_bundle_needs_the_tag_of_the_workspace_version() {
        let root = root_with_version("9.8.7");
        let out = freminal_common::test_temp::tempdir().unwrap();
        let stable = |tag: Option<&str>| SiteDataArgs {
            channel: Channel::Stable,
            tag: tag.map(str::to_owned),
            ..args(out.path())
        };

        let accepted = resolve_options(&stable(Some("v9.8.7")), root.path()).unwrap();
        assert_eq!(accepted.tag.as_deref(), Some("v9.8.7"));

        let wrong = resolve_options(&stable(Some("v9.8.6")), root.path()).unwrap_err();
        let message = wrong.to_string();
        assert!(
            message.contains("v9.8.7") && message.contains("v9.8.6"),
            "{message}"
        );

        let unprefixed = resolve_options(&stable(Some("9.8.7")), root.path()).unwrap_err();
        assert!(unprefixed.to_string().contains("v9.8.7"), "{unprefixed}");

        let missing = resolve_options(&stable(None), root.path()).unwrap_err();
        assert!(
            missing.to_string().contains("needs --tag v9.8.7"),
            "{missing}"
        );
    }

    #[test]
    fn a_nightly_bundle_takes_any_tag_or_none() {
        let root = root_with_version("9.8.7");
        let out = freminal_common::test_temp::tempdir().unwrap();

        for tag in [Some("nightly-20261214"), Some("v1.2.3"), None] {
            let nightly = SiteDataArgs {
                tag: tag.map(str::to_owned),
                ..args(out.path())
            };

            assert!(resolve_options(&nightly, root.path()).is_ok(), "{tag:?}");
        }
    }

    #[test]
    fn no_assets_json_without_an_assets_directory() {
        let root = root_with_version("1.0.0");
        let out = freminal_common::test_temp::tempdir().unwrap();
        let bundle = build_bundle(root.path(), &options()).unwrap();
        write_bundle(out.path(), &bundle).unwrap();

        assert!(!bundle.contains_key("assets.json"));
        assert!(!out.path().join("site-data/assets.json").exists());
        assert!(out.path().join("site-data/manifest.json").is_file());
    }

    #[test]
    fn assets_json_lists_the_release_files_sorted_with_checksums() {
        let root = root_with_version("1.0.0");
        let assets = freminal_common::test_temp::tempdir().unwrap();
        fs::write(assets.path().join("b.txt"), b"").unwrap();
        fs::write(assets.path().join("a.bin"), b"abc").unwrap();
        fs::write(assets.path().join("SHA256SUMS"), b"ignored").unwrap();
        fs::write(assets.path().join("site-data.tar.gz"), b"ignored").unwrap();
        fs::create_dir(assets.path().join("subdirectory")).unwrap();
        let options = Options {
            assets: Some(assets.path().to_path_buf()),
            tag: Some("v1.2.3".to_owned()),
            ..options()
        };

        let bundle = build_bundle(root.path(), &options).unwrap();

        // The SHA-256 test vectors for "abc" and the empty message (FIPS 180-4).
        assert_eq!(
            json(&bundle, "assets.json"),
            serde_json::json!([
                {
                    "name": "a.bin",
                    "size": 3,
                    "sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                    "url": "https://github.com/fredsystems/freminal/releases/download/v1.2.3/a.bin"
                },
                {
                    "name": "b.txt",
                    "size": 0,
                    "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                    "url": "https://github.com/fredsystems/freminal/releases/download/v1.2.3/b.txt"
                }
            ])
        );
    }

    #[test]
    fn an_asset_url_percent_encodes_the_tag_and_the_name_as_path_segments() {
        let assets = freminal_common::test_temp::tempdir().unwrap();
        // Only names every platform can create: Windows refuses `*` and `:` in
        // a file name, so the rest of the reserved set is covered by
        // `path_segment_keeps_pchar_and_escapes_everything_else`.
        for name in [
            "a b#c%d.txt",
            "é.bin",
            "plain-1.2.3_x~y.AppImage",
            "keep!$&'()+,;=@.txt",
        ] {
            fs::write(assets.path().join(name), b"x").unwrap();
        }

        let found = read_assets(assets.path(), "nightly 1/2").unwrap();

        let urls: BTreeMap<&str, &str> = found
            .iter()
            .map(|asset| (asset.name.as_str(), asset.url.as_str()))
            .collect();
        let base = "https://github.com/fredsystems/freminal/releases/download/nightly%201%2F2";
        assert_eq!(urls["a b#c%d.txt"], format!("{base}/a%20b%23c%25d.txt"));
        assert_eq!(urls["é.bin"], format!("{base}/%C3%A9.bin"));
        // Unreserved characters, sub-delimiters, `:` and `@` stay as written.
        assert_eq!(
            urls["plain-1.2.3_x~y.AppImage"],
            format!("{base}/plain-1.2.3_x~y.AppImage")
        );
        assert_eq!(
            urls["keep!$&'()+,;=@.txt"],
            format!("{base}/keep!$&'()+,;=@.txt")
        );
    }

    #[test]
    fn path_segment_keeps_pchar_and_escapes_everything_else() {
        assert_eq!(
            path_segment("keep!$&'()*+,;=:@-._~"),
            "keep!$&'()*+,;=:@-._~"
        );
        assert_eq!(path_segment("a/b?c#d e%f"), "a%2Fb%3Fc%23d%20e%25f");
        assert_eq!(path_segment("é"), "%C3%A9");
    }

    #[test]
    fn ordinary_release_names_and_tags_are_unchanged() {
        let assets = freminal_common::test_temp::tempdir().unwrap();
        fs::write(assets.path().join("freminal-0.13.2-linux-amd64.deb"), b"x").unwrap();

        let found = read_assets(assets.path(), "v0.13.2").unwrap();

        assert_eq!(
            found[0].url,
            "https://github.com/fredsystems/freminal/releases/download/v0.13.2/\
             freminal-0.13.2-linux-amd64.deb"
        );
    }

    #[test]
    fn assets_without_a_tag_is_an_error() {
        let assets = freminal_common::test_temp::tempdir().unwrap();
        let out = freminal_common::test_temp::tempdir().unwrap();
        let args = SiteDataArgs {
            tag: None,
            assets: Some(assets.path().to_path_buf()),
            ..args(out.path())
        };

        let error = run(&args).unwrap_err();

        assert!(
            error.to_string().contains("--assets needs --tag"),
            "{error}"
        );
        assert!(
            !out.path().join("site-data").exists(),
            "nothing is written when the arguments are rejected"
        );
    }

    #[test]
    fn json_has_sorted_keys_two_space_indent_and_a_trailing_newline() {
        let manifest = output::Manifest {
            schema_version: 1,
            channel: "stable".to_owned(),
            version: "1.0.0".to_owned(),
            tag: None,
            commit: "abc".to_owned(),
            commit_date: "2026-01-01T00:00:00+00:00".to_owned(),
        };

        let text = String::from_utf8(json_bytes(&manifest).unwrap()).unwrap();

        assert_eq!(
            text,
            "{\n  \"channel\": \"stable\",\n  \"commit\": \"abc\",\n  \
             \"commit_date\": \"2026-01-01T00:00:00+00:00\",\n  \"schema_version\": 1,\n  \
             \"tag\": null,\n  \"version\": \"1.0.0\"\n}\n"
        );
    }

    #[test]
    fn nested_objects_are_sorted_too() {
        let value: Value =
            serde_json::from_str(r#"{"b":[{"z":1,"a":2}],"a":{"y":1,"x":2}}"#).unwrap();

        let text = serde_json::to_string(&sort_keys(value)).unwrap();

        assert_eq!(text, r#"{"a":{"x":2,"y":1},"b":[{"a":2,"z":1}]}"#);
    }

    #[test]
    fn config_option_type_field_is_named_type() {
        let option = output::ConfigOption {
            key: "size".to_owned(),
            kind: "float".to_owned(),
            default: Some("12.0".to_owned()),
            description: String::new(),
            values: Vec::new(),
            deprecated: false,
            settings: Vec::new(),
            home_manager: None,
            since: "0.1.0".to_owned(),
        };

        let value = serde_json::to_value(&option).unwrap();

        assert_eq!(value["type"], "float");
        assert!(value.get("kind").is_none());
    }

    #[test]
    fn two_runs_give_identical_files_and_tarball() {
        let first = freminal_common::test_temp::tempdir().unwrap();
        let second = freminal_common::test_temp::tempdir().unwrap();

        // `run` against the real workspace root, with the commit named so
        // that git is never asked.
        run(&args(first.path())).unwrap();
        run(&args(second.path())).unwrap();

        assert_eq!(
            fs::read(first.path().join("site-data.tar.gz")).unwrap(),
            fs::read(second.path().join("site-data.tar.gz")).unwrap()
        );
        let tree = read_tree(&first.path().join("site-data"));
        assert!(tree.contains_key("manifest.json"));
        assert_eq!(tree, read_tree(&second.path().join("site-data")));
    }

    #[test]
    fn a_second_run_replaces_stale_files() {
        let out = freminal_common::test_temp::tempdir().unwrap();
        run(&args(out.path())).unwrap();
        fs::write(out.path().join("site-data/stale.json"), b"old").unwrap();

        run(&args(out.path())).unwrap();

        assert!(!out.path().join("site-data/stale.json").exists());
        assert!(out.path().join("site-data/manifest.json").is_file());
    }

    #[test]
    fn the_tarball_is_sorted_and_has_fixed_metadata() {
        let mut bundle = Bundle::new();
        bundle.insert("manifest.json".to_owned(), b"{}\n".to_vec());
        bundle.insert("vt/concepts/b.md".to_owned(), b"b".to_vec());
        bundle.insert("vt/concepts/a.md".to_owned(), b"a".to_vec());
        bundle.insert("assets.json".to_owned(), b"[]\n".to_vec());

        let bytes = tarball_bytes(&bundle).unwrap();

        // Gzip header: magic, deflate, no flags (so no file name), zero mtime,
        // then the extra-flags byte and the fixed OS byte.
        assert_eq!(&bytes[..4], [0x1f, 0x8b, 0x08, 0x00]);
        assert_eq!(&bytes[4..8], [0, 0, 0, 0], "gzip mtime");
        assert_eq!(bytes[9], GZIP_OS_UNIX);

        let mut archive = tar::Archive::new(GzDecoder::new(bytes.as_slice()));
        let mut seen = Vec::new();
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let header = entry.header();
            let is_directory = header.entry_type() == tar::EntryType::Directory;
            assert_eq!(header.mtime().unwrap(), 0);
            assert_eq!(header.uid().unwrap(), 0);
            assert_eq!(header.gid().unwrap(), 0);
            assert_eq!(header.username().unwrap(), Some(""));
            assert_eq!(header.groupname().unwrap(), Some(""));
            assert_eq!(
                header.mode().unwrap(),
                if is_directory { 0o755 } else { 0o644 }
            );
            let path = entry.path().unwrap().to_string_lossy().into_owned();
            let mut contents = Vec::new();
            entry.read_to_end(&mut contents).unwrap();
            seen.push((path, contents));
        }

        assert_eq!(
            seen,
            [
                ("site-data/".to_owned(), vec![]),
                ("site-data/assets.json".to_owned(), b"[]\n".to_vec()),
                ("site-data/manifest.json".to_owned(), b"{}\n".to_vec()),
                ("site-data/vt/".to_owned(), vec![]),
                ("site-data/vt/concepts/".to_owned(), vec![]),
                ("site-data/vt/concepts/a.md".to_owned(), b"a".to_vec()),
                ("site-data/vt/concepts/b.md".to_owned(), b"b".to_vec()),
            ]
        );
    }

    #[test]
    fn channel_names_match_the_command_line_values() {
        for channel in Channel::value_variants() {
            let possible = channel.to_possible_value().unwrap();
            assert_eq!(possible.get_name(), channel.as_str());
        }
        assert_eq!(Channel::Stable.as_str(), "stable");
        assert_eq!(Channel::Nightly.as_str(), "nightly");
    }
}
