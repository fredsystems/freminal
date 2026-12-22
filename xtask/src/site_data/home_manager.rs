// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which configuration sections and options the Home Manager module sets.
//!
//! The module (`nix/home-manager-module.nix`) is written by hand. This reads
//! it at compile time and recovers, for each section, either the keys it
//! passes through (`inherit (s.font) family size;`) or that it passes the whole
//! section (`keybindingsSection = s.keybindings;`), so the configuration
//! reference can name the Home Manager option for each setting.
//!
//! The reading is strict. The module must bind `cfg` and `s` the way this
//! expects, and every use of `s.<name>` must be one of the two recognised forms;
//! anything else is an error that names the line, so a change to the module's
//! shape cannot silently drop options from the reference.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use color_eyre::{eyre::bail, Result};
use regex::Regex;

/// The text of the Home Manager module, read when xtask is compiled so that
/// building from any root needs no `nix/` directory.
const MODULE_TEXT: &str = include_str!("../../../nix/home-manager-module.nix");

/// The Home Manager option every setting lives under.
const OPTION_PREFIX: &str = "programs.freminal.settings";

/// An identifier as the module writes one.
const IDENTIFIER: &str = r"[A-Za-z_][A-Za-z0-9_]*";

/// How the module passes one section on to the configuration file.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum PassedThrough {
    /// Only these keys of the section.
    Keys(BTreeSet<String>),
    /// The whole section as one value.
    Whole,
}

/// What the Home Manager module passes through, by section name.
#[derive(Debug, Default)]
pub(super) struct HomeManagerModule {
    /// Each section the module passes through, and how.
    sections: BTreeMap<String, PassedThrough>,
}

impl HomeManagerModule {
    /// Every section the module passes through, in name order.
    pub(super) fn sections(&self) -> impl Iterator<Item = (&str, &PassedThrough)> {
        self.sections
            .iter()
            .map(|(name, passed)| (name.as_str(), passed))
    }

    /// The Home Manager option for `section` as a whole, when the module
    /// passes the section through at all.
    pub(super) fn section_option(&self, section: &str) -> Option<String> {
        self.sections
            .contains_key(section)
            .then(|| format!("{OPTION_PREFIX}.{section}"))
    }

    /// The Home Manager option for `key` of `section`, when the module passes
    /// that key through by name.
    pub(super) fn key_option(&self, section: &str, key: &str) -> Option<String> {
        match self.sections.get(section) {
            Some(PassedThrough::Keys(keys)) if keys.contains(key) => {
                Some(format!("{OPTION_PREFIX}.{section}.{key}"))
            }
            _ => None,
        }
    }
}

/// The real module, read from `nix/home-manager-module.nix`.
pub(super) fn real_module() -> Result<HomeManagerModule> {
    parse(MODULE_TEXT)
}

/// The line number (from 1) of byte `offset` in `text`.
fn line_number(text: &str, offset: usize) -> usize {
    text[..offset].matches('\n').count() + 1
}

/// The text of line `number` (from 1) of `text`, trimmed.
fn line_text(text: &str, number: usize) -> &str {
    text.lines().nth(number - 1).unwrap_or_default().trim()
}

/// Read what the module text `text` passes through.
pub(super) fn parse(text: &str) -> Result<HomeManagerModule> {
    // Comments go first, line by line, so line numbers stay those of the file.
    let stripped = text
        .lines()
        .map(|line| line.find('#').map_or(line, |at| &line[..at]))
        .collect::<Vec<_>>()
        .join("\n");

    let settings_binding = Regex::new(r"(?m)^\s*s\s*=\s*cfg\.settings\s*;")?;
    let cfg_binding = Regex::new(r"(?m)^\s*cfg\s*=\s*config\.programs\.freminal\s*;")?;
    if !cfg_binding.is_match(&stripped) {
        bail!("the Home Manager module has no `cfg = config.programs.freminal;` binding");
    }
    if !settings_binding.is_match(&stripped) {
        bail!("the Home Manager module has no `s = cfg.settings;` binding");
    }

    let inherit = Regex::new(&format!(r"inherit\s*\(\s*s\.({IDENTIFIER})\s*\)([^;]*);"))?;
    let direct = Regex::new(&format!(r"\b{IDENTIFIER}\s*=\s*s\.({IDENTIFIER})\s*;"))?;
    let identifier = Regex::new(&format!(r"^{IDENTIFIER}$"))?;
    let mention = Regex::new(&format!(r"\bs\.({IDENTIFIER})"))?;

    let mut sections: BTreeMap<String, PassedThrough> = BTreeMap::new();
    let mut understood: Vec<Range<usize>> = Vec::new();

    for found in inherit.captures_iter(&stripped) {
        let (Some(whole), Some(section), Some(list)) = (found.get(0), found.get(1), found.get(2))
        else {
            continue;
        };
        let line = line_number(&stripped, whole.start());
        let mut keys = BTreeSet::new();
        for key in list.as_str().split_whitespace() {
            if !identifier.is_match(key) {
                bail!(
                    "the Home Manager module line {line} inherits `{key}` from `s.{}`, which is \
                     not a plain name",
                    section.as_str()
                );
            }
            if !keys.insert(key.to_owned()) {
                bail!(
                    "the Home Manager module line {line} inherits `{}.{key}` twice",
                    section.as_str()
                );
            }
        }
        if sections
            .insert(section.as_str().to_owned(), PassedThrough::Keys(keys))
            .is_some()
        {
            bail!(
                "the Home Manager module passes section `{}` through more than once (line {line})",
                section.as_str()
            );
        }
        understood.push(whole.range());
    }

    for found in direct.captures_iter(&stripped) {
        let (Some(whole), Some(section)) = (found.get(0), found.get(1)) else {
            continue;
        };
        let line = line_number(&stripped, whole.start());
        if sections
            .insert(section.as_str().to_owned(), PassedThrough::Whole)
            .is_some()
        {
            bail!(
                "the Home Manager module passes section `{}` through more than once (line {line})",
                section.as_str()
            );
        }
        understood.push(whole.range());
    }

    for found in mention.find_iter(&stripped) {
        if !understood
            .iter()
            .any(|range| range.start <= found.start() && found.end() <= range.end)
        {
            let line = line_number(&stripped, found.start());
            bail!(
                "the Home Manager module line {line} uses `{}` in a way this export does not \
                 understand: `{}`; use `inherit (s.<section>) <keys>;` or `<name> = \
                 s.<section>;`",
                found.as_str(),
                line_text(&stripped, line)
            );
        }
    }

    Ok(HomeManagerModule { sections })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two bindings every module starts with.
    const BINDINGS: &str = "cfg = config.programs.freminal;\ns = cfg.settings;\n";

    fn module(body: &str) -> String {
        format!("{BINDINGS}{body}")
    }

    fn keys(module: &HomeManagerModule, section: &str) -> Vec<String> {
        match module.sections.get(section) {
            Some(PassedThrough::Keys(keys)) => keys.iter().cloned().collect(),
            other => panic!("{section}: {other:?}"),
        }
    }

    #[test]
    fn an_inherit_list_may_span_lines_and_a_single_line_list_works() {
        let parsed = parse(&module(
            "a = f {\n  inherit (s.font)\n    family\n    size\n    ;\n};\nb = { inherit (s.shell) path term; };\n",
        ))
        .unwrap();

        assert_eq!(keys(&parsed, "font"), ["family", "size"]);
        assert_eq!(keys(&parsed, "shell"), ["path", "term"]);
        assert_eq!(
            parsed.key_option("font", "size").as_deref(),
            Some("programs.freminal.settings.font.size")
        );
        assert_eq!(parsed.key_option("font", "other"), None);
        assert_eq!(
            parsed.section_option("shell").as_deref(),
            Some("programs.freminal.settings.shell")
        );
        assert_eq!(parsed.section_option("missing"), None);
    }

    #[test]
    fn a_direct_assignment_passes_the_whole_section() {
        let parsed = parse(&module("keybindingsSection = s.keybindings;\n")).unwrap();

        assert_eq!(
            parsed.sections.get("keybindings"),
            Some(&PassedThrough::Whole)
        );
        assert_eq!(
            parsed.section_option("keybindings").as_deref(),
            Some("programs.freminal.settings.keybindings")
        );
        assert_eq!(parsed.key_option("keybindings", "x"), None);
    }

    #[test]
    fn comments_are_ignored() {
        let parsed = parse(&module(
            "# inherit (s.ghost) boo;\nx = { inherit (s.font) size; # s.bogus here\n};\n",
        ))
        .unwrap();

        assert_eq!(parsed.sections().count(), 1);
        assert_eq!(keys(&parsed, "font"), ["size"]);
    }

    #[test]
    fn an_unrecognised_use_of_s_fails_naming_the_line() {
        let error = parse(&module(
            "ok = { inherit (s.font) size; };\nbad = s.cursor.shape;\n",
        ))
        .unwrap_err()
        .to_string();

        assert!(error.contains("line 4"), "{error}");
        assert!(error.contains("s.cursor"), "{error}");
    }

    #[test]
    fn missing_bindings_fail() {
        let no_settings = parse("cfg = config.programs.freminal;\n").unwrap_err();
        assert!(
            no_settings.to_string().contains("s = cfg.settings;"),
            "{no_settings}"
        );
        let no_cfg = parse("s = cfg.settings;\n").unwrap_err();
        assert!(
            no_cfg
                .to_string()
                .contains("cfg = config.programs.freminal;"),
            "{no_cfg}"
        );
    }

    #[test]
    fn a_repeated_key_or_section_fails() {
        let key = parse(&module("x = { inherit (s.font) size size; };\n")).unwrap_err();
        assert!(key.to_string().contains("font.size"), "{key}");

        let section = parse(&module(
            "x = { inherit (s.font) size; };\ny = { inherit (s.font) family; };\n",
        ))
        .unwrap_err();
        assert!(section.to_string().contains("`font`"), "{section}");

        let mixed = parse(&module(
            "x = { inherit (s.font) size; };\nfontSection = s.font;\n",
        ))
        .unwrap_err();
        assert!(mixed.to_string().contains("`font`"), "{mixed}");
    }

    #[test]
    fn the_real_module_parses_and_passes_the_known_sections() {
        let parsed = real_module().unwrap();

        assert_eq!(
            parsed.sections.get("keybindings"),
            Some(&PassedThrough::Whole)
        );
        assert!(keys(&parsed, "paste_guard").contains(&"enabled".to_owned()));
        assert!(parsed.sections().count() > 20);
    }
}
