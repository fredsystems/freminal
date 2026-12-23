// Copyright (C) 2024-2026 Fred Clausen and the ratatui project contributors
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Keeping the runner's directory layout out of a public report.
//!
//! A fragment ends up in a public issue. The text it quotes (a panic location,
//! a backtrace, an error from starting the replay) names files by absolute
//! path, which says where the runner keeps its checkout and its home.

use std::path::Path;

/// What to write instead of the workspace root.
pub(super) const REPO_PLACEHOLDER: &str = "<repo>";

/// What to write instead of the home directory.
pub(super) const HOME_PLACEHOLDER: &str = "~";

/// What to write instead of the directory the fuzz artifacts are kept in.
pub(super) const ARTIFACTS_PLACEHOLDER: &str = "<artifacts>";

/// What to write instead of the temporary directory.
pub(super) const TMP_PLACEHOLDER: &str = "<tmp>";

/// What to write instead of the cargo home.
pub(super) const CARGO_PLACEHOLDER: &str = "<cargo>";

/// Directory prefixes and the placeholders that replace them in a report.
#[derive(Debug, Clone, Default)]
pub(super) struct PathRedaction {
    /// Longest prefix first, so a checkout inside the home directory becomes
    /// `<repo>`, not `~/...`.
    replacements: Vec<(String, &'static str)>,
}

impl PathRedaction {
    /// Replace `repo_root` with `<repo>` and `home` (when known) with `~`.
    pub(super) fn new(repo_root: &Path, home: Option<&Path>) -> Self {
        Self::default()
            .with(Some(repo_root), REPO_PLACEHOLDER)
            .with(home, HOME_PLACEHOLDER)
    }

    /// Also replace `dir` (when known) with `placeholder`.
    ///
    /// Both the path as given and its canonical form are replaced when they
    /// differ, since a log may name either. A directory that is relative, or
    /// is just `/`, is ignored: replacing it would rewrite every path in the
    /// text.
    ///
    /// A prefix is text, not a file to open: it only has to be rooted. On
    /// Windows `/home/runner` is rooted but not absolute (it has no drive), yet
    /// it is exactly what a log from a Unix runner, or a test, names.
    pub(super) fn with(mut self, dir: Option<&Path>, placeholder: &'static str) -> Self {
        let Some(dir) = dir.filter(|dir| dir.is_absolute() || dir.has_root()) else {
            return self;
        };
        let canonical = dir.canonicalize().ok();
        for path in std::iter::once(dir).chain(canonical.as_deref()) {
            let text = path.to_string_lossy();
            let trimmed = text.trim_end_matches(['/', '\\']);
            let known = self
                .replacements
                .iter()
                .any(|(prefix, _)| prefix == trimmed);
            if !trimmed.is_empty() && !known {
                self.replacements.push((trimmed.to_owned(), placeholder));
            }
        }
        self.replacements
            .sort_by_key(|(prefix, _)| std::cmp::Reverse(prefix.len()));
        self
    }

    /// A redaction that changes nothing.
    #[cfg(test)]
    pub(super) fn none() -> Self {
        Self::default()
    }

    /// `text` with every listed directory replaced.
    ///
    /// A directory matches only as a whole path component, so `/home/runner`
    /// does not match inside `/home/runner2/x`.
    pub(super) fn apply(&self, text: &str) -> String {
        self.replacements
            .iter()
            .fold(text.to_owned(), |text, (prefix, placeholder)| {
                replace_at_boundary(&text, prefix, placeholder)
            })
    }
}

/// Whether `c` can continue a path component's name.
fn continues_a_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// `text` with each `prefix` that ends at a path boundary replaced by
/// `placeholder`: the next character is a separator, a character that cannot
/// be part of a name, or the end of the text.
fn replace_at_boundary(text: &str, prefix: &str, placeholder: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(prefix) {
        let (before, from) = rest.split_at(at);
        let after = &from[prefix.len()..];
        out.push_str(before);
        if after.chars().next().is_some_and(continues_a_name) {
            out.push_str(prefix);
        } else {
            out.push_str(placeholder);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_repo_and_the_home_are_replaced_longest_first() {
        let paths = PathRedaction::new(
            Path::new("/home/runner/work/freminal"),
            Some(Path::new("/home/runner")),
        );
        assert_eq!(
            paths.apply(
                "at /home/runner/work/freminal/fuzz/a.rs:1 and /home/runner/.cargo/x.rs:2, \
                 /home/runner/work/freminal"
            ),
            "at <repo>/fuzz/a.rs:1 and ~/.cargo/x.rs:2, <repo>"
        );
    }

    #[test]
    fn a_trailing_slash_does_not_stop_the_match() {
        let paths = PathRedaction::new(Path::new("/w/r/"), Some(Path::new("/w/")));
        assert_eq!(paths.apply("/w/r/a /w/b"), "<repo>/a ~/b");
    }

    #[test]
    fn an_unknown_home_and_a_root_directory_are_left_alone() {
        let paths = PathRedaction::new(Path::new("/w/r"), None);
        assert_eq!(paths.apply("/home/u/x /w/r/y"), "/home/u/x <repo>/y");
        let degenerate = PathRedaction::new(Path::new("/"), Some(Path::new("")));
        assert_eq!(degenerate.apply("/usr/lib /x"), "/usr/lib /x");
        assert_eq!(PathRedaction::none().apply("/w/r"), "/w/r");
    }

    #[test]
    fn a_prefix_matches_only_at_a_path_boundary() {
        let paths = PathRedaction::new(Path::new("/w/r"), Some(Path::new("/home/runner")));
        assert_eq!(
            paths.apply("/home/runner2/x /home/runner-b /home/runner/x /home/runner. /home/runner"),
            "/home/runner2/x /home/runner-b ~/x ~. ~"
        );
        assert_eq!(
            paths.apply("/w/rx /w/r:1 \"/w/r\""),
            "/w/rx <repo>:1 \"<repo>\""
        );
    }

    #[test]
    fn runner_directories_are_replaced_longest_first() {
        let paths = PathRedaction::new(
            Path::new("/home/runner/work/freminal"),
            Some(Path::new("/home/runner")),
        )
        .with(
            Some(Path::new("/home/runner/work/_temp/fuzz-artifacts")),
            ARTIFACTS_PLACEHOLDER,
        )
        .with(Some(Path::new("/home/runner/work/_temp")), TMP_PLACEHOLDER)
        .with(Some(Path::new("/home/runner/.cargo")), CARGO_PLACEHOLDER);
        assert_eq!(
            paths.apply(
                "/home/runner/work/_temp/fuzz-artifacts/t/crash /home/runner/work/_temp/x \
                 /home/runner/.cargo/registry /home/runner/.local /home/runner/work/freminal/a"
            ),
            "<artifacts>/t/crash <tmp>/x <cargo>/registry ~/.local <repo>/a"
        );
    }

    #[test]
    fn a_relative_or_root_directory_is_ignored() {
        let paths = PathRedaction::default()
            .with(Some(Path::new("/")), TMP_PLACEHOLDER)
            .with(Some(Path::new("tmp")), TMP_PLACEHOLDER)
            .with(None, CARGO_PLACEHOLDER);
        assert_eq!(paths.apply("/usr/x tmp/y"), "/usr/x tmp/y");
    }
}
