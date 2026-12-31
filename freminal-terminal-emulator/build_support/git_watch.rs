// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which git files the build script watches so that the embedded
//! `git describe` output does not go stale.
//!
//! Without `cargo:rerun-if-changed` directives for git's state, Cargo caches
//! the build-script output and the About dialog and `TERM_PROGRAM_VERSION`
//! keep reporting the version of the very first build (often "unknown" if tags
//! were not yet present).
//!
//! Every re-run of a build script rebuilds its crate and everything above it,
//! even when the output is identical. So the watched set is limited to files
//! that change when `git describe` can change for this checkout.
//!
//! `-dirty` is evaluated only when the script runs: editing a tracked file does
//! not re-run it. Nor do `git stash pop` and `git stash push -- <path>`, which
//! leave `HEAD` and its log alone; a plain `git stash` resets to `HEAD` and is
//! noticed through the log. The one file all of them change, `refs/stash`, is
//! shared by every worktree.

use std::path::{Path, PathBuf};

/// The existing paths to hand to `cargo:rerun-if-changed`.
///
/// `git` runs git with the given arguments in `base` and returns its trimmed,
/// non-empty standard output on success. Relative paths reported by git are
/// joined to `base`; pass an empty `base` to leave them as git printed them.
///
/// The precise set is used when `HEAD`, `logs/HEAD` and `refs/tags` all exist:
///
/// - `HEAD`: a branch switch. `git symbolic-ref` does not always write a
///   reflog entry (none for a branch that does not exist yet).
/// - `logs/HEAD`: this worktree's own reflog, appended on every move of `HEAD`
///   here (commit, reset, merge, rebase, checkout). Unlike `refs/` it is per
///   worktree.
/// - `refs/tags`: tags are shared, and any new or deleted tag can change the
///   answer. Git touches this directory even when it deletes a tag that exists
///   only in `packed-refs`, because it takes a lock file there.
/// - The checked-out branch's loose ref file, if there is one: the branch moved
///   by something that does not go through this worktree's `HEAD`, such as
///   `git update-ref` run in another worktree. While the branch is only in
///   `packed-refs` there is no file to watch, so such a move goes unnoticed
///   until something else here re-runs the script.
///
/// `refs/` as a whole and `packed-refs` are left out because every worktree
/// shares them: a fetch, a prune, `git pack-refs` or a commit elsewhere changes
/// them and would rebuild everything here for an identical version.
///
/// Otherwise (the reflog switched off with `core.logAllRefUpdates`, or an
/// unusual layout) the wide set `HEAD`, `packed-refs`, `refs` is used. It is
/// noisier but does not miss a commit, except in a repository that uses the
/// reftable format: refs are not files under `refs/` there, so commits can go
/// unnoticed.
///
/// Locations are resolved through `git rev-parse --git-path`, which gives the
/// correct paths in a linked worktree (where `HEAD` lives in the worktree but
/// `refs/tags` lives in the common git directory) and in a submodule.
///
/// Only paths that exist are returned: Cargo treats a missing
/// `rerun-if-changed` path as permanently stale, so naming an absent
/// `packed-refs` (a fresh shallow clone has none) would re-run the script on
/// every build.
///
/// Best effort: without git, or without a `.git` (a tarball build), the result
/// is empty. A missing trigger only costs a stale version, never a failed
/// build.
pub fn paths_to_watch(base: &Path, git: impl Fn(&[&str]) -> Option<String>) -> Vec<PathBuf> {
    let existing = |name: &str| {
        git(&["rev-parse", "--git-path", name])
            .map(|path| base.join(path))
            .filter(|path| path.exists())
    };

    if let (Some(head), Some(head_log), Some(tags)) = (
        existing("HEAD"),
        existing("logs/HEAD"),
        existing("refs/tags"),
    ) {
        // `symbolic-ref` fails on a detached `HEAD`: there is no branch then.
        let branch = git(&["symbolic-ref", "--quiet", "HEAD"]).and_then(|name| existing(&name));
        [head, head_log, tags].into_iter().chain(branch).collect()
    } else {
        ["HEAD", "packed-refs", "refs"]
            .into_iter()
            .filter_map(existing)
            .collect()
    }
}
