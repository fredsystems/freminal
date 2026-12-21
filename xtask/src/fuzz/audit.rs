// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `cargo xtask fuzz-audit <base>`: which fuzz targets reach the code a change
//! touched, and which host capabilities each target keeps closed.
//!
//! An advisory report for a release gate. For the `.rs` files that differ
//! between `<base>` and `HEAD` under the parser, handler, buffer and protocol
//! paths, it lists the fuzz targets whose sources import the owning crate, and
//! for every target the `HostCapabilities` values set to a closed variant (a
//! closed gate hides the code behind it from that target). Reading the output
//! and asking whether a changed file is *reachable* is the reviewer's job; this
//! module only gathers the facts. It always exits 0 unless git or the files
//! cannot be read.
//!
//! Everything but the git call and the file reads is a pure function over
//! strings.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    path::Path,
};

use clap::Args;
use color_eyre::{eyre::Context, Result};
use duct::cmd;

use super::FuzzContext;

/// Arguments of `cargo xtask fuzz-audit`.
#[derive(Clone, Debug, Args)]
pub struct FuzzAuditArgs {
    /// The revision to compare against (a tag, branch or commit, e.g. `v0.13.2`
    /// or `main`).
    #[arg(value_name = "BASE")]
    pub base: String,

    /// The revision that holds the change.
    #[arg(long, default_value = "HEAD", value_name = "REV")]
    pub head: String,
}

/// A workspace crate whose changes the audit tracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Crate {
    TerminalEmulator,
    Buffer,
    Common,
}

impl Crate {
    /// The identifier a Rust source names the crate by.
    const fn ident(self) -> &'static str {
        match self {
            Self::TerminalEmulator => "freminal_terminal_emulator",
            Self::Buffer => "freminal_buffer",
            Self::Common => "freminal_common",
        }
    }

    const ALL: [Self; 3] = [Self::TerminalEmulator, Self::Buffer, Self::Common];
}

/// The crate a changed path belongs to, or `None` when the audit ignores it:
/// only `.rs` files under the parser and handler (`freminal-terminal-emulator`),
/// the buffer, and the protocol types (`freminal-common`'s `buffer_states`).
fn classify_path(path: &str) -> Option<Crate> {
    if Path::new(path).extension().is_none_or(|ext| ext != "rs") {
        return None;
    }
    if path.starts_with("freminal-terminal-emulator/src/") {
        Some(Crate::TerminalEmulator)
    } else if path.starts_with("freminal-buffer/src/") {
        Some(Crate::Buffer)
    } else if path.starts_with("freminal-common/src/buffer_states/") {
        Some(Crate::Common)
    } else {
        None
    }
}

/// The crates `source` names (as an identifier, not as part of a longer one).
fn imported_crates(source: &str) -> BTreeSet<Crate> {
    let words: BTreeSet<&str> = source
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .collect();
    Crate::ALL
        .into_iter()
        .filter(|krate| words.contains(krate.ident()))
        .collect()
}

/// The first identifier of every `freminal_fuzz::<item>` path in `source`,
/// including each top-level item of `freminal_fuzz::{a, b::c}` (`a` and `b`).
fn fuzz_crate_items(source: &str) -> BTreeSet<String> {
    const PREFIX: &str = "freminal_fuzz::";
    let mut items = BTreeSet::new();
    for (at, _) in source.match_indices(PREFIX) {
        let before_is_ident = source[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if before_is_ident {
            continue;
        }
        let rest = &source[at + PREFIX.len()..];
        if let Some(group) = rest.strip_prefix('{') {
            for item in split_group(group) {
                let name: String = item
                    .trim()
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    items.insert(name);
                }
            }
        } else {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                items.insert(name);
            }
        }
    }
    items
}

/// The top-level, comma-separated items of a `use` group, up to its closing
/// brace (`group` starts just after the opening one).
fn split_group(group: &str) -> Vec<&str> {
    let mut items = Vec::new();
    let mut depth = 0_usize;
    let mut start = 0_usize;
    for (at, c) in group.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth == 0 => {
                items.push(&group[start..at]);
                return items;
            }
            '}' => depth -= 1,
            ',' if depth == 0 => {
                items.push(&group[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    items.push(&group[start..]);
    items
}

/// What a name in `fuzz/src/` is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModuleKind {
    /// `fuzz/src/<name>.rs`.
    File,
    /// `fuzz/src/<name>/`.
    Directory,
    /// Neither: the name is an item of `lib.rs` itself.
    LibItem,
}

/// Where a closed-variant name is set: `Type::Variant` at `file:line`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Gate {
    token: String,
    location: String,
}

/// Which owners of a closed variant count as a gate.
#[derive(Clone, Debug, PartialEq, Eq)]
enum GateFilter {
    /// Only these capability and policy types.
    Types(BTreeSet<String>),
    /// Every match: the capability types could not be read.
    AllMatches,
}

impl GateFilter {
    fn admits(&self, owner: &str) -> bool {
        match self {
            Self::Types(types) => types.contains(owner),
            Self::AllMatches => true,
        }
    }
}

/// The type names of every field of `pub struct HostCapabilities` and of the
/// structs it nests, read from the text of `host_capabilities.rs`, or `None`
/// when that struct is not there.
///
/// A struct body is the lines after `pub struct <Name> {` up to a line that is
/// `}`; a field is a `pub <name>: <Type>,` line. A nested struct's name is
/// included (its `CONSERVATIVE` constant is a gate), and so are its fields'
/// types. Doc comments and attributes are ignored.
fn capability_types(source: &str) -> Option<BTreeSet<String>> {
    let mut structs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(name) = trimmed
            .strip_prefix("pub struct ")
            .and_then(|rest| rest.strip_suffix('{'))
        {
            let name = name.trim().to_owned();
            structs.entry(name.clone()).or_default();
            current = Some(name);
        } else if trimmed == "}" {
            current = None;
        } else if let (Some(name), Some(field)) = (&current, trimmed.strip_prefix("pub ")) {
            if let Some((_, ty)) = field.split_once(':') {
                let idents = ty
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .filter(|word| !word.is_empty())
                    .map(str::to_owned);
                structs.entry(name.clone()).or_default().extend(idents);
            }
        }
    }
    if !structs.contains_key("HostCapabilities") {
        return None;
    }
    let mut found = BTreeSet::new();
    let mut work = vec!["HostCapabilities".to_owned()];
    while let Some(name) = work.pop() {
        let Some(fields) = structs.get(&name) else {
            continue;
        };
        for ty in fields {
            if found.insert(ty.clone()) {
                work.push(ty.clone());
            }
        }
    }
    Some(found)
}

/// The variants that mean "this host capability is closed".
const CLOSED_VARIANTS: [&str; 6] = [
    "Refused",
    "Off",
    "Denied",
    "Unavailable",
    "TextOnly",
    "CONSERVATIVE",
];

/// Where the code of `line` ends and the net braces it opens, both read the way
/// a compiler reads a line: a `//` inside a string literal (a URL, say) starts
/// no comment, a `\"` does not end a string, and a brace inside a string or a
/// character literal opens nothing. Block comments and raw strings are not
/// understood.
fn read_line(line: &str) -> (usize, i32) {
    let bytes = line.as_bytes();
    let mut index = 0;
    let mut depth = 0_i32;
    let mut in_string = false;
    while let Some(&byte) = bytes.get(index) {
        if in_string {
            match byte {
                b'\\' => index += 1,
                b'"' => in_string = false,
                _ => {}
            }
        } else {
            match byte {
                b'"' => in_string = true,
                b'/' if bytes.get(index + 1) == Some(&b'/') => return (index, depth),
                b'{' => depth += 1,
                b'}' => depth -= 1,
                // A character literal (`'"'`, `'{'`, `'\\''`), not a lifetime.
                b'\'' => match (bytes.get(index + 1), bytes.get(index + 2)) {
                    (Some(b'\\'), _) => index += 3,
                    (Some(_), Some(b'\'')) => index += 2,
                    _ => {}
                },
                _ => {}
            }
        }
        index += 1;
    }
    (line.len(), depth)
}

/// The module a `#[cfg(test)]` line applies to, when the next code line opens
/// one: `Some(true)` for `mod name {` (skip to its closing brace) and
/// `Some(false)` for `mod name;` (skip that line only).
fn test_module(line: &str) -> Option<bool> {
    let rest = line.trim();
    let rest = rest
        .strip_prefix("pub")
        .map_or(rest, |after| {
            after.trim_start().strip_prefix('(').map_or(after, |inner| {
                inner.split_once(')').map_or(after, |(_, tail)| tail)
            })
        })
        .trim_start();
    let rest = rest.strip_prefix("mod ")?;
    let name: String = rest
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    let after = rest.trim_start().get(name.len()..)?.trim_start();
    if name.is_empty() {
        None
    } else if after.starts_with('{') {
        Some(true)
    } else {
        after.starts_with(';').then_some(false)
    }
}

/// Every `<Ident>::<closed variant>` in `source`, with the 1-based line.
///
/// Comment lines and trailing `//` comments are not read. A `#[cfg(test)]`
/// that is followed by `mod name { ... }` (or `mod name;`) skips that module
/// and no more: any other item it marks is read, so a test-only method early
/// in a file hides nothing after it.
fn closed_gates(file: &str, source: &str, filter: &GateFilter) -> Vec<Gate> {
    let mut gates = Vec::new();
    let mut after_cfg_test = false;
    // Braces still open in a test module being skipped.
    let mut skipping: Option<i32> = None;
    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        let (end, delta) = read_line(line);
        if let Some(open) = skipping {
            let open = open + delta;
            skipping = (open > 0).then_some(open);
            continue;
        }
        if trimmed == "#[cfg(test)]" {
            after_cfg_test = true;
            continue;
        }
        if after_cfg_test
            && (trimmed.is_empty() || trimmed.starts_with("#[") || trimmed.starts_with("//"))
        {
            continue;
        }
        if after_cfg_test {
            after_cfg_test = false;
            match test_module(trimmed) {
                Some(true) => {
                    skipping = (delta > 0).then_some(delta);
                    continue;
                }
                Some(false) => continue,
                None => {}
            }
        }
        let code = &line[..end];
        if trimmed.starts_with("//") {
            continue;
        }
        for (at, _) in code.match_indices("::") {
            let after = &code[at + 2..];
            let variant: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !CLOSED_VARIANTS.contains(&variant.as_str()) {
                continue;
            }
            let owner: String = code[..at]
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            if owner.is_empty() || !filter.admits(&owner) {
                continue;
            }
            gates.push(Gate {
                token: format!("{owner}::{variant}"),
                location: format!("{file}:{}", index + 1),
            });
        }
    }
    gates
}

/// The facts about one fuzz target.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TargetFacts {
    name: String,
    crates: BTreeSet<Crate>,
    gates: Vec<Gate>,
}

/// Facts from a target's source files (`(path, text)` pairs, paths relative to
/// `fuzz/`).
fn analyse_target(name: &str, sources: &[(String, String)], filter: &GateFilter) -> TargetFacts {
    let mut facts = TargetFacts {
        name: name.to_owned(),
        ..TargetFacts::default()
    };
    for (path, text) in sources {
        facts.crates.extend(imported_crates(text));
        facts.gates.extend(closed_gates(path, text, filter));
    }
    facts
}

/// How a target reaches a changed file's crate.
fn reach(facts: &TargetFacts, krate: Crate) -> Option<String> {
    if facts.crates.contains(&krate) {
        return Some(facts.name.clone());
    }
    let through_emulator = matches!(krate, Crate::Buffer | Crate::Common)
        && facts.crates.contains(&Crate::TerminalEmulator);
    through_emulator.then(|| format!("{} (via {})", facts.name, Crate::TerminalEmulator.ident()))
}

/// The crate directory name a changed file lives in.
const fn crate_label(krate: Crate) -> &'static str {
    match krate {
        Crate::TerminalEmulator => "freminal-terminal-emulator",
        Crate::Buffer => "freminal-buffer",
        Crate::Common => "freminal-common",
    }
}

/// The markdown report.
fn render_report(
    base: &str,
    head: &str,
    changed: &[String],
    targets: &[TargetFacts],
    filter: &GateFilter,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "## Fuzz audit: `{base}...{head}`\n");

    let relevant: Vec<(&str, Crate)> = changed
        .iter()
        .filter_map(|path| classify_path(path).map(|krate| (path.as_str(), krate)))
        .collect();
    out.push_str("### Changed files\n\n");
    if relevant.is_empty() {
        out.push_str(
            "No changed `.rs` file under `freminal-terminal-emulator/src/`, \
             `freminal-buffer/src/` or `freminal-common/src/buffer_states/`.\n",
        );
    } else {
        out.push_str("| File | Crate | Fuzz targets that reach it |\n");
        out.push_str("| ---- | ----- | -------------------------- |\n");
        for (path, krate) in &relevant {
            let reaching: Vec<String> = targets
                .iter()
                .filter_map(|facts| reach(facts, *krate))
                .collect();
            let cell = if reaching.is_empty() {
                "none".to_owned()
            } else {
                reaching.join(", ")
            };
            let _ = writeln!(out, "| `{path}` | {} | {cell} |", crate_label(*krate));
        }
    }

    out.push_str("\n### Closed gates\n\n");
    if *filter == GateFilter::AllMatches {
        out.push_str(
            "Note: `freminal-common/src/host_capabilities.rs` could not be read or \
             parsed, so every `<Type>::<closed variant>` match is listed, including \
             values that are not capabilities.\n\n",
        );
    }
    let gated: Vec<&TargetFacts> = targets.iter().filter(|t| !t.gates.is_empty()).collect();
    if gated.is_empty() {
        out.push_str("No target sets a closed capability.\n");
    } else {
        out.push_str("| Target | Gate | Location |\n");
        out.push_str("| ------ | ---- | -------- |\n");
        for facts in gated {
            for gate in &facts.gates {
                let _ = writeln!(
                    out,
                    "| {} | `{}` | `{}` |",
                    facts.name, gate.token, gate.location
                );
            }
        }
    }

    out.push_str(
        "\nAdvisory only: nothing here fails the run. For each changed file, ask \
         whether a target that imports its crate can actually reach the changed \
         code through the gates above; see \
         `.opencode/skills/freminal-fuzz-coverage/SKILL.md`.\n",
    );
    out
}

/// The module names of `fuzz/src/` that `items` resolve to, and whether any
/// item is a `lib.rs` item.
fn resolve_modules(
    items: &BTreeSet<String>,
    kind_of: impl Fn(&str) -> ModuleKind,
) -> (BTreeMap<String, ModuleKind>, bool) {
    let mut modules = BTreeMap::new();
    let mut uses_lib = false;
    for item in items {
        match kind_of(item) {
            ModuleKind::LibItem => uses_lib = true,
            kind => {
                modules.insert(item.clone(), kind);
            }
        }
    }
    (modules, uses_lib)
}

/// Every `.rs` file under `dir`, recursively, as `(path relative to base, text)`.
fn read_rs_files(base: &Path, dir: &Path, out: &mut Vec<(String, String)>) -> Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .wrap_err_with(|| format!("failed to read {}", dir.display()))?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            read_rs_files(base, &path, out)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let text = fs::read_to_string(&path)
                .wrap_err_with(|| format!("failed to read {}", path.display()))?;
            let rel = path.strip_prefix(base).unwrap_or(&path);
            out.push((rel.display().to_string(), text));
        }
    }
    Ok(())
}

/// The source files of `target`: its `fuzz_targets/<t>.rs`, every module of
/// `fuzz/src/` it names through `freminal_fuzz::`, and `lib.rs` when it uses an
/// item defined there.
fn target_sources(fuzz_dir: &Path, target: &str) -> Result<Vec<(String, String)>> {
    let target_path = fuzz_dir.join("fuzz_targets").join(format!("{target}.rs"));
    let text = fs::read_to_string(&target_path)
        .wrap_err_with(|| format!("failed to read {}", target_path.display()))?;
    let src = fuzz_dir.join("src");
    let (modules, uses_lib) = resolve_modules(&fuzz_crate_items(&text), |name| {
        if src.join(format!("{name}.rs")).is_file() {
            ModuleKind::File
        } else if src.join(name).is_dir() {
            ModuleKind::Directory
        } else {
            ModuleKind::LibItem
        }
    });
    let mut sources = vec![(format!("fuzz_targets/{target}.rs"), text)];
    if uses_lib {
        let lib = src.join("lib.rs");
        let text = fs::read_to_string(&lib)
            .wrap_err_with(|| format!("failed to read {}", lib.display()))?;
        sources.push(("src/lib.rs".to_owned(), text));
    }
    for (name, kind) in modules {
        match kind {
            ModuleKind::File => {
                let path = src.join(format!("{name}.rs"));
                let text = fs::read_to_string(&path)
                    .wrap_err_with(|| format!("failed to read {}", path.display()))?;
                sources.push((format!("src/{name}.rs"), text));
            }
            ModuleKind::Directory => read_rs_files(fuzz_dir, &src.join(&name), &mut sources)?,
            ModuleKind::LibItem => {}
        }
    }
    Ok(sources)
}

/// `cargo xtask fuzz-audit <base>`
pub fn fuzz_audit(args: &FuzzAuditArgs) -> Result<()> {
    let ctx = FuzzContext::discover()?;
    let range = format!("{}...{}", args.base, args.head);
    let diff = cmd!("git", "diff", "--name-only", &range)
        .dir(&ctx.root)
        .read()
        .wrap_err_with(|| format!("`git diff --name-only {range}` failed"))?;
    let changed: Vec<String> = diff.lines().map(str::to_owned).collect();
    let filter = fs::read_to_string(
        ctx.root
            .join("freminal-common")
            .join("src")
            .join("host_capabilities.rs"),
    )
    .ok()
    .and_then(|text| capability_types(&text))
    .map_or(GateFilter::AllMatches, GateFilter::Types);
    let fuzz_dir = ctx.root.join("fuzz");
    let mut targets = Vec::new();
    for name in &ctx.targets {
        let sources = target_sources(&fuzz_dir, name)?;
        targets.push(analyse_target(name, &sources, &filter));
    }
    println!(
        "{}",
        render_report(&args.base, &args.head, &changed, &targets, &filter)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(text: &str) -> Vec<String> {
        fuzz_crate_items(text).into_iter().collect()
    }

    #[test]
    fn only_rust_files_under_the_tracked_paths_are_classified() {
        assert_eq!(
            classify_path("freminal-terminal-emulator/src/ansi_components/osc.rs"),
            Some(Crate::TerminalEmulator)
        );
        assert_eq!(
            classify_path("freminal-buffer/src/buffer.rs"),
            Some(Crate::Buffer)
        );
        assert_eq!(
            classify_path("freminal-common/src/buffer_states/consent.rs"),
            Some(Crate::Common)
        );
        for ignored in [
            "freminal-common/src/config.rs",
            "freminal-buffer/Cargo.toml",
            "freminal-terminal-emulator/tests/file_transfer.rs",
            "freminal/src/gui/mod.rs",
            "fuzz/src/lib.rs",
        ] {
            assert_eq!(classify_path(ignored), None, "{ignored}");
        }
    }

    #[test]
    fn a_crate_is_imported_by_its_whole_identifier_only() {
        let found = imported_crates(
            "use freminal_terminal_emulator::x;\nuse freminal_common_extra::y;\nfreminal_buffer::z();",
        );
        assert_eq!(
            found.into_iter().collect::<Vec<_>>(),
            vec![Crate::TerminalEmulator, Crate::Buffer]
        );
        assert!(imported_crates("fn main() {}").is_empty());
    }

    #[test]
    fn module_references_come_from_paths_and_groups() {
        assert_eq!(
            items("use freminal_fuzz::kitty_clipboard_session::{Session, decode_input};"),
            vec!["kitty_clipboard_session"]
        );
        assert_eq!(
            items("use freminal_fuzz::{check_reply_bytes, host_media::Fixture, grid_size};"),
            vec!["check_reply_bytes", "grid_size", "host_media"]
        );
        assert_eq!(
            items("let n = freminal_fuzz::split_chunks(1, 1, b\"\");"),
            vec!["split_chunks"]
        );
        assert_eq!(
            items("use not_freminal_fuzz::x; use freminal_common::y;"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn names_resolve_to_files_directories_or_lib_items() {
        let wanted: BTreeSet<String> = ["a", "b", "c"].map(str::to_owned).into();
        let (modules, lib) = resolve_modules(&wanted, |name| match name {
            "a" => ModuleKind::File,
            "b" => ModuleKind::Directory,
            _ => ModuleKind::LibItem,
        });
        assert_eq!(modules.len(), 2);
        assert_eq!(modules.get("b"), Some(&ModuleKind::Directory));
        assert!(lib);
    }

    #[test]
    fn a_test_only_method_early_in_a_file_hides_no_later_gate() {
        let source = "\
impl Session {
    #[cfg(test)]
    fn ledger(&self) -> &Ledger { &self.ledger }

    fn later() -> Policy { Policy::Refused }
}
#[cfg(test)]
mod tests {
    fn t() {
        let _ = Policy::Off;
    }
}
fn after() -> Policy { Policy::Denied }
";
        let gates = closed_gates("t.rs", source, &GateFilter::AllMatches);
        let tokens: Vec<_> = gates
            .iter()
            .map(|gate| (gate.token.as_str(), gate.location.as_str()))
            .collect();
        assert_eq!(
            tokens,
            [("Policy::Refused", "t.rs:5"), ("Policy::Denied", "t.rs:13")]
        );
    }

    #[test]
    fn a_gate_inside_a_test_module_is_not_reported_however_the_module_is_spelled() {
        let source = "\
#[cfg(test)]
pub(super) mod one {
    fn t() { let _ = A::Refused; }
}
#[cfg(test)]
#[allow(unused)]
mod two { fn t() { let _ = B::Off; } }
#[cfg(test)]
mod three;
fn real() -> C { C::Refused }
";
        let gates = closed_gates("t.rs", source, &GateFilter::AllMatches);
        assert_eq!(gates.len(), 1, "{gates:?}");
        assert_eq!(gates[0].token, "C::Refused");
    }

    #[test]
    fn a_double_slash_inside_a_string_is_not_a_comment() {
        assert_eq!(read_line("let u = \"https://x\"; // note"), (21, 0));
        assert_eq!(read_line("a // b"), (2, 0));
        assert_eq!(read_line(r#"let q = "a \" // not a comment"; x"#).0, 34);
        assert_eq!(read_line("let c = '\"'; // tail"), (13, 0));
        assert_eq!(read_line("fn f() { let s = \"}\"; {"), (23, 2));
        let source = "let url = \"https://x\"; let _ = Gate::Refused;\n";
        let gates = closed_gates("t.rs", source, &GateFilter::AllMatches);
        assert_eq!(gates.len(), 1, "{gates:?}");
    }

    #[test]
    fn closed_gates_are_found_with_their_line_and_comments_are_skipped() {
        let source = "\
const X: HostCapabilities = HostCapabilities {
    kitty_file_transmission: KittyFileTransmission::Refused,
    // clipboard_read: ClipboardRead::Denied,
    clipboard_read: ClipboardRead::Allowed, // was ClipboardRead::Off
    kitty_clipboard: KittyClipboardSupport::CONSERVATIVE,
    mime: ClipboardMimeSupport::AnyMime,
};
#[cfg(test)]
mod tests { fn t() { let _ = Foo::Off; } }
";
        let gates = closed_gates("t.rs", source, &GateFilter::AllMatches);
        assert_eq!(
            gates,
            vec![
                Gate {
                    token: "KittyFileTransmission::Refused".to_owned(),
                    location: "t.rs:2".to_owned()
                },
                Gate {
                    token: "KittyClipboardSupport::CONSERVATIVE".to_owned(),
                    location: "t.rs:5".to_owned()
                },
            ]
        );
    }

    #[test]
    fn buffer_and_common_are_reached_through_the_emulator() {
        let facts = analyse_target(
            "terminal_state",
            &[(
                "fuzz_targets/terminal_state.rs".to_owned(),
                "use freminal_terminal_emulator::x;".to_owned(),
            )],
            &GateFilter::AllMatches,
        );
        assert_eq!(
            reach(&facts, Crate::TerminalEmulator).as_deref(),
            Some("terminal_state")
        );
        assert_eq!(
            reach(&facts, Crate::Buffer).as_deref(),
            Some("terminal_state (via freminal_terminal_emulator)")
        );
        let direct = analyse_target(
            "compact_row",
            &[("a.rs".to_owned(), "use freminal_buffer::Row;".to_owned())],
            &GateFilter::AllMatches,
        );
        assert_eq!(
            reach(&direct, Crate::Buffer).as_deref(),
            Some("compact_row")
        );
        assert_eq!(reach(&direct, Crate::TerminalEmulator), None);
    }

    #[test]
    fn the_report_lists_reach_gates_and_the_advisory_line() {
        let targets = vec![analyse_target(
            "terminal_state",
            &[(
                "fuzz_targets/terminal_state.rs".to_owned(),
                "use freminal_terminal_emulator::x;\nlet c = ClipboardRead::Denied;\nlet d = ConsentChoice::Denied;".to_owned(),
            )],
            &only(&["ClipboardRead"]),
        )];
        let changed = vec![
            "freminal-buffer/src/row.rs".to_owned(),
            "README.md".to_owned(),
        ];
        let report = render_report("v1", "HEAD", &changed, &targets, &only(&["ClipboardRead"]));
        assert!(report.contains("`v1...HEAD`"), "{report}");
        assert!(
            report.contains(
                "| `freminal-buffer/src/row.rs` | freminal-buffer | terminal_state (via freminal_terminal_emulator) |"
            ),
            "{report}"
        );
        assert!(!report.contains("README.md"), "{report}");
        assert!(
            report.contains(
                "| terminal_state | `ClipboardRead::Denied` | `fuzz_targets/terminal_state.rs:2` |"
            ),
            "{report}"
        );
        assert!(!report.contains("ConsentChoice"), "{report}");
        assert!(!report.contains("could not be read"), "{report}");
        assert!(report.contains("Advisory only"), "{report}");
        assert!(report.contains("freminal-fuzz-coverage"), "{report}");
    }

    #[test]
    fn an_unreached_file_says_none_and_no_changes_are_stated() {
        let targets = vec![analyse_target(
            "base64",
            &[("a.rs".to_owned(), String::new())],
            &GateFilter::AllMatches,
        )];
        let report = render_report(
            "main",
            "HEAD",
            &["freminal-common/src/buffer_states/consent.rs".to_owned()],
            &targets,
            &GateFilter::AllMatches,
        );
        assert!(report.contains("| none |"), "{report}");
        assert!(
            report.contains("No target sets a closed capability."),
            "{report}"
        );
        let empty = render_report(
            "main",
            "HEAD",
            &["docs/x.md".to_owned()],
            &targets,
            &GateFilter::AllMatches,
        );
        assert!(empty.contains("No changed `.rs` file"), "{empty}");
    }

    fn only(types: &[&str]) -> GateFilter {
        GateFilter::Types(types.iter().map(|t| (*t).to_owned()).collect())
    }

    const CAPABILITIES: &str = "\
/// Doc comment.
#[derive(Debug)]
pub struct HostCapabilities {
    /// Doc.
    pub osc99: Osc99Support,
    pub kitty_file_transmission: KittyFileTransmission,
    pub kitty_clipboard: KittyClipboardSupport,
}

pub struct KittyClipboardSupport {
    pub read_policy: KittyClipboardReadPolicy,
    pub primary: PrimarySelection,
}

pub struct Unrelated {
    pub other: NotACapability,
}

pub enum KittyFileTransmission {
    Refused,
}
";

    #[test]
    fn capability_types_follow_the_fields_of_the_nested_structs() {
        let types = capability_types(CAPABILITIES).unwrap_or_default();
        for expected in [
            "Osc99Support",
            "KittyFileTransmission",
            "KittyClipboardSupport",
            "KittyClipboardReadPolicy",
            "PrimarySelection",
        ] {
            assert!(types.contains(expected), "{expected} in {types:?}");
        }
        assert!(!types.contains("NotACapability"), "{types:?}");
        assert!(!types.contains("HostCapabilities"), "{types:?}");
        assert_eq!(capability_types("pub struct Other {\n}\n"), None);
    }

    #[test]
    fn a_type_filter_drops_values_that_are_not_capabilities() {
        let source = "\
let a = ConsentChoice::Denied;
let b = KittyClipboardReadPolicy::Off;
let c = KittyClipboardSupport::CONSERVATIVE;
";
        let types = capability_types(CAPABILITIES).unwrap_or_default();
        let gates = closed_gates("t.rs", source, &GateFilter::Types(types));
        let tokens: Vec<&str> = gates.iter().map(|g| g.token.as_str()).collect();
        assert_eq!(
            tokens,
            vec![
                "KittyClipboardReadPolicy::Off",
                "KittyClipboardSupport::CONSERVATIVE"
            ]
        );
    }

    #[test]
    fn the_fallback_lists_every_match_and_says_so() {
        let targets = vec![analyse_target(
            "t",
            &[(
                "a.rs".to_owned(),
                "let a = ConsentChoice::Denied;".to_owned(),
            )],
            &GateFilter::AllMatches,
        )];
        let report = render_report("a", "b", &[], &targets, &GateFilter::AllMatches);
        assert!(report.contains("could not be read or parsed"), "{report}");
        assert!(report.contains("ConsentChoice::Denied"), "{report}");
    }
}
