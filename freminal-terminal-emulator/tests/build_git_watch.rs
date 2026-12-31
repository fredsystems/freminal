// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The git files the build script watches, checked against real git
//! operations with the staleness rule Cargo applies to
//! `cargo:rerun-if-changed`.
//!
//! Unix only: the tests set the modification time of directories through
//! `File::open`, which Windows does not allow.

#![cfg(unix)]

#[path = "../build_support/git_watch.rs"]
mod git_watch;

// Everything sits in a test module so that the helpers, like the tests, may
// use `expect`.
#[cfg(test)]
mod watching {
    use std::fs::{self, File};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};
    use std::time::{Duration, SystemTime};

    use freminal_common::test_temp::{TempDir, tempdir};

    use super::git_watch::paths_to_watch;

    /// The modification time every watched path is given before an event, standing
    /// for the time of the last build-script run. Comparing against a fixed old
    /// time makes the tests independent of the clock granularity of the filesystem.
    fn last_run() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000)
    }

    /// Run git in `dir`, isolated from the caller's environment and configuration.
    /// A pre-commit hook runs the suite with `GIT_DIR` and `GIT_INDEX_FILE` set,
    /// which would otherwise aim these commands at the real repository.
    fn run_git(dir: &Path, args: &[&str]) -> Output {
        let mut command = Command::new("git");
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        command
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            // The tests name loose ref files, which the reftable format lacks.
            .env("GIT_DEFAULT_REF_FORMAT", "files")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(["-c", "commit.gpgSign=false"])
            .args(["-c", "tag.gpgSign=false"])
            .args(["-c", "gc.auto=0"])
            .args(["-c", "maintenance.auto=false"])
            .args(args)
            .output()
            .expect("git runs")
    }

    fn stdout(output: Output) -> String {
        String::from_utf8(output.stdout)
            .expect("git output is UTF-8")
            .trim()
            .to_owned()
    }

    /// The closure contract of `paths_to_watch`: output only on success.
    fn try_git(dir: &Path, args: &[&str]) -> Option<String> {
        let output = run_git(dir, args);
        output
            .status
            .success()
            .then(|| stdout(output))
            .filter(|s| !s.is_empty())
    }

    /// Run git and require it to succeed.
    fn git(dir: &Path, args: &[&str]) -> String {
        let output = run_git(dir, args);
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        stdout(output)
    }

    /// A repository on branch `main` with one commit of one tracked file.
    struct Repo {
        _temp: TempDir,
        root: PathBuf,
        work: PathBuf,
    }

    /// Where the repository keeps its git directory.
    #[derive(Clone, Copy)]
    enum Layout {
        Plain,
        /// The layout of a submodule: `.git` is a file naming the directory.
        SeparateGitDir,
    }

    impl Repo {
        fn new() -> Self {
            Self::with(Layout::Plain, &[])
        }

        fn with(layout: Layout, config: &[(&str, &str)]) -> Self {
            let temp = tempdir().expect("tempdir");
            let root = temp.path().canonicalize().expect("canonical tempdir");
            let work = root.join("work");
            match layout {
                Layout::Plain => git(&root, &["init", "--quiet", "-b", "main", "work"]),
                Layout::SeparateGitDir => git(
                    &root,
                    &[
                        "init",
                        "--quiet",
                        "-b",
                        "main",
                        "--separate-git-dir",
                        "separate.git",
                        "work",
                    ],
                ),
            };
            let repo = Self {
                _temp: temp,
                root,
                work,
            };
            for (key, value) in config {
                repo.git(&["config", key, value]);
            }
            fs::write(repo.work.join("file"), "one\n").expect("write file");
            repo.git(&["add", "file"]);
            repo.commit("first");
            repo
        }

        fn git(&self, args: &[&str]) -> String {
            git(&self.work, args)
        }

        fn commit(&self, message: &str) {
            self.git(&["commit", "--quiet", "--allow-empty", "-m", message]);
        }

        /// A new commit object that no ref points to yet.
        fn dangling_commit(&self) -> String {
            self.git(&[
                "commit-tree",
                "-p",
                "HEAD",
                "-m",
                "elsewhere",
                "HEAD^{tree}",
            ])
        }

        /// A second repository set up as `origin` and fetched once.
        fn add_origin(&self) -> PathBuf {
            git(&self.root, &["clone", "--quiet", "work", "origin"]);
            let origin = self.root.join("origin");
            self.git(&["remote", "add", "origin", "../origin"]);
            self.git(&["fetch", "--quiet", "origin"]);
            origin
        }

        fn watched(&self) -> Vec<PathBuf> {
            paths_to_watch(&self.work, |args| try_git(&self.work, args))
        }

        fn git_path(&self, name: &str) -> PathBuf {
            self.work.join(self.git(&["rev-parse", "--git-path", name]))
        }

        fn paths(&self, names: &[&str]) -> Vec<PathBuf> {
            names.iter().map(|name| self.git_path(name)).collect()
        }
    }

    /// Set the modification time of `path`, and of everything below it, to
    /// [`last_run`].
    fn age(path: &Path) {
        if path.is_dir() {
            for entry in fs::read_dir(path).expect("read directory") {
                age(&entry.expect("directory entry").path());
            }
        }
        File::open(path)
            .and_then(|file| file.set_modified(last_run()))
            .expect("set modification time");
    }

    /// The newest modification time of `path`, counting everything below a
    /// directory and the directory itself, as Cargo does.
    fn newest_mtime(path: &Path) -> SystemTime {
        let own = fs::metadata(path)
            .and_then(|m| m.modified())
            .expect("modification time");
        if !path.is_dir() {
            return own;
        }
        fs::read_dir(path)
            .expect("read directory")
            .map(|entry| newest_mtime(&entry.expect("directory entry").path()))
            .fold(own, SystemTime::max)
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Build {
        Fresh,
        Stale,
    }

    /// Whether Cargo would re-run the script after `event`, given that it last ran
    /// just before it.
    fn after(repo: &Repo, event: impl FnOnce()) -> Build {
        let watched = repo.watched();
        assert!(!watched.is_empty(), "nothing is watched");
        for path in &watched {
            age(path);
        }
        event();
        staleness(&watched)
    }

    fn staleness(watched: &[PathBuf]) -> Build {
        if watched
            .iter()
            .any(|path| !path.exists() || newest_mtime(path) > last_run())
        {
            Build::Stale
        } else {
            Build::Fresh
        }
    }

    #[test]
    fn a_loose_branch_watches_head_its_log_the_tags_and_the_branch() {
        let repo = Repo::new();

        assert_eq!(
            repo.watched(),
            repo.paths(&["HEAD", "logs/HEAD", "refs/tags", "refs/heads/main"])
        );
    }

    #[test]
    fn nothing_happening_leaves_the_build_fresh() {
        let repo = Repo::new();

        assert_eq!(after(&repo, || {}), Build::Fresh);
    }

    #[test]
    fn git_status_leaves_the_build_fresh() {
        let repo = Repo::new();

        let build = after(&repo, || {
            repo.git(&["status"]);
        });

        assert_eq!(build, Build::Fresh);
    }

    #[test]
    fn a_fetch_of_branches_leaves_the_build_fresh() {
        let repo = Repo::new();
        let origin = repo.add_origin();
        git(&origin, &["commit", "--quiet", "--allow-empty", "-m", "up"]);
        git(&origin, &["branch", "new"]);
        let before = repo.git(&["rev-parse", "refs/remotes/origin/main"]);

        let build = after(&repo, || {
            repo.git(&["fetch", "--quiet", "origin"]);
        });

        assert_ne!(repo.git(&["rev-parse", "refs/remotes/origin/main"]), before);
        repo.git(&["rev-parse", "--verify", "refs/remotes/origin/new"]);
        assert_eq!(build, Build::Fresh);
    }

    #[test]
    fn a_commit_on_another_branch_leaves_the_build_fresh() {
        let repo = Repo::new();
        let commit = repo.dangling_commit();

        let build = after(&repo, || {
            repo.git(&["update-ref", "refs/heads/other", &commit]);
        });

        assert_eq!(build, Build::Fresh);
    }

    #[test]
    fn deleting_a_packed_remote_tracking_ref_leaves_the_build_fresh() {
        let repo = Repo::new();
        repo.add_origin();
        repo.git(&["pack-refs", "--all", "--prune"]);
        // Give the branch its loose file back.
        repo.commit("second");

        let build = after(&repo, || {
            repo.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
        });

        assert_eq!(build, Build::Fresh);
    }

    #[test]
    fn a_commit_on_a_loose_branch_makes_the_build_stale() {
        let repo = Repo::new();

        let build = after(&repo, || repo.commit("second"));

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn a_commit_on_a_packed_branch_makes_the_build_stale() {
        let repo = Repo::new();
        repo.git(&["pack-refs", "--all", "--prune"]);
        assert_eq!(
            repo.watched(),
            repo.paths(&["HEAD", "logs/HEAD", "refs/tags"])
        );

        let build = after(&repo, || repo.commit("second"));

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn a_new_tag_makes_the_build_stale() {
        let repo = Repo::new();

        let build = after(&repo, || {
            repo.git(&["tag", "v1"]);
        });

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn a_fetch_of_a_new_tag_makes_the_build_stale() {
        let repo = Repo::new();
        let origin = repo.add_origin();
        git(&origin, &["tag", "v1"]);

        let build = after(&repo, || {
            repo.git(&["fetch", "--quiet", "--tags", "origin"]);
        });

        repo.git(&["rev-parse", "--verify", "refs/tags/v1"]);
        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn deleting_a_packed_tag_makes_the_build_stale() {
        let repo = Repo::new();
        repo.git(&["tag", "v1"]);
        repo.git(&["pack-refs", "--all", "--prune"]);
        repo.commit("second");
        assert!(
            !repo.git_path("refs/tags/v1").exists(),
            "tag is packed only"
        );

        let build = after(&repo, || {
            repo.git(&["tag", "-d", "v1"]);
        });

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn a_branch_switch_makes_the_build_stale() {
        let repo = Repo::new();
        repo.git(&["branch", "other"]);

        let build = after(&repo, || {
            repo.git(&["checkout", "--quiet", "other"]);
        });

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn repointing_head_without_a_log_entry_makes_the_build_stale() {
        let repo = Repo::new();
        let head_log = repo.git_path("logs/HEAD");

        // `other` does not exist yet, so git has no commit to log for the move.
        let build = after(&repo, || {
            repo.git(&["symbolic-ref", "HEAD", "refs/heads/other"]);
        });

        assert_eq!(newest_mtime(&head_log), last_run());
        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn a_commit_on_a_detached_head_makes_the_build_stale() {
        let repo = Repo::new();
        repo.git(&["checkout", "--quiet", "--detach"]);
        assert_eq!(
            repo.watched(),
            repo.paths(&["HEAD", "logs/HEAD", "refs/tags"])
        );

        let build = after(&repo, || repo.commit("second"));

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn stashing_an_edit_makes_the_build_stale() {
        let repo = Repo::new();
        fs::write(repo.work.join("file"), "two\n").expect("edit file");

        let build = after(&repo, || {
            repo.git(&["stash", "--quiet"]);
        });

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn moving_the_branch_from_outside_this_head_makes_the_build_stale() {
        let repo = Repo::new();
        let commit = repo.dangling_commit();
        let watched = repo.watched();
        // Git records a branch move in this `HEAD`'s log only while `HEAD` points
        // at the branch. Pointing it elsewhere for the move gives the files that an
        // `update-ref` run in another worktree would leave.
        repo.git(&["symbolic-ref", "HEAD", "refs/heads/other"]);
        for path in &watched {
            age(path);
        }

        repo.git(&["update-ref", "refs/heads/main", &commit]);

        assert_eq!(newest_mtime(&repo.git_path("logs/HEAD")), last_run());
        assert_eq!(staleness(&watched), Build::Stale);
    }

    #[test]
    fn a_separate_git_directory_is_watched_where_it_lives() {
        let repo = Repo::with(Layout::SeparateGitDir, &[]);
        assert!(repo.work.join(".git").is_file());
        let git_dir = repo.root.join("separate.git");
        assert!(repo.watched().iter().all(|p| p.starts_with(&git_dir)));
        assert_eq!(repo.watched().len(), 4);

        assert_eq!(after(&repo, || repo.commit("second")), Build::Stale);

        let origin = repo.add_origin();
        git(&origin, &["commit", "--quiet", "--allow-empty", "-m", "up"]);
        let build = after(&repo, || {
            repo.git(&["fetch", "--quiet", "origin"]);
        });
        assert_eq!(build, Build::Fresh);
    }

    #[test]
    fn without_a_head_log_the_whole_ref_tree_is_watched() {
        let repo = Repo::with(Layout::Plain, &[("core.logAllRefUpdates", "false")]);
        assert!(!repo.git_path("logs/HEAD").exists());

        assert_eq!(repo.watched(), repo.paths(&["HEAD", "refs"]));
        assert_eq!(after(&repo, || repo.commit("second")), Build::Stale);

        repo.git(&["pack-refs", "--all", "--prune"]);
        assert_eq!(repo.watched(), repo.paths(&["HEAD", "packed-refs", "refs"]));
    }

    #[test]
    fn nothing_is_watched_when_git_cannot_answer() {
        let repo = Repo::new();

        assert_eq!(paths_to_watch(&repo.work, |_| None), Vec::<PathBuf>::new());
    }
}
