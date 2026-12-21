// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A typed description of "the program could not be started".
//!
//! `portable-pty` reports a failed spawn as an `anyhow::Error` whose message,
//! for a program searched on `PATH`, lists every `PATH` entry. That is
//! environment content, so it must never reach the UI or the log. This module
//! reduces the failure to what a person needs: which kind of program, its name,
//! and a short reason.

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

use thiserror::Error;

/// Which program freminal was asked to start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnedProgramKind {
    /// The configured shell: a pane's shell override, `--shell`, or the
    /// default shell.
    Shell,
    /// An explicit program: `-e` or the positional command.
    Command,
}

impl fmt::Display for SpawnedProgramKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Shell => f.write_str("shell"),
            Self::Command => f.write_str("command"),
        }
    }
}

/// Why a program could not be started.
#[derive(Debug)]
pub enum SpawnFailureReason {
    /// The operating system refused. The error keeps its OS text, including
    /// the `(os error N)` suffix.
    Os(std::io::Error),
    /// The program path does not exist.
    NoSuchFile,
    /// A bare program name matched nothing on `PATH`.
    NotInPath,
    /// The program path is a directory.
    IsDirectory,
    /// The program path exists but has no execute permission.
    NotExecutable,
    /// Any other cause, reduced to the first line of the upstream message.
    Other(String),
}

impl fmt::Display for SpawnFailureReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Os(error) => fmt::Display::fmt(error, f),
            Self::NoSuchFile => f.write_str("does not exist"),
            Self::NotInPath => f.write_str("not found in PATH"),
            Self::IsDirectory => f.write_str("is a directory"),
            Self::NotExecutable => f.write_str("is not executable"),
            Self::Other(text) => f.write_str(text),
        }
    }
}

/// A shell or command that could not be started.
///
/// Every failure of the spawn call is reported this way, including setup
/// failures that happen before the program is executed (descriptor
/// duplication, `setsid`, the controlling terminal); the reason is then the
/// OS error.
///
/// It prints its reason, so it deliberately has no `source()`: a chain
/// formatter would otherwise print the reason twice.
#[derive(Debug, Error)]
#[error("could not start the {kind} \"{program}\": {reason}")]
pub struct SpawnFailure {
    kind: SpawnedProgramKind,
    program: String,
    reason: SpawnFailureReason,
}

impl SpawnFailure {
    /// Describe a failure to start `program`.
    #[must_use]
    pub const fn new(
        kind: SpawnedProgramKind,
        program: String,
        reason: SpawnFailureReason,
    ) -> Self {
        Self {
            kind,
            program,
            reason,
        }
    }

    /// Whether a shell or an explicit command failed to start.
    #[must_use]
    pub const fn kind(&self) -> SpawnedProgramKind {
        self.kind
    }

    /// The program as it was asked for (`argv[0]`, or the resolved shell).
    #[must_use]
    pub fn program(&self) -> &str {
        &self.program
    }

    /// Why it failed.
    #[must_use]
    pub const fn reason(&self) -> &SpawnFailureReason {
        &self.reason
    }
}

/// What the probe needs to explain a spawn failure, captured before the
/// command builder is consumed by the spawn.
#[derive(Debug)]
pub(crate) struct ProbeContext {
    /// The program exactly as it will be executed: `argv[0]`, or the shell.
    pub(crate) program: OsString,
    /// The directory the child starts in, when it exists.
    pub(crate) cwd: Option<PathBuf>,
    /// The `PATH` the child will see. Used to search, never to print.
    pub(crate) path_var: Option<OsString>,
}

impl ProbeContext {
    #[cfg(unix)]
    fn probe(&self) -> Option<SpawnFailureReason> {
        probe_program(&self.program, self.cwd.as_deref(), self.path_var.as_deref())
    }

    #[cfg(not(unix))]
    const fn probe(&self) -> Option<SpawnFailureReason> {
        let Self {
            program,
            cwd,
            path_var,
        } = self;
        let _ = (program, cwd, path_var);
        None
    }
}

/// Reduce a `portable-pty` spawn error chain to a [`SpawnFailure`].
///
/// `chain` is the error and its sources, outermost first (`anyhow::Error::chain`).
/// The reason is, in order: an `io::Error` found in the chain; on Unix, what the
/// probe finds out about the program path; otherwise the first line of the
/// outermost message (later lines list `PATH` entries).
pub(crate) fn from_spawn_error<'a>(
    kind: SpawnedProgramKind,
    chain: impl IntoIterator<Item = &'a (dyn std::error::Error + 'static)>,
    probe: &ProbeContext,
) -> SpawnFailure {
    let program = probe.program.to_string_lossy().into_owned();
    let chain: Vec<&(dyn std::error::Error + 'static)> = chain.into_iter().collect();

    let reason = chain
        .iter()
        .find_map(|error| error.downcast_ref::<std::io::Error>())
        .map(owned_io_error)
        .map(SpawnFailureReason::Os)
        .or_else(|| probe.probe())
        .unwrap_or_else(|| {
            let outermost = chain.first().map(ToString::to_string).unwrap_or_default();
            let first_line = outermost.lines().next().unwrap_or_default().trim();
            SpawnFailureReason::Other(if first_line.is_empty() {
                String::from("unknown error")
            } else {
                first_line.to_owned()
            })
        });

    SpawnFailure::new(kind, program, reason)
}

/// An owned copy of `error` that prints the same text. `io::Error` is not
/// `Clone`, and the chain it came from belongs to the caller.
fn owned_io_error(error: &std::io::Error) -> std::io::Error {
    error.raw_os_error().map_or_else(
        || std::io::Error::new(error.kind(), error.to_string()),
        std::io::Error::from_raw_os_error,
    )
}

/// What is at a candidate path.
#[cfg(unix)]
enum Candidate {
    Missing,
    Directory,
    NotExecutable,
    Executable,
}

#[cfg(unix)]
fn classify(path: &std::path::Path) -> Candidate {
    use nix::unistd::{AccessFlags, access};

    // Mirrors `portable-pty`'s own search: directory first, then `access`.
    if path.is_dir() {
        Candidate::Directory
    } else if access(path, AccessFlags::X_OK).is_ok() {
        Candidate::Executable
    } else if access(path, AccessFlags::F_OK).is_ok() {
        Candidate::NotExecutable
    } else {
        Candidate::Missing
    }
}

/// Explain why `program` cannot be executed, mirroring the lookup
/// `portable-pty` does on Unix before it forks: an absolute path or one
/// starting `./` or `../` is checked on its own, anything else is searched
/// through `path_var`.
///
/// Returns `None` when the program looks runnable (the failure is then
/// something the probe cannot see). The reason never contains `path_var`.
#[cfg(unix)]
fn probe_program(
    program: &std::ffi::OsStr,
    cwd: Option<&std::path::Path>,
    path_var: Option<&std::ffi::OsStr>,
) -> Option<SpawnFailureReason> {
    use std::path::{Component, Path};

    let exe = Path::new(program);

    let direct = exe.is_absolute()
        || matches!(
            exe.components().next(),
            Some(Component::CurDir | Component::ParentDir)
        );
    if direct {
        let resolved = if exe.is_absolute() {
            exe.to_path_buf()
        } else {
            cwd?.join(exe)
        };
        return match classify(&resolved) {
            Candidate::Missing => Some(SpawnFailureReason::NoSuchFile),
            Candidate::Directory => Some(SpawnFailureReason::IsDirectory),
            Candidate::NotExecutable => Some(SpawnFailureReason::NotExecutable),
            Candidate::Executable => None,
        };
    }

    let Some(path_var) = path_var else {
        return Some(SpawnFailureReason::NotInPath);
    };

    let mut found = None;
    for dir in std::env::split_paths(path_var) {
        let candidate = if dir.is_absolute() {
            dir.join(exe)
        } else if let Some(cwd) = cwd {
            cwd.join(dir).join(exe)
        } else {
            continue;
        };
        match classify(&candidate) {
            Candidate::Executable => return None,
            Candidate::Directory => {
                found.get_or_insert(SpawnFailureReason::IsDirectory);
            }
            Candidate::NotExecutable => {
                found.get_or_insert(SpawnFailureReason::NotExecutable);
            }
            Candidate::Missing => {}
        }
    }
    Some(found.unwrap_or(SpawnFailureReason::NotInPath))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os_not_found() -> SpawnFailureReason {
        SpawnFailureReason::Os(std::io::Error::from_raw_os_error(2))
    }

    fn context(program: &str) -> ProbeContext {
        ProbeContext {
            program: OsString::from(program),
            cwd: None,
            path_var: None,
        }
    }

    #[test]
    fn display_for_a_shell_names_the_program_and_the_os_error() {
        let failure = SpawnFailure::new(
            SpawnedProgramKind::Shell,
            String::from("/bin/zsh"),
            os_not_found(),
        );
        let text = failure.to_string();
        assert!(text.contains("shell"), "{text}");
        assert!(text.contains("/bin/zsh"), "{text}");
        assert!(text.contains("os error 2"), "{text}");
    }

    #[test]
    fn display_for_a_command_names_the_program_and_the_reason() {
        let failure = SpawnFailure::new(
            SpawnedProgramKind::Command,
            String::from("btop"),
            SpawnFailureReason::NotInPath,
        );
        let text = failure.to_string();
        assert!(text.contains("command"), "{text}");
        assert!(!text.contains("shell"), "{text}");
        assert!(text.contains("btop"), "{text}");
        assert!(text.contains("not found in PATH"), "{text}");
    }

    #[test]
    fn display_for_a_layout_pane_shell_override_names_the_program_and_the_reason() {
        let failure = SpawnFailure::new(
            SpawnedProgramKind::Shell,
            String::from("/opt/missing/fish"),
            SpawnFailureReason::NoSuchFile,
        );
        assert_eq!(
            failure.to_string(),
            "could not start the shell \"/opt/missing/fish\": does not exist"
        );
    }

    #[test]
    fn failure_has_no_source_so_chain_formatters_do_not_repeat_the_reason() {
        let failure = SpawnFailure::new(
            SpawnedProgramKind::Shell,
            String::from("sh"),
            os_not_found(),
        );
        assert!(std::error::Error::source(&failure).is_none());
    }

    #[test]
    fn accessors_return_what_was_given() {
        let failure = SpawnFailure::new(
            SpawnedProgramKind::Command,
            String::from("htop"),
            SpawnFailureReason::IsDirectory,
        );
        assert_eq!(failure.kind(), SpawnedProgramKind::Command);
        assert_eq!(failure.program(), "htop");
        assert!(matches!(failure.reason(), SpawnFailureReason::IsDirectory));
    }

    #[test]
    fn reason_display_texts() {
        assert_eq!(SpawnFailureReason::NoSuchFile.to_string(), "does not exist");
        assert_eq!(
            SpawnFailureReason::NotInPath.to_string(),
            "not found in PATH"
        );
        assert_eq!(
            SpawnFailureReason::IsDirectory.to_string(),
            "is a directory"
        );
        assert_eq!(
            SpawnFailureReason::NotExecutable.to_string(),
            "is not executable"
        );
        assert_eq!(
            SpawnFailureReason::Other(String::from("x")).to_string(),
            "x"
        );
    }

    #[test]
    fn io_error_in_the_chain_is_the_reason_and_keeps_its_os_text() {
        let error = anyhow::Error::from(std::io::Error::from_raw_os_error(2))
            .context("spawn failed")
            .context("outer");
        let failure =
            from_spawn_error(SpawnedProgramKind::Shell, error.chain(), &context("/bin/x"));
        let SpawnFailureReason::Os(os) = failure.reason() else {
            panic!("expected an OS reason, got {:?}", failure.reason());
        };
        assert_eq!(os.raw_os_error(), Some(2));
        assert!(failure.to_string().contains("os error 2"), "{failure}");
    }

    #[test]
    fn io_error_without_an_os_code_keeps_its_kind_and_text() {
        let error = anyhow::Error::from(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "denied by policy",
        ));
        let failure = from_spawn_error(SpawnedProgramKind::Shell, error.chain(), &context("sh"));
        let SpawnFailureReason::Os(os) = failure.reason() else {
            panic!("expected an OS reason, got {:?}", failure.reason());
        };
        assert_eq!(os.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(
            failure.to_string().contains("denied by policy"),
            "{failure}"
        );
    }

    #[test]
    fn io_error_wins_over_the_probe() {
        let error = anyhow::Error::from(std::io::Error::from_raw_os_error(2));
        // A bare name with no PATH would probe as "not found in PATH".
        let failure = from_spawn_error(SpawnedProgramKind::Command, error.chain(), &context("x"));
        assert!(matches!(failure.reason(), SpawnFailureReason::Os(_)));
    }

    /// A context whose program the probe cannot fault. The directory holding
    /// the program is returned so it outlives the test.
    #[cfg(unix)]
    fn executable_context() -> (ProbeContext, Option<freminal_common::test_temp::TempDir>) {
        use std::os::unix::fs::PermissionsExt;

        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let program = dir.path().join("runnable");
        std::fs::write(&program, b"#!/bin/sh\n").expect("write program");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("chmod program");
        let probe = ProbeContext {
            program: program.into_os_string(),
            cwd: None,
            path_var: None,
        };
        (probe, Some(dir))
    }

    #[cfg(not(unix))]
    fn executable_context() -> (ProbeContext, Option<freminal_common::test_temp::TempDir>) {
        let probe = ProbeContext {
            program: OsString::from("runnable"),
            cwd: None,
            path_var: None,
        };
        (probe, None)
    }

    #[test]
    fn only_the_first_line_of_an_unexplained_message_is_kept() {
        // An executable program leaves nothing for the probe to explain on
        // Unix; elsewhere the probe never explains anything.
        let (probe, _dir) = executable_context();

        let error =
            anyhow::anyhow!("  unable to start it \n  PATH entries: /secret/one:/secret/two");
        let failure = from_spawn_error(SpawnedProgramKind::Command, error.chain(), &probe);
        let SpawnFailureReason::Other(text) = failure.reason() else {
            panic!("expected Other, got {:?}", failure.reason());
        };
        assert_eq!(text, "unable to start it");
        assert!(!failure.to_string().contains("/secret"), "{failure}");
    }

    #[test]
    fn an_empty_unexplained_message_still_gives_a_reason() {
        let (probe, _dir) = executable_context();

        let error = anyhow::anyhow!("");
        let failure = from_spawn_error(SpawnedProgramKind::Shell, error.chain(), &probe);
        assert!(matches!(
            failure.reason(),
            SpawnFailureReason::Other(text) if text == "unknown error"
        ));
    }

    #[cfg(unix)]
    mod probe {
        use super::*;
        use std::ffi::OsStr;
        use std::os::unix::fs::PermissionsExt;
        use std::path::Path;

        fn write_file(path: &Path, mode: u32) {
            std::fs::write(path, b"#!/bin/sh\n").expect("write file");
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
                .expect("chmod file");
        }

        #[test]
        fn absolute_missing_path_is_no_such_file() {
            let dir = freminal_common::test_temp::tempdir().expect("tempdir");
            let missing = dir.path().join("absent");
            let reason = probe_program(missing.as_os_str(), None, None);
            assert!(matches!(reason, Some(SpawnFailureReason::NoSuchFile)));
        }

        #[test]
        fn absolute_directory_is_a_directory() {
            let dir = freminal_common::test_temp::tempdir().expect("tempdir");
            let reason = probe_program(dir.path().as_os_str(), None, None);
            assert!(matches!(reason, Some(SpawnFailureReason::IsDirectory)));
        }

        #[test]
        fn absolute_file_without_execute_bit_is_not_executable() {
            let dir = freminal_common::test_temp::tempdir().expect("tempdir");
            let file = dir.path().join("data");
            write_file(&file, 0o644);
            let reason = probe_program(file.as_os_str(), None, None);
            assert!(matches!(reason, Some(SpawnFailureReason::NotExecutable)));
        }

        #[test]
        fn absolute_executable_cannot_be_explained() {
            let dir = freminal_common::test_temp::tempdir().expect("tempdir");
            let file = dir.path().join("tool");
            write_file(&file, 0o755);
            assert!(probe_program(file.as_os_str(), None, None).is_none());
        }

        #[test]
        fn owner_only_executable_file_is_executable_for_its_owner() {
            let dir = freminal_common::test_temp::tempdir().expect("tempdir");
            let file = dir.path().join("tool");
            write_file(&file, 0o700);
            assert!(probe_program(file.as_os_str(), None, None).is_none());
        }

        #[test]
        fn dot_relative_path_is_resolved_against_the_cwd() {
            let dir = freminal_common::test_temp::tempdir().expect("tempdir");
            write_file(&dir.path().join("tool"), 0o755);
            assert!(probe_program(OsStr::new("./tool"), Some(dir.path()), None).is_none());
            assert!(matches!(
                probe_program(OsStr::new("./absent"), Some(dir.path()), None),
                Some(SpawnFailureReason::NoSuchFile)
            ));
        }

        #[test]
        fn dot_relative_path_without_a_cwd_cannot_be_explained() {
            assert!(probe_program(OsStr::new("./tool"), None, None).is_none());
        }

        #[test]
        fn bare_name_absent_from_path_is_not_in_path_and_does_not_print_path() {
            let one = freminal_common::test_temp::tempdir().expect("tempdir one");
            let two = freminal_common::test_temp::tempdir().expect("tempdir two");
            let path_var = std::env::join_paths([one.path(), two.path()]).expect("join paths");

            let probe = ProbeContext {
                program: OsString::from("freminal-absent-tool"),
                cwd: None,
                path_var: Some(path_var),
            };
            let error = anyhow::anyhow!("no luck");
            let failure = from_spawn_error(SpawnedProgramKind::Command, error.chain(), &probe);

            assert!(matches!(failure.reason(), SpawnFailureReason::NotInPath));
            let text = failure.to_string();
            assert!(!text.contains(&one.path().display().to_string()), "{text}");
            assert!(!text.contains(&two.path().display().to_string()), "{text}");
        }

        #[test]
        fn bare_name_present_without_execute_bit_is_not_executable() {
            let one = freminal_common::test_temp::tempdir().expect("tempdir one");
            let two = freminal_common::test_temp::tempdir().expect("tempdir two");
            write_file(&two.path().join("tool"), 0o644);
            let path_var = std::env::join_paths([one.path(), two.path()]).expect("join paths");
            let reason = probe_program(OsStr::new("tool"), None, Some(&path_var));
            assert!(matches!(reason, Some(SpawnFailureReason::NotExecutable)));
        }

        #[test]
        fn bare_name_that_is_a_directory_on_path_is_a_directory() {
            let one = freminal_common::test_temp::tempdir().expect("tempdir one");
            std::fs::create_dir(one.path().join("tool")).expect("mkdir");
            let path_var = std::env::join_paths([one.path()]).expect("join paths");
            let reason = probe_program(OsStr::new("tool"), None, Some(&path_var));
            assert!(matches!(reason, Some(SpawnFailureReason::IsDirectory)));
        }

        #[test]
        fn bare_name_with_a_later_executable_cannot_be_explained() {
            let one = freminal_common::test_temp::tempdir().expect("tempdir one");
            let two = freminal_common::test_temp::tempdir().expect("tempdir two");
            write_file(&one.path().join("tool"), 0o644);
            write_file(&two.path().join("tool"), 0o755);
            let path_var = std::env::join_paths([one.path(), two.path()]).expect("join paths");
            assert!(probe_program(OsStr::new("tool"), None, Some(&path_var)).is_none());
        }

        #[test]
        fn bare_name_with_no_path_is_not_in_path() {
            let reason = probe_program(OsStr::new("tool"), None, None);
            assert!(matches!(reason, Some(SpawnFailureReason::NotInPath)));
        }

        #[test]
        fn relative_path_entries_are_resolved_against_the_cwd() {
            let cwd = freminal_common::test_temp::tempdir().expect("tempdir");
            std::fs::create_dir(cwd.path().join("bin")).expect("mkdir");
            write_file(&cwd.path().join("bin").join("tool"), 0o755);
            assert!(
                probe_program(
                    OsStr::new("tool"),
                    Some(cwd.path()),
                    Some(OsStr::new("bin"))
                )
                .is_none()
            );
            // Without a cwd the relative entry is skipped.
            assert!(matches!(
                probe_program(OsStr::new("tool"), None, Some(OsStr::new("bin"))),
                Some(SpawnFailureReason::NotInPath)
            ));
        }
    }
}
