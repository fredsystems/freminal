// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The findings list: one `<target>/<name>` per line, naming a finding
//! artifact under `<artifacts>/<target>/`.
//!
//! The list is built by a workflow from file names, so it is validated as
//! untrusted input: a line is only ever turned into a path after the target is
//! one of the discovered fuzz targets and the name is a plain libFuzzer finding
//! file name.
//!
//! The nightly workflow decides which listed names are new with a shell
//! pattern (`valid_re` in `fuzz-nightly.yml`) that must accept exactly the
//! names [`parse_line`] accepts: a name the shell counts but this module drops
//! is never listed, so it would be reported again every night. A test keeps
//! the two in step.

use std::collections::BTreeSet;

use super::super::artifacts::{finding_kind, FindingKind};

/// The longest artifact name accepted. libFuzzer names are a kind prefix and a
/// 40-character hash; this leaves room for `crash-minimized-...` style names.
const MAX_NAME_LEN: usize = 128;

/// How much of a rejected line is kept for the warning.
const MAX_REJECTED_LINE_CHARS: usize = 80;

/// One finding artifact to triage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Finding {
    /// A discovered fuzz target.
    pub(super) target: String,
    /// The artifact's file name: a finding prefix and characters from
    /// `[A-Za-z0-9_-]` only.
    pub(super) name: String,
    /// What the artifact's name says it is.
    pub(super) kind: FindingKind,
}

impl Finding {
    /// `<target>/<name>`, as written in the list.
    pub(super) fn label(&self) -> String {
        format!("{}/{}", self.target, self.name)
    }
}

/// A list line that was not used, and why.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Rejected {
    /// The start of the line, for the warning. Not trusted: print it escaped.
    pub(super) line: String,
    /// Why the line was rejected.
    pub(super) reason: &'static str,
}

/// A parsed findings list.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct FindingsList {
    /// The valid findings, first occurrence of each, in list order.
    pub(super) findings: Vec<Finding>,
    /// The lines that were skipped.
    pub(super) rejected: Vec<Rejected>,
    /// How many valid lines repeated an earlier one.
    pub(super) duplicates: usize,
}

/// Validate one non-empty, trimmed line.
fn parse_line(line: &str, targets: &[String]) -> Result<Finding, &'static str> {
    let (target, name) = line
        .split_once('/')
        .filter(|(_, name)| !name.contains('/'))
        .ok_or("not of the form <target>/<name>")?;
    if !targets.iter().any(|known| known == target) {
        return Err("not a fuzz target");
    }
    if name.len() > MAX_NAME_LEN {
        return Err("the name is too long");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("the name has characters other than letters, digits, `-` and `_`");
    }
    let kind = finding_kind(name).ok_or("not the name of a libFuzzer finding artifact")?;
    // A name that is only a kind prefix has no hash after it, which libFuzzer
    // never writes, so it is not a finding.
    if kind.prefix() == name {
        return Err("the name has nothing after the kind prefix");
    }
    Ok(Finding {
        target: target.to_owned(),
        name: name.to_owned(),
        kind,
    })
}

/// Parse a findings list against the discovered `targets`.
///
/// Blank lines are ignored. A line that is not valid is recorded in
/// [`FindingsList::rejected`] and never used; a repeat of an earlier valid line
/// is dropped and counted.
pub(super) fn parse_findings(text: &str, targets: &[String]) -> FindingsList {
    let mut list = FindingsList::default();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        match parse_line(line, targets) {
            Ok(finding) => {
                if seen.insert((finding.target.clone(), finding.name.clone())) {
                    list.findings.push(finding);
                } else {
                    list.duplicates += 1;
                }
            }
            Err(reason) => list.rejected.push(Rejected {
                line: line.chars().take(MAX_REJECTED_LINE_CHARS).collect(),
                reason,
            }),
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets() -> Vec<String> {
        vec!["terminal_state".to_owned(), "ansi_parser".to_owned()]
    }

    fn finding(target: &str, name: &str, kind: FindingKind) -> Finding {
        Finding {
            target: target.to_owned(),
            name: name.to_owned(),
            kind,
        }
    }

    #[test]
    fn valid_lines_of_every_kind_are_parsed_in_order() {
        let list = parse_findings(
            "terminal_state/crash-0a1b\n\nansi_parser/oom-ff\r\n  terminal_state/timeout-1  \n\
             ansi_parser/leak-2\nterminal_state/slow-unit-3\nterminal_state/crash-minimized-5_x\n",
            &targets(),
        );
        assert_eq!(
            list.findings,
            vec![
                finding("terminal_state", "crash-0a1b", FindingKind::Crash),
                finding("ansi_parser", "oom-ff", FindingKind::Oom),
                finding("terminal_state", "timeout-1", FindingKind::Timeout),
                finding("ansi_parser", "leak-2", FindingKind::Leak),
                finding("terminal_state", "slow-unit-3", FindingKind::SlowUnit),
                finding("terminal_state", "crash-minimized-5_x", FindingKind::Crash),
            ]
        );
        assert_eq!(list.rejected, Vec::new());
        assert_eq!(list.duplicates, 0);
    }

    #[test]
    fn a_finding_labels_itself_as_it_is_listed() {
        assert_eq!(
            finding("ansi_parser", "crash-1", FindingKind::Crash).label(),
            "ansi_parser/crash-1"
        );
    }

    #[test]
    fn bad_lines_are_rejected_with_a_reason_and_never_used() {
        let list = parse_findings(
            "no-slash\n\
             terminal_state/\n\
             /crash-1\n\
             a/b/c\n\
             nosuch/crash-1\n\
             terminal_state/readme\n\
             terminal_state/crash-1 x\n\
             terminal_state/crash-é\n\
             terminal_state/crash-1\n",
            &targets(),
        );
        assert_eq!(
            list.findings,
            vec![finding("terminal_state", "crash-1", FindingKind::Crash)]
        );
        let reasons: Vec<&str> = list.rejected.iter().map(|r| r.reason).collect();
        assert_eq!(
            reasons,
            vec![
                "not of the form <target>/<name>",
                "not the name of a libFuzzer finding artifact",
                "not a fuzz target",
                "not of the form <target>/<name>",
                "not a fuzz target",
                "not the name of a libFuzzer finding artifact",
                "the name has characters other than letters, digits, `-` and `_`",
                "the name has characters other than letters, digits, `-` and `_`",
            ]
        );
    }

    #[test]
    fn path_traversal_is_rejected() {
        let list = parse_findings(
            "../x/crash-1\n\
             terminal_state/../crash-1\n\
             terminal_state/crash-../../etc\n\
             terminal_state/crash-..\n\
             terminal_state/./crash-1\n\
             terminal_state\\crash-1\n\
             ../crash-1\n\
             /etc/passwd\n\
             terminal_state/crash-1/\n",
            &targets(),
        );
        assert!(list.findings.is_empty(), "{:?}", list.findings);
        assert_eq!(list.rejected.len(), 9);
    }

    #[test]
    fn unknown_targets_are_rejected_even_with_a_valid_name() {
        let list = parse_findings("ghost/crash-1\n", &targets());
        assert_eq!(list.findings, Vec::new());
        assert_eq!(list.rejected[0].reason, "not a fuzz target");
    }

    #[test]
    fn an_overlong_name_is_rejected() {
        let long = format!("terminal_state/crash-{}", "a".repeat(MAX_NAME_LEN));
        let exact = format!("terminal_state/crash-{}", "a".repeat(MAX_NAME_LEN - 6));
        let list = parse_findings(&format!("{long}\n{exact}\n"), &targets());
        assert_eq!(list.findings.len(), 1);
        assert_eq!(list.rejected[0].reason, "the name is too long");
    }

    #[test]
    fn duplicates_keep_the_first_and_are_counted() {
        let list = parse_findings(
            "terminal_state/crash-1\nansi_parser/crash-1\nterminal_state/crash-1\n",
            &targets(),
        );
        assert_eq!(list.findings.len(), 2);
        assert_eq!(list.findings[0].target, "terminal_state");
        assert_eq!(list.duplicates, 1);
    }

    /// `prefix` followed by `a`s up to `len` bytes in all.
    fn name_of_len(prefix: &str, len: usize) -> String {
        format!("{prefix}{}", "a".repeat(len - prefix.len()))
    }

    /// The file-name prefix of every kind of finding artifact.
    fn kind_prefixes() -> impl Iterator<Item = &'static str> {
        FindingKind::ALL.into_iter().map(FindingKind::prefix)
    }

    fn is_listed(line: &str) -> bool {
        parse_line(line, &targets()).is_ok()
    }

    #[test]
    fn every_kind_prefix_is_a_kind_and_none_is_a_finding_alone() {
        for kind in FindingKind::ALL {
            let prefix = kind.prefix();
            assert_eq!(finding_kind(prefix), Some(kind), "{prefix}");
            assert_eq!(
                parse_line(&format!("terminal_state/{prefix}"), &targets()),
                Err("the name has nothing after the kind prefix"),
                "{prefix}"
            );
            assert!(is_listed(&format!("terminal_state/{prefix}a")), "{prefix}");
        }
    }

    #[test]
    fn a_name_of_the_longest_length_is_accepted_for_every_kind() {
        for prefix in kind_prefixes() {
            let at = format!("terminal_state/{}", name_of_len(prefix, MAX_NAME_LEN));
            let over = format!("terminal_state/{}", name_of_len(prefix, MAX_NAME_LEN + 1));
            assert!(is_listed(&at), "{prefix}");
            assert_eq!(
                parse_line(&over, &targets()),
                Err("the name is too long"),
                "{prefix}"
            );
        }
    }

    /// The `valid_re='...'` values in the nightly workflow.
    fn workflow_valid_res() -> Vec<String> {
        const MARKER: &str = "valid_re='";
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(".github/workflows/fuzz-nightly.yml");
        let text = std::fs::read_to_string(&path).unwrap();
        text.lines()
            .filter_map(|line| {
                let rest = line.split_once(MARKER)?.1;
                Some(rest.split_once('\'')?.0.to_owned())
            })
            .collect()
    }

    /// The workflow's shell pattern is a POSIX ERE (`grep -E`) that is also a
    /// Rust regex, so it is checked here with the `regex` crate. It must stay
    /// in the subset the two share, and it must list exactly what
    /// `parse_line` lists.
    #[test]
    fn the_workflow_pattern_agrees_with_the_parser() {
        let patterns = workflow_valid_res();
        assert_eq!(patterns.len(), 2, "{patterns:?}");
        assert_eq!(patterns[0], patterns[1]);
        let pattern = &patterns[0];
        for unportable in ["\\", "(?", "*?", "+?", "??", "}?"] {
            assert!(
                !pattern.contains(unportable),
                "`{unportable}` is not in the subset shared by grep -E and Rust regex"
            );
        }
        let re = regex::Regex::new(pattern).unwrap();

        for prefix in kind_prefixes() {
            let cases = [
                (prefix.to_owned(), false),
                (format!("{prefix}a"), true),
                (name_of_len(prefix, MAX_NAME_LEN - 1), true),
                (name_of_len(prefix, MAX_NAME_LEN), true),
                (name_of_len(prefix, MAX_NAME_LEN + 1), false),
                (format!("{prefix}a.b"), false),
                (format!("{prefix}aé"), false),
            ];
            for (name, expected) in cases {
                let line = format!("terminal_state/{name}");
                assert_eq!(re.is_match(&line), expected, "regex: {line}");
                assert_eq!(is_listed(&line), expected, "parse_line: {line}");
            }
            let upper = format!("Terminal_state/{prefix}a");
            assert!(!re.is_match(&upper), "{upper}");
            assert!(!is_listed(&upper), "{upper}");
        }
    }

    #[test]
    fn a_rejected_line_is_shortened_for_the_warning() {
        let list = parse_findings(&"x".repeat(10_000), &targets());
        assert_eq!(
            list.rejected[0].line.chars().count(),
            MAX_REJECTED_LINE_CHARS
        );
    }
}
