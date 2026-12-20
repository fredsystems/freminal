// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The wording shown when a shell or command cannot be started.
//!
//! Every spawn site (first window, new window, tab, split, layout pane) words
//! its panel or toast through [`describe_spawn_error`], so the program and the
//! reason are named the same way everywhere and the word "shell" is only used
//! for a shell.

use freminal_terminal_emulator::error::InterfaceError;
use freminal_terminal_emulator::io::SpawnFailure;
use freminal_terminal_emulator::io::SpawnedProgramKind;
use freminal_terminal_emulator::io::pty::PtyInitError;

/// Title and detail text for a failed spawn.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct SpawnErrorText {
    /// Title for the first-window fatal-error panel.
    pub(super) fatal_title: &'static str,
    /// One-line description naming the program and the reason.
    pub(super) detail: String,
}

/// The typed failure carried by `error`, if it is a program that could not be
/// started.
fn find_failure(error: &anyhow::Error) -> Option<&SpawnFailure> {
    error.chain().find_map(|cause| {
        cause
            .downcast_ref::<InterfaceError>()
            .and_then(InterfaceError::spawn_failure)
            .or_else(|| {
                cause
                    .downcast_ref::<PtyInitError>()
                    .and_then(PtyInitError::spawn_failure)
            })
            .or_else(|| cause.downcast_ref::<SpawnFailure>())
    })
}

/// The messages of `error`'s chain joined with ": ", leaving out the internal
/// "failed to initialize PTY" link. Context links are kept.
fn chain_without_pty_init(error: &anyhow::Error) -> String {
    error
        .chain()
        .filter(|cause| {
            !matches!(
                cause.downcast_ref::<InterfaceError>(),
                Some(InterfaceError::PtyInit(_))
            )
        })
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

/// Word a spawn error for the user.
///
/// A program that could not be started names its kind, its name and the
/// reason. Any other failure (opening the PTY, for example) is reported as the
/// terminal not starting, with the full error chain.
pub(super) fn describe_spawn_error(error: &anyhow::Error) -> SpawnErrorText {
    find_failure(error).map_or_else(
        || SpawnErrorText {
            fatal_title: "Failed to start terminal",
            detail: format!(
                "The terminal could not be started: {}",
                chain_without_pty_init(error)
            ),
        },
        |failure| {
            let kind = failure.kind();
            let fatal_title = match kind {
                SpawnedProgramKind::Shell => "Failed to start shell",
                SpawnedProgramKind::Command => "Failed to start command",
            };
            SpawnErrorText {
                fatal_title,
                detail: format!(
                    "The {kind} \"{}\" could not be started: {}",
                    failure.program(),
                    failure.reason()
                ),
            }
        },
    )
}

/// The detail of the panel shown when no pane of a startup layout or restored
/// session could be started.
///
/// `last_pane_error` is the wording of the most recent pane failure, when
/// there was one.
pub(super) fn session_failure_detail(last_pane_error: Option<String>) -> String {
    last_pane_error.map_or_else(
        || {
            "No shell could be started for the restored session or \
             layout.\n\nThis usually means the shell program could not \
             be launched. Check your shell configuration, or try \
             launching with shell integration disabled \
             ([shell_integration] set_term_program = false)."
                .to_owned()
        },
        |detail| {
            format!(
                "No shell could be started for the restored session or layout.\n\n{detail}\n\n\
                 Check your shell configuration, or try launching with shell integration \
                 disabled ([shell_integration] set_term_program = false)."
            )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_terminal_emulator::io::SpawnFailureReason;

    fn failure_error(
        kind: SpawnedProgramKind,
        program: &str,
        reason: SpawnFailureReason,
    ) -> anyhow::Error {
        anyhow::Error::from(InterfaceError::from(PtyInitError::StartProgram(
            SpawnFailure::new(kind, program.to_owned(), reason),
        )))
    }

    #[test]
    fn a_shell_failure_names_the_shell_and_the_os_reason() {
        let error = failure_error(
            SpawnedProgramKind::Shell,
            "/bin/zsh",
            SpawnFailureReason::Os(std::io::Error::from_raw_os_error(2)),
        );
        let text = describe_spawn_error(&error);

        assert_eq!(text.fatal_title, "Failed to start shell");
        assert!(text.detail.contains("shell"), "{}", text.detail);
        assert!(text.detail.contains("/bin/zsh"), "{}", text.detail);
        assert!(text.detail.contains("os error 2"), "{}", text.detail);
        assert!(
            !text.detail.contains("failed to initialize PTY"),
            "{}",
            text.detail
        );
    }

    #[test]
    fn a_command_failure_says_command_never_shell() {
        let error = failure_error(
            SpawnedProgramKind::Command,
            "btop",
            SpawnFailureReason::NotInPath,
        );
        let text = describe_spawn_error(&error);

        assert_eq!(text.fatal_title, "Failed to start command");
        assert!(text.detail.contains("command"), "{}", text.detail);
        assert!(text.detail.contains("btop"), "{}", text.detail);
        assert!(text.detail.contains("not found in PATH"), "{}", text.detail);
        assert!(!text.detail.contains("shell"), "{}", text.detail);
    }

    #[test]
    fn a_layout_pane_shell_override_is_named() {
        let error = failure_error(
            SpawnedProgramKind::Shell,
            "/opt/missing/fish",
            SpawnFailureReason::NoSuchFile,
        );
        let text = describe_spawn_error(&error);

        assert!(text.detail.contains("/opt/missing/fish"), "{}", text.detail);
        assert!(text.detail.contains("does not exist"), "{}", text.detail);
    }

    #[test]
    fn a_failure_that_is_not_a_program_is_a_terminal_failure() {
        let error = anyhow::Error::from(InterfaceError::from(PtyInitError::Spawn(
            "failed to openpty".into(),
        )));
        let text = describe_spawn_error(&error);

        assert_eq!(text.fatal_title, "Failed to start terminal");
        assert!(text.detail.contains("failed to openpty"), "{}", text.detail);
        assert!(
            !text.detail.contains("failed to initialize PTY"),
            "{}",
            text.detail
        );
        assert_eq!(
            text.detail,
            "The terminal could not be started: portable_pty error: failed to openpty"
        );
    }

    #[test]
    fn the_program_appears_once() {
        let error = failure_error(
            SpawnedProgramKind::Shell,
            "/bin/zsh",
            SpawnFailureReason::NoSuchFile,
        );
        let text = describe_spawn_error(&error);

        assert_eq!(
            text.detail.matches("/bin/zsh").count(),
            1,
            "{}",
            text.detail
        );
    }

    #[test]
    fn a_failure_wrapped_in_context_is_still_found() {
        let error = failure_error(
            SpawnedProgramKind::Command,
            "btop",
            SpawnFailureReason::NotInPath,
        )
        .context("spawning the tab");
        let text = describe_spawn_error(&error);

        assert_eq!(text.fatal_title, "Failed to start command");
        assert_eq!(text.detail.matches("btop").count(), 1, "{}", text.detail);
    }

    #[test]
    fn the_session_panel_includes_the_last_pane_error() {
        let detail = session_failure_detail(Some("The shell \"/x\" could not be started".into()));

        assert!(detail.contains("\"/x\" could not be started"), "{detail}");
        assert!(detail.contains("set_term_program = false"), "{detail}");
    }

    #[test]
    fn the_session_panel_without_a_pane_error_keeps_the_generic_text() {
        let detail = session_failure_detail(None);

        assert!(detail.contains("This usually means"), "{detail}");
        assert!(detail.contains("set_term_program = false"), "{detail}");
    }
}
