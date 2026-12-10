// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! How a pane's child process ended, and the one line that says so.

use portable_pty::ExitStatus;

/// How the child process of a pane ended.
///
/// The child-watcher thread builds one from the status `wait` returns and
/// sends it to the PTY consumer thread; a pane that is held open after its
/// command exits prints [`ChildExitStatus::status_line`] as its last line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildExitStatus {
    /// The process called `exit` (or returned from `main`) with this code.
    Exited(u32),
    /// The process was terminated by this signal number (Unix only).
    Signalled(i32),
    /// The status is not known: waiting on the child failed, or the platform
    /// reported a signal death without its number.
    Unknown,
}

impl ChildExitStatus {
    /// Classify a status reported by the PTY layer.
    #[must_use]
    pub fn from_exit_status(status: &ExitStatus) -> Self {
        match (status.signal_number(), status.signal()) {
            (Some(number), _) => Self::Signalled(number),
            (None, Some(_)) => Self::Unknown,
            (None, None) => Self::Exited(status.exit_code()),
        }
    }

    /// The text of the line a held pane shows after its command ends,
    /// without any styling or line break.
    ///
    /// - `[process exited with status N]` for an exit code;
    /// - `[process exited with signal SIGTERM]` for a signal nix can name
    ///   (Unix only);
    /// - `[process exited with signal N]` for a signal number it cannot name;
    /// - `[process exited]` when the status is unknown.
    #[must_use]
    pub fn status_line(&self) -> String {
        match *self {
            Self::Exited(code) => format!("[process exited with status {code}]"),
            Self::Signalled(number) => signal_name(number).map_or_else(
                || format!("[process exited with signal {number}]"),
                |name| format!("[process exited with signal {name}]"),
            ),
            Self::Unknown => String::from("[process exited]"),
        }
    }
}

/// The conventional name (`SIGTERM`) of a signal number, if the platform's
/// signal table has one.
#[cfg(unix)]
fn signal_name(number: i32) -> Option<&'static str> {
    nix::sys::signal::Signal::try_from(number)
        .ok()
        .map(nix::sys::signal::Signal::as_str)
}

/// Non-Unix platforms report no signals, so there is no name to give.
#[cfg(not(unix))]
const fn signal_name(_number: i32) -> Option<&'static str> {
    None
}

#[cfg(test)]
mod tests {
    use super::ChildExitStatus;
    use portable_pty::ExitStatus;

    #[test]
    fn exit_code_line() {
        assert_eq!(
            ChildExitStatus::Exited(3).status_line(),
            "[process exited with status 3]"
        );
        assert_eq!(
            ChildExitStatus::Exited(0).status_line(),
            "[process exited with status 0]"
        );
    }

    #[cfg(unix)]
    #[test]
    fn named_signal_line() {
        assert_eq!(
            ChildExitStatus::Signalled(15).status_line(),
            "[process exited with signal SIGTERM]"
        );
    }

    #[test]
    fn unnamed_signal_line() {
        // No platform names signal 0 or a number far above the signal table.
        assert_eq!(
            ChildExitStatus::Signalled(9999).status_line(),
            "[process exited with signal 9999]"
        );
    }

    #[test]
    fn unknown_line() {
        assert_eq!(ChildExitStatus::Unknown.status_line(), "[process exited]");
    }

    #[test]
    fn classifies_an_exit_code() {
        assert_eq!(
            ChildExitStatus::from_exit_status(&ExitStatus::with_exit_code(42)),
            ChildExitStatus::Exited(42)
        );
    }

    #[test]
    fn a_signal_without_a_number_is_unknown() {
        assert_eq!(
            ChildExitStatus::from_exit_status(&ExitStatus::with_signal("Terminated")),
            ChildExitStatus::Unknown
        );
    }

    #[cfg(unix)]
    #[test]
    fn classifies_a_unix_signal_death() {
        use std::os::unix::process::ExitStatusExt;

        let status = ExitStatus::from(std::process::ExitStatus::from_raw(15));
        assert_eq!(
            ChildExitStatus::from_exit_status(&status),
            ChildExitStatus::Signalled(15)
        );
    }
}
