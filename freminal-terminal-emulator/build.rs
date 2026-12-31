// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

// build.rs
use std::path::Path;
use std::process::Command;

#[path = "build_support/git_watch.rs"]
mod git_watch;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=VERGEN_GIT_DESCRIBE");

    // A non-empty `VERGEN_GIT_DESCRIBE` in the build environment is used
    // verbatim. This is for build systems that strip `.git` and build in a
    // sandbox without git: the Nix flake passes a version-only value (no commit
    // hash, so the derivation does not change on every commit). The value does
    // not depend on git then, so no git state is watched.
    let git_describe = std::env::var("VERGEN_GIT_DESCRIBE")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(describe_from_git);
    println!("cargo:rustc-env=VERGEN_GIT_DESCRIBE={git_describe}");
}

/// The `git describe` output, such as "v0.6.0-42-gabc1234", or "v0.6.0" exactly
/// on a tag, and "unknown" if git cannot answer. Also tells Cargo which git
/// files to watch so the value does not go stale.
fn describe_from_git() -> String {
    // An empty base keeps the paths as git printed them: both git and Cargo
    // resolve relative paths against the package directory.
    for path in git_watch::paths_to_watch(Path::new(""), git) {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    git(&["describe", "--tags", "--always", "--dirty"]).unwrap_or_else(|| "unknown".to_owned())
}

/// Run git and return its trimmed standard output, or `None` if git is
/// unavailable, the command fails, or the output is empty or not UTF-8.
fn git(args: &[&str]) -> Option<String> {
    Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}
