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

    /// Isolate the git run by `command`, directly or by a child of it, from the
    /// caller's environment and configuration. A pre-commit hook runs the suite
    /// with `GIT_DIR` and `GIT_INDEX_FILE` set, which would otherwise aim git at
    /// the real repository.
    fn isolate_git(command: &mut Command) {
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        command
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            // The tests name loose ref files, which the reftable format lacks.
            .env("GIT_DEFAULT_REF_FORMAT", "files")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid");
    }

    /// Run git in `dir`, isolated as [`isolate_git`] describes.
    fn run_git(dir: &Path, args: &[&str]) -> Output {
        let mut command = Command::new("git");
        isolate_git(&mut command);
        command
            .current_dir(dir)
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

        /// A linked worktree on a new branch `lane`, inside the temporary
        /// directory.
        fn add_linked(&self) -> PathBuf {
            let linked = self.root.join("linked");
            let path = linked.to_str().expect("UTF-8 temporary path");
            self.git(&["worktree", "add", "--quiet", "-b", "lane", path]);
            linked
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

    /// The paths the build script would watch when run in `dir`.
    fn watched(dir: &Path) -> Vec<PathBuf> {
        paths_to_watch(dir, |args| try_git(dir, args))
    }

    /// The watched paths of `dir`, aged as if the script had just run.
    fn age_watched(dir: &Path) -> Vec<PathBuf> {
        let watched = watched(dir);
        assert!(!watched.is_empty(), "nothing is watched");
        for path in &watched {
            age(path);
        }
        watched
    }

    /// Whether Cargo would re-run the script in `dir` after `event`, given that
    /// it last ran just before it.
    fn after(dir: &Path, event: impl FnOnce()) -> Build {
        let watched = age_watched(dir);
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
            watched(&repo.work),
            repo.paths(&["HEAD", "logs/HEAD", "refs/tags", "refs/heads/main"])
        );
    }

    #[test]
    fn nothing_happening_leaves_the_build_fresh() {
        let repo = Repo::new();

        assert_eq!(after(&repo.work, || {}), Build::Fresh);
    }

    #[test]
    fn git_status_leaves_the_build_fresh() {
        let repo = Repo::new();

        let build = after(&repo.work, || {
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

        let build = after(&repo.work, || {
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

        let build = after(&repo.work, || {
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

        let build = after(&repo.work, || {
            repo.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
        });

        assert_eq!(build, Build::Fresh);
    }

    #[test]
    fn a_commit_on_a_loose_branch_makes_the_build_stale() {
        let repo = Repo::new();

        let build = after(&repo.work, || repo.commit("second"));

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn a_commit_on_a_packed_branch_makes_the_build_stale() {
        let repo = Repo::new();
        repo.git(&["pack-refs", "--all", "--prune"]);
        assert_eq!(
            watched(&repo.work),
            repo.paths(&["HEAD", "logs/HEAD", "refs/tags"])
        );

        let build = after(&repo.work, || repo.commit("second"));

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn a_new_tag_makes_the_build_stale() {
        let repo = Repo::new();

        let build = after(&repo.work, || {
            repo.git(&["tag", "v1"]);
        });

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn a_fetch_of_a_new_tag_makes_the_build_stale() {
        let repo = Repo::new();
        let origin = repo.add_origin();
        git(&origin, &["tag", "v1"]);

        let build = after(&repo.work, || {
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

        let build = after(&repo.work, || {
            repo.git(&["tag", "-d", "v1"]);
        });

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn a_branch_switch_makes_the_build_stale() {
        let repo = Repo::new();
        repo.git(&["branch", "other"]);

        let build = after(&repo.work, || {
            repo.git(&["checkout", "--quiet", "other"]);
        });

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn repointing_head_without_a_log_entry_makes_the_build_stale() {
        let repo = Repo::new();
        let head_log = repo.git_path("logs/HEAD");

        // `other` does not exist yet, so git has no commit to log for the move.
        let build = after(&repo.work, || {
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
            watched(&repo.work),
            repo.paths(&["HEAD", "logs/HEAD", "refs/tags"])
        );

        let build = after(&repo.work, || repo.commit("second"));

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn stashing_an_edit_makes_the_build_stale() {
        let repo = Repo::new();
        fs::write(repo.work.join("file"), "two\n").expect("edit file");

        let build = after(&repo.work, || {
            repo.git(&["stash", "--quiet"]);
        });

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn stash_pop_leaves_the_build_fresh() {
        let repo = Repo::new();
        fs::write(repo.work.join("file"), "two\n").expect("edit file");
        repo.git(&["stash", "--quiet"]);

        let build = after(&repo.work, || {
            repo.git(&["stash", "pop", "--quiet"]);
        });

        assert_eq!(repo.git(&["status", "--porcelain"]), "M file");
        assert_eq!(build, Build::Fresh);
    }

    #[test]
    fn stashing_named_paths_leaves_the_build_fresh() {
        let repo = Repo::new();
        fs::write(repo.work.join("file"), "two\n").expect("edit file");

        let build = after(&repo.work, || {
            repo.git(&["stash", "push", "--quiet", "--", "file"]);
        });

        assert_eq!(repo.git(&["status", "--porcelain"]), "");
        assert_eq!(build, Build::Fresh);
    }

    #[test]
    fn a_separate_git_directory_is_watched_where_it_lives() {
        let repo = Repo::with(Layout::SeparateGitDir, &[]);
        assert!(repo.work.join(".git").is_file());
        let git_dir = repo.root.join("separate.git");
        assert!(watched(&repo.work).iter().all(|p| p.starts_with(&git_dir)));
        assert_eq!(watched(&repo.work).len(), 4);

        assert_eq!(after(&repo.work, || repo.commit("second")), Build::Stale);

        let origin = repo.add_origin();
        git(&origin, &["commit", "--quiet", "--allow-empty", "-m", "up"]);
        let build = after(&repo.work, || {
            repo.git(&["fetch", "--quiet", "origin"]);
        });
        assert_eq!(build, Build::Fresh);
    }

    #[test]
    fn without_a_head_log_the_whole_ref_tree_is_watched() {
        let repo = Repo::with(Layout::Plain, &[("core.logAllRefUpdates", "false")]);
        assert!(!repo.git_path("logs/HEAD").exists());

        assert_eq!(watched(&repo.work), repo.paths(&["HEAD", "refs"]));
        assert_eq!(after(&repo.work, || repo.commit("second")), Build::Stale);

        repo.git(&["pack-refs", "--all", "--prune"]);
        assert_eq!(
            watched(&repo.work),
            repo.paths(&["HEAD", "packed-refs", "refs"])
        );
    }

    #[test]
    fn a_linked_worktree_watches_its_own_head_and_the_shared_tags() {
        let repo = Repo::new();
        let linked = repo.add_linked();
        let common = repo.work.join(".git");
        let own = common.join("worktrees/linked");

        assert_eq!(
            watched(&linked),
            [
                own.join("HEAD"),
                own.join("logs/HEAD"),
                common.join("refs/tags"),
                common.join("refs/heads/lane"),
            ]
        );
    }

    #[test]
    fn a_commit_in_the_main_worktree_leaves_a_linked_one_fresh() {
        let repo = Repo::new();
        let linked = repo.add_linked();

        let build = after(&linked, || repo.commit("second"));

        assert_eq!(build, Build::Fresh);
    }

    #[test]
    fn a_fetch_in_the_main_worktree_leaves_a_linked_one_fresh() {
        let repo = Repo::new();
        let linked = repo.add_linked();
        let origin = repo.add_origin();
        git(&origin, &["commit", "--quiet", "--allow-empty", "-m", "up"]);
        git(&origin, &["branch", "new"]);
        let before = repo.git(&["rev-parse", "refs/remotes/origin/main"]);

        let build = after(&linked, || {
            repo.git(&["fetch", "--quiet", "origin"]);
        });

        assert_ne!(repo.git(&["rev-parse", "refs/remotes/origin/main"]), before);
        repo.git(&["rev-parse", "--verify", "refs/remotes/origin/new"]);
        assert_eq!(build, Build::Fresh);
    }

    #[test]
    fn a_commit_in_a_linked_worktree_makes_only_that_one_stale() {
        let repo = Repo::new();
        let linked = repo.add_linked();
        let main_watched = age_watched(&repo.work);
        let linked_watched = age_watched(&linked);

        git(
            &linked,
            &["commit", "--quiet", "--allow-empty", "-m", "lane"],
        );

        assert_eq!(staleness(&linked_watched), Build::Stale);
        assert_eq!(staleness(&main_watched), Build::Fresh);
    }

    /// With the branch packed there is no loose ref to watch, so only the
    /// linked worktree's own `HEAD` log can notice the commit.
    #[test]
    fn a_commit_on_a_packed_branch_in_a_linked_worktree_makes_it_stale() {
        let repo = Repo::new();
        let linked = repo.add_linked();
        repo.git(&["pack-refs", "--all", "--prune"]);

        let build = after(&linked, || {
            git(
                &linked,
                &["commit", "--quiet", "--allow-empty", "-m", "lane"],
            );
        });

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn a_tag_made_in_the_main_worktree_makes_a_linked_one_stale() {
        let repo = Repo::new();
        let linked = repo.add_linked();

        let build = after(&linked, || {
            repo.git(&["tag", "v1"]);
        });

        assert_eq!(build, Build::Stale);
    }

    #[test]
    fn moving_the_branch_from_another_worktree_makes_the_build_stale() {
        let repo = Repo::new();
        let linked = repo.add_linked();
        let commit = repo.dangling_commit();
        let head_log = repo.work.join(".git/worktrees/linked/logs/HEAD");

        let build = after(&linked, || {
            repo.git(&["update-ref", "refs/heads/lane", &commit]);
        });

        assert_eq!(newest_mtime(&head_log), last_run());
        assert_eq!(build, Build::Stale);
    }

    /// A crate without dependencies, built by the real Cargo with copies of
    /// this crate's build script, that prints the version embedded in it.
    struct Probe {
        repo: Repo,
    }

    impl Probe {
        /// The crate committed to a repository and tagged `v1`.
        fn new() -> Self {
            let repo = Repo::new();
            let files = [
                (
                    "Cargo.toml",
                    "[package]\nname = \"probe\"\nversion = \"0.0.0\"\n\
                     edition = \"2024\"\n\n[workspace]\n",
                ),
                (
                    "src/main.rs",
                    "fn main() {\n    println!(\"{}\", env!(\"VERGEN_GIT_DESCRIBE\"));\n}\n",
                ),
                ("build.rs", include_str!("../build.rs")),
                (
                    "build_support/git_watch.rs",
                    include_str!("../build_support/git_watch.rs"),
                ),
            ];
            for (name, content) in files {
                let path = repo.work.join(name);
                fs::create_dir_all(path.parent().expect("parent")).expect("create directory");
                fs::write(path, content).expect("write crate file");
                repo.git(&["add", name]);
            }
            repo.commit("crate");
            repo.git(&["tag", "v1"]);
            Self { repo }
        }

        /// Build and run the crate, returning the version embedded in it.
        fn embedded(&self) -> String {
            let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
            let mut command = Command::new(cargo);
            isolate_git(&mut command);
            let output = command
                .current_dir(&self.repo.work)
                .args(["run", "--quiet", "--offline", "--target-dir"])
                .arg(self.repo.root.join("target"))
                // Keeps the caller's Cargo configuration out of the build.
                .env("CARGO_HOME", self.repo.root.join("cargo-home"))
                // Would replace the value under test.
                .env_remove("VERGEN_GIT_DESCRIBE")
                // Packaging sets this; a foreign target could not be run.
                .env_remove("CARGO_BUILD_TARGET")
                // Coverage runs instrument through these, with settings that
                // are meant for this workspace only.
                .env_remove("RUSTFLAGS")
                .env_remove("CARGO_ENCODED_RUSTFLAGS")
                .env_remove("RUSTC_WRAPPER")
                .env_remove("RUSTC_WORKSPACE_WRAPPER")
                .output()
                .expect("cargo runs");
            assert!(
                output.status.success(),
                "cargo run failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            stdout(output)
        }

        /// Build, and return the embedded version beside what git says now.
        fn step(&self, label: &str) -> (String, String) {
            let embedded = self.embedded();
            let described = self
                .repo
                .git(&["describe", "--tags", "--always", "--dirty"]);
            println!("{label}: embedded {embedded:?}, describe {described:?}");
            (embedded, described)
        }

        fn edit(&self) {
            fs::write(self.repo.work.join("file"), "two\n").expect("edit file");
        }
    }

    /// The whole chain with the real Cargo: what the built program reports
    /// after a sequence of git operations, including the ones that change
    /// `-dirty` without re-running the build script.
    #[test]
    fn the_built_program_reports_the_version_as_of_the_last_noticed_change() {
        let probe = Probe::new();
        let repo = &probe.repo;

        let (embedded, described) = probe.step("clean build");
        assert_eq!((embedded.as_str(), described.as_str()), ("v1", "v1"));

        probe.edit();
        repo.git(&["stash", "--quiet"]);
        let (embedded, described) = probe.step("edit, stash");
        assert_eq!((embedded.as_str(), described.as_str()), ("v1", "v1"));

        repo.git(&["stash", "pop", "--quiet"]);
        let (embedded, described) = probe.step("stash pop");
        assert_eq!((embedded.as_str(), described.as_str()), ("v1", "v1-dirty"));

        fs::write(repo.work.join("other"), "other\n").expect("write file");
        repo.git(&["add", "other"]);
        repo.commit("other");
        let (embedded, described) = probe.step("commit with the edit left");
        assert!(described.starts_with("v1-1-g"), "{described}");
        assert!(described.ends_with("-dirty"), "{described}");
        assert_eq!(embedded, described);
        let before_push = embedded;

        repo.git(&["stash", "push", "--quiet", "--", "file"]);
        let (embedded, described) = probe.step("stash push -- file");
        assert_eq!(embedded, before_push);
        assert_eq!(format!("{described}-dirty"), before_push);

        repo.commit("further");
        let (embedded, described) = probe.step("further commit");
        assert!(described.starts_with("v1-2-g"), "{described}");
        assert!(!described.ends_with("-dirty"), "{described}");
        assert_eq!(embedded, described);
    }

    #[test]
    fn nothing_is_watched_when_git_cannot_answer() {
        let repo = Repo::new();

        assert_eq!(paths_to_watch(&repo.work, |_| None), Vec::<PathBuf>::new());
    }
}
