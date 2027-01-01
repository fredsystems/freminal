// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Refusing to run while a build is using the worktree.
//!
//! Two checks, because each covers what the other cannot. The process list
//! names the build in the way, before any work is done. Cargo's own lock files,
//! held during the deletion, keep a build from starting after that check.

use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};

use color_eyre::{
    eyre::{bail, Context},
    Result,
};

/// One running process, as `/proc` describes it.
#[derive(Clone, Debug)]
struct Process {
    pid: u32,
    /// The program file it runs, or its first argument when that is unreadable.
    /// A command line can merely mention cargo, as a shell running `grep cargo`
    /// does; this cannot.
    program: PathBuf,
    cwd: Option<PathBuf>,
    args: Vec<String>,
}

/// Fail when a cargo or rustc process is working in `worktree`.
pub(super) fn ensure_no_live_build(worktree: &Path) -> Result<()> {
    let processes = running_processes(Path::new("/proc"))?;
    let live = live_builds(&processes, worktree, std::process::id());
    if live.is_empty() {
        return Ok(());
    }
    let list: Vec<String> = live
        .iter()
        .map(|process| format!("  pid {}: {}", process.pid, process.program.display()))
        .collect();
    bail!(
        "a build is running in {}; try again when it has finished:\n{}",
        worktree.display(),
        list.join("\n")
    );
}

/// The processes that are build tools and are working in `worktree`.
fn live_builds<'a>(processes: &'a [Process], worktree: &Path, own_pid: u32) -> Vec<&'a Process> {
    processes
        .iter()
        .filter(|process| process.pid != own_pid)
        .filter(|process| is_build_tool(&process.program))
        .filter(|process| {
            process
                .cwd
                .as_ref()
                .is_some_and(|cwd| cwd.starts_with(worktree))
                || process.args.iter().any(|arg| mentions(arg, worktree))
        })
        .collect()
}

/// Whether the program file is cargo, a cargo subcommand or a compiler.
///
/// A Nix wrapper runs the real program as `.name-wrapped`.
fn is_build_tool(program: &Path) -> bool {
    let Some(name) = program.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    // The kernel adds this when the file was replaced while running.
    let name = name.trim_end_matches(" (deleted)");
    let name = name.trim_start_matches('.').trim_end_matches("-wrapped");
    name == "cargo"
        || name.starts_with("cargo-")
        || ["rustc", "rustdoc", "clippy-driver"].contains(&name)
}

/// Whether `arg` contains `worktree` as a whole path, so that
/// `/src/freminal-2/x` does not count as a mention of `/src/freminal`.
///
/// What comes before is not checked, because a flag can touch the path
/// (`-L/src/freminal/x`). At worst that refuses a run that was safe.
fn mentions(arg: &str, worktree: &Path) -> bool {
    let Some(worktree) = worktree.to_str() else {
        return false;
    };
    arg.match_indices(worktree).any(|(at, _)| {
        let rest = &arg[at + worktree.len()..];
        !rest.starts_with(|next: char| next.is_alphanumeric() || "-_.".contains(next))
    })
}

/// Read the process list from `proc`. Processes that end meanwhile are skipped.
fn running_processes(proc: &Path) -> Result<Vec<Process>> {
    let entries = fs::read_dir(proc).wrap_err_with(|| {
        format!(
            "cannot tell whether a build is running without {}",
            proc.display()
        )
    })?;
    let mut processes = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        let dir = entry.path();
        let args: Vec<String> = fs::read(dir.join("cmdline"))
            .unwrap_or_default()
            .split(|byte| *byte == 0)
            .map(|arg| String::from_utf8_lossy(arg).into_owned())
            .collect();
        // Another user's program link is unreadable; its command line is not.
        let program = fs::read_link(dir.join("exe"))
            .ok()
            .or_else(|| args.first().map(PathBuf::from));
        if let Some(program) = program {
            processes.push(Process {
                pid,
                program,
                cwd: fs::read_link(dir.join("cwd")).ok(),
                args,
            });
        }
    }
    Ok(processes)
}

/// The files cargo locks for the length of a build, in `target/debug`.
const CARGO_LOCKS: [&str; 3] = [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];

/// Cargo's locks on a build directory, held until dropped. A cargo started
/// meanwhile waits for them.
#[derive(Debug)]
pub(super) struct BuildLock {
    _files: Vec<File>,
}

impl BuildLock {
    /// Take every lock file that exists, or fail if a build holds one.
    pub(super) fn take(debug_dir: &Path) -> Result<Self> {
        let mut files = Vec::new();
        for path in CARGO_LOCKS.map(|name| debug_dir.join(name)) {
            if !path.exists() {
                continue;
            }
            let file = File::options()
                .read(true)
                .write(true)
                .open(&path)
                .wrap_err_with(|| format!("failed to open {}", path.display()))?;
            match file.try_lock() {
                Ok(()) => files.push(file),
                Err(TryLockError::WouldBlock) => {
                    bail!("a build holds {}; nothing was deleted", path.display())
                }
                Err(TryLockError::Error(error)) => {
                    return Err(error)
                        .wrap_err_with(|| format!("failed to lock {}", path.display()))
                }
            }
        }
        if files.is_empty() {
            bail!("no cargo lock file in {}", debug_dir.display());
        }
        Ok(Self { _files: files })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARGO: &str = "/nix/store/qifdq8ig-rust-default-1.101.0/bin/cargo";
    const RUSTC: &str = "/nix/store/qifdq8ig-rust-default-1.101.0/bin/rustc";
    const TREE: &str = "/src/freminal";

    fn process(program: &str, cwd: &str, args: &[&str]) -> Process {
        Process {
            pid: 7,
            program: PathBuf::from(program),
            cwd: Some(PathBuf::from(cwd)),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        }
    }

    fn is_live(process: Process) -> bool {
        !live_builds(&[process], Path::new(TREE), 1).is_empty()
    }

    #[test]
    fn a_build_in_the_worktree_is_live() {
        assert!(is_live(process(CARGO, TREE, &["cargo", "test"])));
        assert!(is_live(process(CARGO, "/src/freminal/xtask", &["cargo"])));
        // Compiling a dependency: started elsewhere, writing into the tree.
        for arg in [
            "/src/freminal/target/debug/build/serde/0/out",
            "--out-dir=/src/freminal/target",
            "-Ldependency=/src/freminal/target/debug",
            "--remap-path-prefix=/src/freminal=.",
        ] {
            assert!(is_live(process(RUSTC, "/registry/serde", &["rustc", arg])));
        }
        assert!(is_live(process(
            "/home/u/.rustup/toolchains/stable/bin/clippy-driver",
            TREE,
            &[]
        )));
        assert!(is_live(process(
            "/nix/store/x-cargo-nextest/bin/.cargo-nextest-wrapped",
            TREE,
            &[]
        )));
    }

    #[test]
    fn a_build_in_another_worktree_is_not() {
        assert!(!is_live(process(
            CARGO,
            "/src/freminal-262",
            &["cargo", "--manifest-path", "/src/freminal-262/Cargo.toml"]
        )));
        assert!(!is_live(process(RUSTC, "/", &["/src/freminal-262/target"])));
    }

    #[test]
    fn a_shell_that_only_mentions_cargo_is_not() {
        assert!(!is_live(process(
            "/nix/store/abc-zsh-5.9/bin/zsh",
            TREE,
            &["zsh", "-c", "pgrep -f 'cargo|rustc' /src/freminal", CARGO]
        )));
        assert!(!is_live(process("/nix/store/x/bin/cargohold", TREE, &[])));
    }

    #[test]
    fn this_process_is_not_a_build_in_the_way() {
        let own = process(CARGO, TREE, &[]);
        assert!(live_builds(&[own], Path::new(TREE), 7).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn processes_are_read_from_the_proc_layout() {
        use std::os::unix::fs::symlink;
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let proc = dir.path();
        fs::create_dir(proc.join("42")).unwrap();
        symlink(CARGO, proc.join("42/exe")).unwrap();
        symlink(TREE, proc.join("42/cwd")).unwrap();
        fs::write(proc.join("42/cmdline"), "cargo\0build\0").unwrap();
        // Another user's: only the command line is readable.
        fs::create_dir(proc.join("43")).unwrap();
        fs::write(proc.join("43/cmdline"), "rustc\0/src/freminal/x.rs\0").unwrap();
        // A kernel thread, and an entry that is not a process.
        fs::create_dir(proc.join("44")).unwrap();
        fs::create_dir(proc.join("sys")).unwrap();

        let processes = running_processes(proc).unwrap();
        let live = live_builds(&processes, Path::new(TREE), 1);
        let mut pids: Vec<u32> = live.iter().map(|process| process.pid).collect();
        pids.sort_unstable();
        assert_eq!(pids, [42, 43]);
    }

    #[test]
    fn a_missing_process_list_is_an_error() {
        assert!(running_processes(Path::new("/no/such/proc")).is_err());
    }

    #[test]
    fn a_lock_held_by_a_build_is_refused() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        assert!(BuildLock::take(dir.path()).is_err(), "no lock file at all");
        let build = File::create(dir.path().join(".cargo-build-lock")).unwrap();
        build.lock().unwrap();
        assert!(BuildLock::take(dir.path()).is_err());
        build.unlock().unwrap();
        assert!(BuildLock::take(dir.path()).is_ok());
    }
}
