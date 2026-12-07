// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a pane runs, and what it does when its program ends.
//!
//! Every place that spawns a pane names itself with a [`PaneSpawnSite`] and
//! asks [`pane_spawn_choice`] what that pane runs and whether it is held open
//! when the program exits (`--hold`). The rules live in that one function, so
//! a new spawn site cannot quietly repeat the command-line command or hold the
//! wrong pane.
//!
//! The rest of the module is the vocabulary a held pane uses: the policy a
//! pane is spawned with ([`PaneExitPolicy`]), the signal its PTY thread sends
//! the GUI when the program ends ([`PaneDeath`]) and the line a held pane shows
//! (`held_exit_bytes`).

use freminal_common::args::Args;
use freminal_terminal_emulator::io::{ChildExitStatus, PaneProgram};

/// What a pane does when its child process exits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneExitPolicy {
    /// The pane closes (its tab closes when it was the last pane).
    Close,
    /// The pane stays open with the child's last output and a dim line saying
    /// how the child ended; the next key or paste that would go to the child
    /// closes it instead.
    Hold,
}

/// How the pane's child ended, as the PTY consumer thread reports it to the
/// GUI on the `pty_dead` channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneDeath {
    /// The pane had [`PaneExitPolicy::Close`]: the GUI closes it.
    Closed,
    /// The pane had [`PaneExitPolicy::Hold`]: the GUI keeps it open.  The PTY
    /// thread keeps serving the pane's other input (resize, scroll, search,
    /// selection) after sending this.
    Held,
}

/// Where a pane is being spawned from.
///
/// One variant per kind of spawn site, so [`pane_spawn_choice`] can decide from
/// the site alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneSpawnSite {
    /// The default first pane of the first window, opened when no layout or
    /// restored session applies (or one failed to resolve).
    Startup,
    /// The first pane of the first tab of the first window when a startup
    /// layout or a restored session builds it.
    StartupLayoutFirstPane,
    /// Any other pane built from a layout: the rest of a startup layout, a
    /// layout loaded from the menu, a layout's additional windows.
    LayoutPane,
    /// A new tab.
    NewTab,
    /// A split of an existing pane.
    Split,
    /// A new window opened from a running one (not one a layout builds).
    NewWindow,
}

/// What a freshly spawned pane runs and does on exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneSpawnChoice<'a> {
    /// What the child runs: the command-line command, or the shell.
    pub program: PaneProgram<'a>,
    /// What the pane does when the child exits.
    pub exit_policy: PaneExitPolicy,
}

/// What the pane spawned at `site` runs, and what it does when it ends.
///
/// - The command-line command (`freminal btop`, `freminal -e btop`) runs in the
///   [`PaneSpawnSite::Startup`] pane and nowhere else. With `--layout` the
///   trailing arguments are the layout's positionals, not a command, so
///   [`Args::startup_command`] is `None` and the fallback pane runs the shell.
///   Every other pane opens the user's shell (or its layout leaf's own).
/// - With `--hold` the first pane spawned at startup is held, whatever started
///   it: the default pane ([`PaneSpawnSite::Startup`]) or the first pane of a
///   startup layout or restored session
///   ([`PaneSpawnSite::StartupLayoutFirstPane`]). Every other pane closes when
///   its child exits.
#[must_use]
pub fn pane_spawn_choice(site: PaneSpawnSite, args: &Args) -> PaneSpawnChoice<'_> {
    let held_at_startup = if args.hold {
        PaneExitPolicy::Hold
    } else {
        PaneExitPolicy::Close
    };
    match site {
        PaneSpawnSite::Startup => PaneSpawnChoice {
            program: args
                .startup_command()
                .map_or(PaneProgram::Shell, PaneProgram::Command),
            exit_policy: held_at_startup,
        },
        PaneSpawnSite::StartupLayoutFirstPane => PaneSpawnChoice {
            program: PaneProgram::Shell,
            exit_policy: held_at_startup,
        },
        PaneSpawnSite::LayoutPane
        | PaneSpawnSite::NewTab
        | PaneSpawnSite::Split
        | PaneSpawnSite::NewWindow => PaneSpawnChoice {
            program: PaneProgram::Shell,
            exit_policy: PaneExitPolicy::Close,
        },
    }
}

/// How long a held pane whose read channel closed first waits for the
/// child-watcher's status before settling for "unknown".  The watcher reaps the
/// child as soon as it exits, so the wait ends at once in practice; the bound
/// only covers a status that never comes.
pub(super) const HELD_STATUS_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// The bytes a held pane feeds its own emulator when the child ends.
///
/// The line must read the same whatever state the program left behind, so it
/// is written in a known one:
///
/// - CAN (`0x18`) abandons a control, string or escape sequence the program
///   died in the middle of (it is ignored in the ground state), so the bytes
///   after it are not swallowed by it;
/// - a line break;
/// - SGR 0, so leftover reverse video, colours or other attributes do not
///   combine with the dim;
/// - `ESC ( B` designates US-ASCII into G0 and SI (`0x0F`) invokes G0 into GL,
///   so a program that left DEC special graphics (or the UK set) designated or
///   shifted out does not turn the letters into line-drawing glyphs;
/// - the status line dimmed with SGR 2, then SGR 0.
///
/// They are local output, written to the emulator and never to the PTY, so the
/// program cannot see them (and the recorder, which captures what the child
/// wrote, does not either).
#[must_use]
pub(super) fn held_exit_bytes(status: ChildExitStatus) -> Vec<u8> {
    format!(
        "\x18\r\n\x1b[0m\x1b(B\x0f\x1b[2m{}\x1b[0m",
        status.status_line()
    )
    .into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed_args(argv: &[&str]) -> Args {
        use clap::Parser as _;
        Args::parse_from(argv).with_execute_folded()
    }

    const ALL_SITES: [PaneSpawnSite; 6] = [
        PaneSpawnSite::Startup,
        PaneSpawnSite::StartupLayoutFirstPane,
        PaneSpawnSite::LayoutPane,
        PaneSpawnSite::NewTab,
        PaneSpawnSite::Split,
        PaneSpawnSite::NewWindow,
    ];

    /// Every site other than the startup default pane opens a shell, whatever
    /// the command line says.
    const SHELL_ONLY_SITES: [PaneSpawnSite; 5] = [
        PaneSpawnSite::StartupLayoutFirstPane,
        PaneSpawnSite::LayoutPane,
        PaneSpawnSite::NewTab,
        PaneSpawnSite::Split,
        PaneSpawnSite::NewWindow,
    ];

    /// Every site that is never held, whatever the command line says.
    const NEVER_HELD_SITES: [PaneSpawnSite; 4] = [
        PaneSpawnSite::LayoutPane,
        PaneSpawnSite::NewTab,
        PaneSpawnSite::Split,
        PaneSpawnSite::NewWindow,
    ];

    #[test]
    fn the_startup_pane_runs_the_command_line_command() {
        let args = parsed_args(&["freminal", "btop", "--utf-force"]);
        assert_eq!(
            pane_spawn_choice(PaneSpawnSite::Startup, &args).program,
            PaneProgram::Command(&["btop".to_owned(), "--utf-force".to_owned()])
        );
    }

    #[test]
    fn the_startup_pane_runs_the_command_given_with_dash_e() {
        let args = parsed_args(&["freminal", "-e", "nvim", "notes.md"]);
        assert_eq!(
            pane_spawn_choice(PaneSpawnSite::Startup, &args).program,
            PaneProgram::Command(&["nvim".to_owned(), "notes.md".to_owned()])
        );
    }

    #[test]
    fn the_startup_pane_without_a_command_runs_the_shell() {
        let args = parsed_args(&["freminal", "--shell", "/bin/zsh"]);
        assert_eq!(
            pane_spawn_choice(PaneSpawnSite::Startup, &args).program,
            PaneProgram::Shell
        );
    }

    /// The trailing arguments after `--layout` are the layout's `$1`, `$2`; the
    /// fallback pane for an unusable layout must not run them.
    #[test]
    fn the_startup_pane_with_a_layout_runs_the_shell_not_the_positionals() {
        let args = parsed_args(&["freminal", "--layout", "dev", "a", "b"]);
        assert_eq!(args.command, vec!["a".to_owned(), "b".to_owned()]);
        assert_eq!(
            pane_spawn_choice(PaneSpawnSite::Startup, &args).program,
            PaneProgram::Shell
        );
    }

    #[test]
    fn no_other_site_repeats_the_command() {
        for argv in [
            &["freminal", "btop"][..],
            &["freminal", "-e", "nvim", "notes.md"],
            &["freminal", "--hold", "-e", "make", "test"],
            &["freminal", "--layout", "dev", "a", "b"],
            &["freminal"],
        ] {
            let args = parsed_args(argv);
            for site in SHELL_ONLY_SITES {
                assert_eq!(
                    pane_spawn_choice(site, &args).program,
                    PaneProgram::Shell,
                    "{site:?} with {argv:?}"
                );
            }
        }
    }

    #[test]
    fn nothing_is_held_without_hold() {
        for argv in [
            &["freminal"][..],
            &["freminal", "btop"],
            &["freminal", "-e", "btop"],
            &["freminal", "--layout", "dev", "a"],
        ] {
            let args = parsed_args(argv);
            for site in ALL_SITES {
                assert_eq!(
                    pane_spawn_choice(site, &args).exit_policy,
                    PaneExitPolicy::Close,
                    "{site:?} with {argv:?}"
                );
            }
        }
    }

    /// With `--hold` exactly the first pane spawned at startup is held,
    /// whatever started it; nothing spawned later is.
    #[test]
    fn hold_holds_only_the_first_startup_pane() {
        for argv in [
            &["freminal", "--hold"][..],
            &["freminal", "--hold", "btop"],
            &["freminal", "--hold", "-e", "btop"],
            &[
                "freminal",
                "--app-id",
                "x",
                "--working-directory",
                "/tmp",
                "--hold",
                "-e",
                "btop",
            ],
            &["freminal", "--hold", "--layout", "dev", "a", "b"],
        ] {
            let args = parsed_args(argv);
            for site in [
                PaneSpawnSite::Startup,
                PaneSpawnSite::StartupLayoutFirstPane,
            ] {
                assert_eq!(
                    pane_spawn_choice(site, &args).exit_policy,
                    PaneExitPolicy::Hold,
                    "{site:?} with {argv:?}"
                );
            }
            for site in NEVER_HELD_SITES {
                assert_eq!(
                    pane_spawn_choice(site, &args).exit_policy,
                    PaneExitPolicy::Close,
                    "{site:?} with {argv:?}"
                );
            }
        }
    }

    #[test]
    fn the_held_line_starts_from_a_known_state_and_ends_reset() {
        let bytes = held_exit_bytes(ChildExitStatus::Exited(3));
        let text = String::from_utf8(bytes).expect("the held line is ASCII");
        assert_eq!(
            text,
            "\x18\r\n\x1b[0m\x1b(B\x0f\x1b[2m[process exited with status 3]\x1b[0m"
        );
    }
}
