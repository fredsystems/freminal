// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Diagnosis of a windowing exit caused by exhausted in-flight file
//! descriptors.
//!
//! The Wayland connection passes file descriptors to the compositor over a
//! unix socket with `SCM_RIGHTS`. The kernel refuses that send with
//! `ETOOMANYREFS` once the user's in-flight descriptors exceed the sender's
//! `RLIMIT_NOFILE` soft limit, which happens when some other program has
//! stopped draining its sockets. libwayland then treats the connection as
//! dead, and winit's event loop reports the failed flush only as
//! `ExitFailure(1)`: the errno is lost.
//!
//! After the windowing run has failed, [`probe_fd_passing`] repeats the
//! condition on a private socketpair so the cause can be named, and
//! [`describe_run_failure`] turns the outcome into the message to log. The
//! probe is only worth running once the run has already failed.

/// What happened when the probe tried to pass one file descriptor over a
/// fresh socketpair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FdPassOutcome {
    /// The descriptor was sent. The in-flight limit is not the problem.
    Delivered,
    /// The kernel refused the send with `ETOOMANYREFS`: too many descriptors
    /// are in flight for this user.
    TooManyInFlight,
    /// The probe could not be completed for another reason (socketpair
    /// creation failed, or the send failed with a different errno).
    Failed,
    /// This platform does not pass descriptors in a way the probe can test.
    Unsupported,
}

/// Actionable explanation used when the probe reports
/// [`FdPassOutcome::TooManyInFlight`].
const TOO_MANY_IN_FLIGHT_MESSAGE: &str = "Wayland connection failed: too many file descriptors \
     are in flight for this user; another program is holding them (check for a client that \
     has stopped reading, such as an input-sharing tool)";

/// Build the log message for a failed windowing run.
///
/// `original` is the error the run returned. Only
/// [`FdPassOutcome::TooManyInFlight`] changes the message: it names the
/// condition and keeps the original error after it. Every other outcome
/// leaves the original error exactly as it was reported before.
#[must_use]
pub fn describe_run_failure(original: &str, outcome: FdPassOutcome) -> String {
    match outcome {
        FdPassOutcome::TooManyInFlight => {
            format!("{TOO_MANY_IN_FLIGHT_MESSAGE} (original error: {original})")
        }
        FdPassOutcome::Delivered | FdPassOutcome::Failed | FdPassOutcome::Unsupported => {
            format!("Failed to run terminal emulator: {original}")
        }
    }
}

/// Try to pass one descriptor over a fresh unix socketpair with `SCM_RIGHTS`.
///
/// The descriptor sent is a duplicate of one end of the pair, so the probe
/// holds nothing beyond its own sockets; everything it opened is closed (and
/// the in-flight descriptor reclaimed) when this function returns.
#[cfg(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
))]
#[must_use]
pub fn probe_fd_passing() -> FdPassOutcome {
    use nix::sys::socket::{
        AddressFamily, ControlMessage, MsgFlags, SockFlag, SockType, UnixAddr, sendmsg, socketpair,
    };
    use std::io::IoSlice;
    use std::os::fd::AsRawFd;

    let Ok((sender, _receiver)) = socketpair(
        AddressFamily::Unix,
        SockType::Stream,
        None,
        SockFlag::SOCK_CLOEXEC,
    ) else {
        return FdPassOutcome::Failed;
    };
    let Ok(passed) = sender.try_clone() else {
        return FdPassOutcome::Failed;
    };

    let payload = [0_u8];
    let fds = [passed.as_raw_fd()];
    classify_send(sendmsg::<UnixAddr>(
        sender.as_raw_fd(),
        &[IoSlice::new(&payload)],
        &[ControlMessage::ScmRights(&fds)],
        MsgFlags::empty(),
        None,
    ))
}

/// The outcome the probe reports for the result of its one `sendmsg`.
///
/// Only `ETOOMANYREFS` is the in-flight limit; any other errno is a probe
/// failure, not a diagnosis.
#[cfg(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
))]
const fn classify_send(result: nix::Result<usize>) -> FdPassOutcome {
    use nix::errno::Errno;

    match result {
        Ok(_) => FdPassOutcome::Delivered,
        Err(Errno::ETOOMANYREFS) => FdPassOutcome::TooManyInFlight,
        Err(_) => FdPassOutcome::Failed,
    }
}

/// Platforms without a Wayland-style descriptor-passing connection have
/// nothing to probe.
#[cfg(not(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
)))]
#[must_use]
pub const fn probe_fd_passing() -> FdPassOutcome {
    FdPassOutcome::Unsupported
}

/// Probe the system and build the log message for a failed windowing run.
///
/// Call this only when the run returned an error.
#[must_use]
pub fn diagnose_run_failure(original: &str) -> String {
    describe_run_failure(original, probe_fd_passing())
}

#[cfg(test)]
mod tests {
    use super::{FdPassOutcome, describe_run_failure};

    const ORIGINAL: &str =
        "failed to create event loop: event loop exited with error: Exit Failure: 1";

    #[test]
    fn too_many_in_flight_names_the_condition_and_keeps_the_original() {
        let msg = describe_run_failure(ORIGINAL, FdPassOutcome::TooManyInFlight);
        assert!(msg.contains("Wayland connection failed"), "{msg}");
        assert!(
            msg.contains("too many file descriptors are in flight"),
            "{msg}"
        );
        assert!(msg.contains("stopped reading"), "{msg}");
        assert!(msg.contains(ORIGINAL), "{msg}");
    }

    #[test]
    fn every_other_outcome_leaves_the_original_error_unchanged() {
        let expected = format!("Failed to run terminal emulator: {ORIGINAL}");
        for outcome in [
            FdPassOutcome::Delivered,
            FdPassOutcome::Failed,
            FdPassOutcome::Unsupported,
        ] {
            assert_eq!(describe_run_failure(ORIGINAL, outcome), expected);
        }
    }

    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    #[test]
    fn a_successful_send_is_delivered() {
        assert_eq!(super::classify_send(Ok(1)), FdPassOutcome::Delivered);
    }

    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    #[test]
    fn etoomanyrefs_is_the_in_flight_limit() {
        assert_eq!(
            super::classify_send(Err(nix::errno::Errno::ETOOMANYREFS)),
            FdPassOutcome::TooManyInFlight
        );
    }

    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    #[test]
    fn any_other_errno_is_a_probe_failure() {
        use nix::errno::Errno;
        for errno in [Errno::EPIPE, Errno::EMFILE, Errno::ENOMEM, Errno::EBADF] {
            assert_eq!(
                super::classify_send(Err(errno)),
                FdPassOutcome::Failed,
                "{errno}"
            );
        }
    }

    /// The live probe depends on the host: a machine already at the in-flight
    /// limit legitimately reports `TooManyInFlight`. It must never report a
    /// failure of the probe itself on a platform that supports it.
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    #[test]
    fn the_live_probe_does_not_fail_on_a_supported_platform() {
        assert!(matches!(
            super::probe_fd_passing(),
            FdPassOutcome::Delivered | FdPassOutcome::TooManyInFlight
        ));
    }

    #[cfg(not(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    )))]
    #[test]
    fn probe_is_unsupported_off_unix() {
        assert_eq!(super::probe_fd_passing(), FdPassOutcome::Unsupported);
    }
}
