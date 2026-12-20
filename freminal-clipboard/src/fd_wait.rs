//! Waiting for a file descriptor to become readable, with a bound.
//!
//! One `poll` wrapper shared by every reader of a pipe or a socket, so the
//! treatment of an interrupted wait is the same everywhere.

use std::os::fd::BorrowedFd;
use std::time::Duration;

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

/// Waits up to `wait` for `fd` to have data to read, or to be closed by the
/// peer. Returns whether it is ready; an interrupted wait is not an error.
///
/// # Errors
///
/// The `errno` of a failed `poll`.
pub fn wait_readable(fd: BorrowedFd<'_>, wait: Duration) -> Result<bool, Errno> {
    let timeout = PollTimeout::try_from(wait).unwrap_or(PollTimeout::MAX);
    poll_for(fd, timeout)
}

/// [`wait_readable`] with no time limit: returns when `fd` is ready. Only for
/// a thread that something else is guaranteed to wake.
///
/// # Errors
///
/// The `errno` of a failed `poll`.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn wait_readable_forever(fd: BorrowedFd<'_>) -> Result<bool, Errno> {
    poll_for(fd, PollTimeout::NONE)
}

fn poll_for(fd: BorrowedFd<'_>, timeout: PollTimeout) -> Result<bool, Errno> {
    let mut fds = [PollFd::new(fd, PollFlags::POLLIN)];
    match poll(&mut fds, timeout) {
        Ok(ready) => Ok(ready > 0),
        Err(Errno::EINTR) => Ok(false),
        Err(errno) => Err(errno),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{PipeWriter, Write};
    use std::os::fd::AsFd;

    use super::*;

    #[test]
    fn waiting_on_an_idle_pipe_times_out_and_a_written_one_is_ready() {
        let (reader, mut writer): (_, PipeWriter) = std::io::pipe().expect("pipe");
        assert_eq!(
            wait_readable(reader.as_fd(), Duration::from_millis(10)),
            Ok(false)
        );
        writer.write_all(b"x").expect("write");
        assert_eq!(
            wait_readable(reader.as_fd(), Duration::from_millis(10)),
            Ok(true)
        );
        assert_eq!(wait_readable_forever(reader.as_fd()), Ok(true));
    }

    #[test]
    fn a_closed_peer_is_ready() {
        let (reader, writer): (_, PipeWriter) = std::io::pipe().expect("pipe");
        drop(writer);
        assert_eq!(
            wait_readable(reader.as_fd(), Duration::from_millis(10)),
            Ok(true)
        );
    }
}
