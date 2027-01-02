// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a pane does when its program ends.
//!
//! The policy a pane is spawned with ([`PaneExitPolicy`]), the signal its PTY
//! thread sends the GUI when the program ends ([`PaneDeath`]) and the line a
//! held pane shows (`held_exit_bytes`). Which pane gets which policy is
//! decided in [`pane_spawn_site`](super::pane_spawn_site).

use crossbeam_channel::Receiver;
use freminal_terminal_emulator::io::ChildExitStatus;

/// What a pane does when its child process exits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneExitPolicy {
    /// The pane closes (its tab closes when it was the last pane, and its
    /// window when that was the last tab).  If the user declines to close the
    /// window, the pane is kept as with [`PaneExitPolicy::Hold`].
    Close,
    /// The pane stays open with the child's last output and a dim line saying
    /// how the child ended; the next key or paste that would go to the child
    /// closes it instead.
    Hold,
}

/// Whether a pane's program was ever sent input.
///
/// Input is what the user gives the program: bytes from a key, a paste, a
/// recalled or startup command, or the mouse. Its own output, window focus,
/// resizes and the terminal's replies to its queries are not input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildInput {
    /// The program ended without having been sent any.
    Never,
    /// The program was sent some.
    Received,
}

/// How the pane's child ended, as the PTY consumer thread reports it to the
/// GUI on the `pty_dead` channel.
///
/// The thread keeps serving the pane's other input (resize, scroll, search,
/// selection) after sending either, until the GUI drops the pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneDeath {
    /// The pane had [`PaneExitPolicy::Close`]: the GUI closes it.
    Closed(ChildInput),
    /// The pane had [`PaneExitPolicy::Hold`]: the GUI keeps it open.
    Held(ChildInput),
}

/// How long a held pane whose read channel closed first waits for the
/// child-watcher's status before settling for "unknown".  The watcher reaps the
/// child as soon as it exits, so the wait ends at once in practice; the bound
/// only covers a status that never comes.
pub(super) const HELD_STATUS_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// How a child ended whose pane was told to close, kept in case the user
/// declines to close the window and the pane has to show it after all.
pub(super) enum UnshownExit {
    /// The child watcher has reported.
    Known(ChildExitStatus),
    /// The read channel closed before the watcher reported on this one.
    Outstanding(Receiver<ChildExitStatus>),
}

impl UnshownExit {
    /// The status to show, waiting no longer than `limit` for an outstanding
    /// one.
    ///
    /// A closing pane does not wait for it, because that would delay the close.
    /// It is looked for here, once the pane is kept and has to show it.
    pub(super) fn into_status(self, limit: std::time::Duration) -> ChildExitStatus {
        match self {
            Self::Known(status) => status,
            Self::Outstanding(watcher) => watcher
                .recv_timeout(limit)
                .unwrap_or(ChildExitStatus::Unknown),
        }
    }
}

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

    #[test]
    fn the_held_line_starts_from_a_known_state_and_ends_reset() {
        let bytes = held_exit_bytes(ChildExitStatus::Exited(3));
        let text = String::from_utf8(bytes).expect("the held line is ASCII");
        assert_eq!(
            text,
            "\x18\r\n\x1b[0m\x1b(B\x0f\x1b[2m[process exited with status 3]\x1b[0m"
        );
    }

    /// The sender waits, so that the status is asked for before it is there.
    /// The limit is far beyond that, so a slow machine cannot fail this.
    #[test]
    fn an_outstanding_status_is_waited_for() {
        let (watcher, outstanding) = crossbeam_channel::bounded(1);
        let sender = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            watcher.send(ChildExitStatus::Exited(9))
        });

        let status =
            UnshownExit::Outstanding(outstanding).into_status(std::time::Duration::from_secs(30));

        assert_eq!(status, ChildExitStatus::Exited(9));
        assert_eq!(sender.join().expect("the sender ends"), Ok(()));
    }

    #[test]
    fn a_status_that_never_comes_is_unknown() {
        let (_watcher, outstanding) = crossbeam_channel::bounded(1);

        let status = UnshownExit::Outstanding(outstanding).into_status(std::time::Duration::ZERO);

        assert_eq!(status, ChildExitStatus::Unknown);
    }
}
