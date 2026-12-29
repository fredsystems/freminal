// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! How one pane's child process is spawned.

use std::collections::HashMap;
use std::path::Path;

use freminal_common::term_name::TermName;

use super::shell_features::SudoTerminfo;
use super::term_program_env::TermProgramEnv;

/// What a pane's child process runs.
///
/// A command given on the command line belongs to the pane that command line
/// opened, not to every pane the process spawns later, so the choice is made
/// per spawn by the caller rather than read from the arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneProgram<'a> {
    /// The user's shell: the pane's shell override, else `--shell`, else the
    /// default shell.
    Shell,
    /// This program and its arguments (the first element is the program).  The
    /// shell override and `--shell` do not apply.  An empty slice names no
    /// program and behaves like [`PaneProgram::Shell`].
    Command(&'a [String]),
}

/// The command and shell a [`PaneProgram`] resolves to, in the shape the PTY
/// spawn configuration takes.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ResolvedProgram {
    /// The explicit program and its arguments, when there is one.
    pub(crate) command: Option<(String, Vec<String>)>,
    /// The shell executable to start when there is no explicit command.
    pub(crate) shell: Option<String>,
}

impl PaneProgram<'_> {
    /// Resolve this program against the pane's shell override and the
    /// command-line `--shell`.
    ///
    /// A command wins over both shells.  Otherwise a pane's own shell override
    /// (a layout leaf's `shell`) wins over `--shell`; with neither the default
    /// shell is used (`shell` is `None`).
    pub(crate) fn resolve(
        self,
        shell_override: Option<&str>,
        cli_shell: Option<&str>,
    ) -> ResolvedProgram {
        if let Self::Command([program, arguments @ ..]) = self {
            return ResolvedProgram {
                command: Some((program.clone(), arguments.to_vec())),
                shell: None,
            };
        }
        ResolvedProgram {
            command: None,
            shell: shell_override.or(cli_shell).map(ToOwned::to_owned),
        }
    }
}

/// The per-pane values that shape the environment a pane's child is spawned in.
///
/// Everything here comes from the pane's own configuration (its layout leaf, the
/// `[shell]` and `[shell_integration]` sections) and from the caller's choice of
/// [`PaneProgram`], rather than from the command line, which
/// `TerminalEmulator::new` reads only for `--shell`.  It is turned into the
/// spawn configuration handed to the PTY (`PtySpawnConfig`) once `--shell` has
/// been folded in.
#[derive(Clone, Copy)]
pub struct PaneSpawnEnv<'a> {
    /// What the child runs: a command, or the shell.
    pub program: PaneProgram<'a>,
    /// Working directory for the child process.
    pub cwd: Option<&'a Path>,
    /// Extra environment variables to set on the child process.
    pub extra_env: Option<&'a HashMap<String, String>>,
    /// Shell executable chosen by the caller (the pane's own, or a configured
    /// one); takes precedence over `--shell` and is ignored when `program` is a
    /// command.
    pub shell_override: Option<&'a str>,
    /// Whether to set `TERM_PROGRAM` / `TERM_PROGRAM_VERSION` on the child and
    /// inject the shell-integration scripts.  Driven by
    /// `config.shell_integration.set_term_program`.
    pub term_program: TermProgramEnv,
    /// Whether the shell-integration `sudo` wrapper that preserves `TERMINFO` is
    /// on; only takes effect when shell integration is injected.
    pub sudo_terminfo: SudoTerminfo,
    /// The pane's resolved `TERM` (see [`TermName::resolve`]): set on the child
    /// and reported by XTGETTCAP `TN`, so the two cannot disagree.
    pub term: &'a TermName,
}

#[cfg(test)]
mod tests {
    use super::{PaneProgram, ResolvedProgram};

    fn strings(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|p| (*p).to_owned()).collect()
    }

    #[test]
    fn command_runs_the_program_with_its_arguments() {
        let command = strings(&["nvim", "-u", "NONE", "notes.md"]);
        let resolved = PaneProgram::Command(&command).resolve(None, None);
        assert_eq!(
            resolved,
            ResolvedProgram {
                command: Some(("nvim".to_owned(), strings(&["-u", "NONE", "notes.md"]))),
                shell: None,
            }
        );
    }

    #[test]
    fn command_wins_over_shell_override_and_cli_shell() {
        let command = strings(&["btop"]);
        let resolved =
            PaneProgram::Command(&command).resolve(Some("/bin/override"), Some("/bin/cli"));
        assert_eq!(resolved.command, Some(("btop".to_owned(), Vec::new())));
        assert_eq!(resolved.shell, None);
    }

    #[test]
    fn shell_uses_the_override_before_the_cli_shell() {
        let resolved = PaneProgram::Shell.resolve(Some("/bin/override"), Some("/bin/cli"));
        assert_eq!(resolved.command, None);
        assert_eq!(resolved.shell.as_deref(), Some("/bin/override"));
    }

    #[test]
    fn shell_uses_the_cli_shell_without_an_override() {
        let resolved = PaneProgram::Shell.resolve(None, Some("/bin/cli"));
        assert_eq!(resolved.command, None);
        assert_eq!(resolved.shell.as_deref(), Some("/bin/cli"));
    }

    #[test]
    fn shell_falls_back_to_the_default_shell() {
        let resolved = PaneProgram::Shell.resolve(None, None);
        assert_eq!(
            resolved,
            ResolvedProgram {
                command: None,
                shell: None,
            }
        );
    }

    #[test]
    fn empty_command_behaves_like_the_shell() {
        let resolved = PaneProgram::Command(&[]).resolve(Some("/bin/override"), Some("/bin/cli"));
        assert_eq!(resolved.command, None);
        assert_eq!(resolved.shell.as_deref(), Some("/bin/override"));
    }
}
