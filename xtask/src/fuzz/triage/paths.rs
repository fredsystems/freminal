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
const REPO_PLACEHOLDER: &str = "<repo>";

/// What to write instead of the home directory.
const HOME_PLACEHOLDER: &str = "~";

/// Directory prefixes and the placeholders that replace them in a report.
#[derive(Debug, Clone, Default)]
pub(super) struct PathRedaction {
    /// Longest prefix first, so a checkout inside the home directory becomes
    /// `<repo>`, not `~/...`.
    replacements: Vec<(String, &'static str)>,
}

impl PathRedaction {
    /// Replace `repo_root` with `<repo>` and `home` (when known) with `~`.
    ///
    /// A directory whose path is empty or just `/` is ignored: replacing it
    /// would rewrite every path in the text.
    pub(super) fn new(repo_root: &Path, home: Option<&Path>) -> Self {
        let mut replacements: Vec<(String, &'static str)> = [
            (Some(repo_root), REPO_PLACEHOLDER),
            (home, HOME_PLACEHOLDER),
        ]
        .into_iter()
        .filter_map(|(path, placeholder)| {
            let text = path?.to_string_lossy().into_owned();
            let trimmed = text.trim_end_matches(['/', '\\']);
            (!trimmed.is_empty()).then(|| (trimmed.to_owned(), placeholder))
        })
        .collect();
        replacements.sort_by_key(|(prefix, _)| std::cmp::Reverse(prefix.len()));
        Self { replacements }
    }

    /// A redaction that changes nothing.
    #[cfg(test)]
    pub(super) fn none() -> Self {
        Self::default()
    }

    /// `text` with every listed directory replaced.
    pub(super) fn apply(&self, text: &str) -> String {
        self.replacements
            .iter()
            .fold(text.to_owned(), |text, (prefix, placeholder)| {
                text.replace(prefix.as_str(), placeholder)
            })
    }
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
}
